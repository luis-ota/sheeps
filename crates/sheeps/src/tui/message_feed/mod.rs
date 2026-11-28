//! Message source for the canvas: chat traffic from the durable store.
//!
//! [`MessageFeed`] owns a thread that reads the chat store once per
//! [`POLL_INTERVAL`] through a read-only `ReaderStore`, maps each record to a
//! canvas [`MessageEvent`] and queues it. The UI thread only takes the queue in
//! `drain`; it never waits for the store.
//!
//! An event is emitted only when both endpoints are known: the foreman by its
//! config id, a sheep by a `BotId` on the latest snapshot roster. Anything else
//! is dropped, so nothing is invented. Phase 1 findings and the limits are in
//! `docs/architecture/canvas-messages.md`.

#[cfg(test)]
mod tests;

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use sheeps_core::ids::BotId;
use sheeps_store::chat_traffic::{ChatTrafficCursor, ChatTrafficKind, ChatTrafficRecord};
use sheeps_store::{ReaderStore, StoreError};

use crate::tui::canvas::{Endpoint, MessageEvent};

/// How often the store is read. The UI never waits for this.
pub const POLL_INTERVAL: Duration = Duration::from_secs(1);
/// Rows read per table on each poll, so one poll has bounded work.
pub const MAX_ROWS_PER_POLL: usize = 64;
/// Events kept while nobody drains. The oldest are dropped first.
pub const MAX_QUEUED: usize = 256;
/// Config id of the foreman (`BentoConfig::f0`). Sheep names never use it.
pub const FOREMAN_ID: &str = "capataz";

type Queue = Arc<Mutex<VecDeque<MessageEvent>>>;
type Roster = Arc<Mutex<HashSet<BotId>>>;

/// Queue of canvas events fed by a background reader of the chat store.
pub struct MessageFeed {
    queue: Queue,
    roster: Roster,
    /// Dropping the sender wakes the worker, which then exits.
    _stop: Option<Sender<()>>,
}

impl MessageFeed {
    /// No source: `drain` always returns nothing.
    pub fn idle() -> Self {
        Self {
            queue: Queue::default(),
            roster: Roster::default(),
            _stop: None,
        }
    }

    /// Starts a reader for the chat store at `path`. The store is opened
    /// read-only and never created or migrated here; until it opens, the feed
    /// stays quiet and retries on every poll.
    pub fn watch(path: PathBuf) -> Self {
        let queue = Queue::default();
        let roster = Roster::default();
        let (stop, stop_rx) = mpsc::channel();
        let worker_queue = Arc::clone(&queue);
        let worker_roster = Arc::clone(&roster);
        let spawned = thread::Builder::new()
            .name("sheeps-canvas-messages".into())
            .spawn(move || run(&path, &worker_queue, &worker_roster, &stop_rx));
        Self {
            queue,
            roster,
            // A thread that cannot start leaves the feed idle, never invented.
            _stop: spawned.is_ok().then_some(stop),
        }
    }

    /// Replaces the roster that sheep endpoints are resolved against.
    pub fn set_roster(&self, bots: impl IntoIterator<Item = BotId>) {
        let mut roster = lock(&self.roster);
        roster.clear();
        roster.extend(bots);
    }

    /// Takes every queued event, oldest first. Drain semantics: what is
    /// returned is removed from the queue.
    pub fn drain(&self) -> Vec<MessageEvent> {
        let mut queue = lock(&self.queue);
        if queue.is_empty() {
            return Vec::new();
        }
        queue.drain(..).collect()
    }
}

/// Worker loop: one poll per interval until the feed is dropped.
fn run(path: &Path, queue: &Queue, roster: &Roster, stop: &Receiver<()>) {
    let mut reader: Option<ReaderStore> = None;
    let mut tracker = Tracker::default();
    loop {
        match stop.recv_timeout(POLL_INTERVAL) {
            Err(RecvTimeoutError::Timeout) => {}
            Ok(()) | Err(RecvTimeoutError::Disconnected) => return,
        }
        if reader.is_none() {
            reader = ReaderStore::open(path).ok();
        }
        let Some(store) = reader.as_ref() else {
            continue;
        };
        // Copy the roster so the UI thread never waits for a query.
        let known: HashSet<BotId> = lock(roster).clone();
        let mut events = Vec::new();
        match tracker.step(store, &known, &mut events) {
            Ok(()) => push(queue, events),
            // Reopen on the next poll; the cursor is kept.
            Err(_) => reader = None,
        }
    }
}

