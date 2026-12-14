//! Message source for the canvas: chat traffic from the durable store.
//!
//! [`MessageFeed`] owns a worker thread. While the canvas is open, the worker
//! polls the chat store every [`POLL_INTERVAL`]: it opens a read-only
//! `ReaderStore`, reads the new traffic, maps it to canvas [`MessageEvent`]s,
//! queues them and drops the connection again. No connection is kept between
//! polls, so a `sheeps restore` that replaces the file is never blocked and the
//! worker never reads an old inode. While the canvas is closed the worker does
//! not touch the store at all. Reopening the canvas starts again from the end
//! of the traffic.
//!
//! The UI thread only takes the queue in `drain`; it never waits for the store.
//! An event is emitted only when both endpoints are known: the foreman by its
//! config id, a sheep by a `BotId` on the latest snapshot roster. Anything else
//! is dropped. Phase 1 findings and the limits are in
//! `docs/architecture/canvas-messages.md`.

#[cfg(test)]
mod tests;

use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use sheeps_core::ids::BotId;
use sheeps_store::chat_traffic::{ChatTrafficCursor, ChatTrafficKind, ChatTrafficRecord};
use sheeps_store::{ReaderStore, StoreError};

use crate::tui::canvas::{Endpoint, MessageEvent, PulseKind};

/// How often the store is read while the canvas is open.
pub const POLL_INTERVAL: Duration = Duration::from_secs(1);
/// Rows read per table on each poll, so one poll has bounded work.
pub const MAX_ROWS_PER_POLL: usize = 64;
/// Events kept while nobody drains. The oldest are dropped first.
pub const MAX_QUEUED: usize = 256;
/// Config id of the foreman (`BentoConfig::f0`). Sheep names never use it.
pub const FOREMAN_ID: &str = "capataz";

type Queue = Arc<Mutex<VecDeque<MessageEvent>>>;
type Roster = Arc<Mutex<HashSet<BotId>>>;
type Activity = Arc<Mutex<OpenState>>;

/// Whether the canvas is open. `generation` changes on every open or close,
/// so the worker knows to start again from the end after a reopen.
#[derive(Debug, Default, Clone, Copy)]
struct OpenState {
    open: bool,
    generation: u64,
}

/// Queue of canvas events fed by a background reader of the chat store.
pub struct MessageFeed {
    queue: Queue,
    roster: Roster,
    activity: Activity,
    completed: Arc<AtomicU64>,
    /// Dropping the sender wakes the worker, which then exits.
    stop: Option<Sender<()>>,
    worker: Option<JoinHandle<()>>,
}

impl MessageFeed {
    /// No source: `drain` always returns nothing and no thread runs.
    pub fn idle() -> Self {
        Self {
            queue: Queue::default(),
            roster: Roster::default(),
            activity: Activity::default(),
            completed: Arc::new(AtomicU64::new(0)),
            stop: None,
            worker: None,
        }
    }

    /// Starts a worker for the chat store at `path`. The store is never created
    /// or migrated here; while it is missing or unusable the worker retries on
    /// every poll and emits nothing.
    pub fn watch(path: PathBuf) -> Self {
        Self::watch_every(path, POLL_INTERVAL)
    }

    fn watch_every(path: PathBuf, interval: Duration) -> Self {
        let queue = Queue::default();
        let roster = Roster::default();
        let activity = Activity::default();
        let completed = Arc::new(AtomicU64::new(0));
        let (stop, stop_rx) = mpsc::channel();
        let worker = Worker {
            path,
            interval,
            queue: Arc::clone(&queue),
            roster: Arc::clone(&roster),
            activity: Arc::clone(&activity),
            completed: Arc::clone(&completed),
            stop: stop_rx,
        };
        let handle = thread::Builder::new()
            .name("sheeps-canvas-messages".into())
            .spawn(move || worker.run())
            .ok();
        Self {
            queue,
            roster,
            activity,
            completed,
            // A thread that cannot start leaves the feed idle, never invented.
            stop: handle.is_some().then_some(stop),
            worker: handle,
        }
    }

    /// Opens or closes the feed. Closing stops polling and clears the queue;
    /// opening starts again from the end of the traffic.
    pub fn set_open(&self, open: bool) {
        {
            let mut state = lock(&self.activity);
            if state.open == open {
                return;
            }
            state.open = open;
            state.generation = state.generation.wrapping_add(1);
        }
        if !open {
            lock(&self.queue).clear();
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

    /// Polls that read the store successfully since the feed started.
    #[cfg(test)]
    fn completed_polls(&self) -> u64 {
        self.completed.load(Ordering::SeqCst)
    }
}

impl Drop for MessageFeed {
    fn drop(&mut self) {
        // Disconnecting wakes the worker at once; joining makes the end
        // deterministic. A poll already in flight finishes first.
        self.stop.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct Worker {
    path: PathBuf,
    interval: Duration,
    queue: Queue,
    roster: Roster,
    activity: Activity,
    completed: Arc<AtomicU64>,
    stop: Receiver<()>,
}

impl Worker {
    fn run(self) {
        let mut tracker = Tracker::default();
        let mut generation = None;
        loop {
            match self.stop.recv_timeout(self.interval) {
                Err(RecvTimeoutError::Timeout) => {}
                Ok(()) | Err(RecvTimeoutError::Disconnected) => return,
            }
            let state = *lock(&self.activity);
            if !state.open {
                continue;
            }
            if generation != Some(state.generation) {
                // Reopened (or first open): the first poll only records the end.
                tracker = Tracker::default();
                generation = Some(state.generation);
            }
            // Opened per poll and dropped at its end: no connection is held
            // across polls, so restores are not blocked and no old inode is read.
            let Ok(store) = ReaderStore::open(&self.path) else {
                continue;
            };
            let known: HashSet<BotId> = lock(&self.roster).clone();
            let mut events = Vec::new();
            if tracker.step(&store, &known, &mut events).is_ok() {
                push(&self.queue, events);
                self.completed.fetch_add(1, Ordering::SeqCst);
            }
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
            // The store now has lower high-water marks than the cursor (a
            // restore or a replaced file): start again from its end.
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

/// Returns the canvas pulse classification for a mapped message event.
#[allow(dead_code)]
pub(crate) fn pulse_kind(event: MessageEvent) -> PulseKind {
    event.kind()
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