/// Remembers how far the store has been read. The first poll only records
/// the current end, so history is never replayed.
#[derive(Debug, Default)]
pub(crate) struct Tracker {
    cursor: Option<ChatTrafficCursor>,
}

impl Tracker {
    /// One poll: appends the events of traffic written since the last poll.
    pub(crate) fn step(
        &mut self,
        store: &ReaderStore,
        roster: &HashSet<BotId>,
        out: &mut Vec<MessageEvent>,
    ) -> Result<(), StoreError> {
        let head = store.chat_traffic_head()?;
        let cursor = match self.cursor {
            None => {
                self.cursor = Some(head);
                return Ok(());
            }
            // The store was replaced by one with lower rowids: start again
            // from its end, as on the first poll.
            Some(cursor) if head.messages < cursor.messages || head.gates < cursor.gates => {
                self.cursor = Some(head);
                return Ok(());
            }
            Some(cursor) => cursor,
        };
        let (records, next) = store.chat_traffic_after(cursor, MAX_ROWS_PER_POLL)?;
        self.cursor = Some(next);
        out.extend(records.iter().filter_map(|record| to_event(record, roster)));
        Ok(())
    }
}

/// Maps a record to a canvas event, or `None` when an endpoint is unknown.
pub(crate) fn to_event(
    record: &ChatTrafficRecord,
    roster: &HashSet<BotId>,
) -> Option<MessageEvent> {
    match &record.kind {
        ChatTrafficKind::SheepMessage { from, to } => between_sheep(from, to, roster),
        kind => with_session_sheep(kind, &record.session_bot, roster),
    }
}

/// Sheep or foreman to sheep or foreman. Both names must resolve.
fn between_sheep(from: &str, to: &str, roster: &HashSet<BotId>) -> Option<MessageEvent> {
    let from = endpoint(from, roster)?;
    let to = endpoint(to, roster)?;
    (from != to).then_some(MessageEvent {
        from,
        to,
        gate: false,
    })
}

/// Records that belong to a session: its sheep is one end, the foreman the other.
fn with_session_sheep(
    kind: &ChatTrafficKind,
    session_bot: &str,
    roster: &HashSet<BotId>,
) -> Option<MessageEvent> {
    let sheep = sheep(session_bot, roster)?;
    let (from, to, gate) = match kind {
        ChatTrafficKind::HumanMessage => (Endpoint::Foreman, sheep, false),
        ChatTrafficKind::SheepReply => (sheep, Endpoint::Foreman, false),
        ChatTrafficKind::Gate => (sheep, Endpoint::Foreman, true),
        ChatTrafficKind::SheepMessage { .. } => return None,
    };
    Some(MessageEvent { from, to, gate })
}

/// The foreman by its config id, or a sheep on the roster.
fn endpoint(name: &str, roster: &HashSet<BotId>) -> Option<Endpoint> {
    if name == FOREMAN_ID {
        return Some(Endpoint::Foreman);
    }
    sheep(name, roster)
}

/// A sheep endpoint. The chat session's bot name must be the canonical `BotId`
/// of a bot on the roster; any other name is not resolved.
fn sheep(name: &str, roster: &HashSet<BotId>) -> Option<Endpoint> {
    BotId::parse(name)
        .ok()
        .filter(|id| roster.contains(id))
        .map(Endpoint::Sheep)
}

/// Appends events to the queue, dropping the oldest when it is full.
pub(crate) fn push(queue: &Queue, events: Vec<MessageEvent>) {
    if events.is_empty() {
        return;
    }
    let mut queue = lock(queue);
    for event in events {
        if queue.len() >= MAX_QUEUED {
            queue.pop_front();
        }
        queue.push_back(event);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
