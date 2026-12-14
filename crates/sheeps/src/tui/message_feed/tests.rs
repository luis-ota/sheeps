//! Tests for the canvas message feed. They live in their own module so canvas
//! test changes do not touch them.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use sheeps_core::chat::{MessageId, Origin, Part, PartId, QueueItemId, SessionId};
use sheeps_core::ids::BotId;
use sheeps_core::time::Timestamp;
use sheeps_store::chat_model::{
    NewChatMessage, NewChatPart, NewChatSession, NewQueueItem, SubmitChatMessage,
};
use sheeps_store::chat_traffic::{ChatTrafficKind, ChatTrafficRecord};
use sheeps_store::migrations::SCHEMA_VERSION;
use sheeps_store::{ReaderStore, Store};
use ulid::Ulid;

use super::{FOREMAN_ID, MAX_QUEUED, MessageFeed, Tracker, pulse_kind, push, to_event};
use crate::tui::App;
use crate::tui::TuiOptions;
use crate::tui::canvas::{Endpoint, MessageEvent};
use crate::tui::runtime::{RuntimeEvent, RuntimePort, TerminalBinding};
use crate::tui::state::{Snapshot, mock_snapshot};

fn bot() -> BotId {
    BotId::from_ulid(Ulid::new())
}

fn roster(ids: &[BotId]) -> HashSet<BotId> {
    ids.iter().copied().collect()
}

fn ts(value: u64) -> Timestamp {
    Timestamp::from_millis(value)
}

fn record(session_bot: &str, kind: ChatTrafficKind) -> ChatTrafficRecord {
    ChatTrafficRecord {
        id: "msg_fixture".to_owned(),
        session_bot: session_bot.to_owned(),
        kind,
    }
}

fn sheep_message(from: &str, to: &str) -> ChatTrafficRecord {
    let kind = ChatTrafficKind::SheepMessage {
        from: from.to_owned(),
        to: to.to_owned(),
    };
    record("unused", kind)
}

#[test]
fn human_message_travels_from_the_foreman_to_its_sheep() {
    let sheep = bot();
    let known = roster(&[sheep]);
    let traffic = record(&sheep.to_string(), ChatTrafficKind::HumanMessage);
    let expected = MessageEvent {
        from: Endpoint::Foreman,
        to: Endpoint::Sheep(sheep),
        gate: false,
    };
    assert_eq!(to_event(&traffic, &known), Some(expected));
}

#[test]
fn gate_is_a_sheep_asking_the_foreman_and_is_marked() {
    let sheep = bot();
    let known = roster(&[sheep]);
    let traffic = record(&sheep.to_string(), ChatTrafficKind::Gate);
    let expected = MessageEvent {
        from: Endpoint::Sheep(sheep),
        to: Endpoint::Foreman,
        gate: true,
    };
    assert_eq!(to_event(&traffic, &known), Some(expected));
}

#[test]
fn sheep_reply_goes_from_the_sheep_to_the_foreman() {
    let sheep = bot();
    let known = roster(&[sheep]);
    let traffic = record(&sheep.to_string(), ChatTrafficKind::SheepReply);
    let expected = MessageEvent {
        from: Endpoint::Sheep(sheep),
        to: Endpoint::Foreman,
        gate: false,
    };
    assert_eq!(to_event(&traffic, &known), Some(expected));
}

#[test]
fn sheep_to_sheep_resolves_sheep_names_and_the_foreman_id() {
    let (a, b) = (bot(), bot());
    let known = roster(&[a, b]);

    let between = sheep_message(&a.to_string(), &b.to_string());
    let expected = MessageEvent {
        from: Endpoint::Sheep(a),
        to: Endpoint::Sheep(b),
        gate: false,
    };
    assert_eq!(to_event(&between, &known), Some(expected));

    let to_foreman = sheep_message(&a.to_string(), FOREMAN_ID);
    let expected = MessageEvent {
        from: Endpoint::Sheep(a),
        to: Endpoint::Foreman,
        gate: false,
    };
    assert_eq!(to_event(&to_foreman, &known), Some(expected));
}

#[test]
fn nothing_is_emitted_without_a_known_endpoint() {
    let sheep = bot();
    let known = roster(&[sheep]);

    // A session named by a free string is not a canvas tile.
    let free_name = record("mimosa", ChatTrafficKind::HumanMessage);
    assert_eq!(to_event(&free_name, &known), None);

    // A canonical id that is not on the roster is not a tile either.
    let off_roster = record(&bot().to_string(), ChatTrafficKind::Gate);
    assert_eq!(to_event(&off_roster, &known), None);

    // An unknown name on a sheep-to-sheep message emits nothing.
    let ghost = sheep_message(&sheep.to_string(), "ghost");
    assert_eq!(to_event(&ghost, &known), None);

    // A message from an endpoint to itself is not traffic.
    let loopback = sheep_message(FOREMAN_ID, FOREMAN_ID);
    assert_eq!(to_event(&loopback, &known), None);
}

#[test]
fn queue_drops_the_oldest_and_drain_empties_it() {
    let sheep = bot();
    let events: Vec<MessageEvent> = (0..MAX_QUEUED + 3)
        .map(|index| MessageEvent {
            from: Endpoint::Foreman,
            to: Endpoint::Sheep(sheep),
            gate: index % 2 == 0,
        })
        .collect();
    let feed = MessageFeed::idle();
    push(&feed.queue, events.clone());

    let drained = feed.drain();
    assert_eq!(drained.len(), MAX_QUEUED);
    assert_eq!(drained.first(), Some(&events[3]));
    assert_eq!(drained.last(), events.last());
    assert!(feed.drain().is_empty(), "drain removes what it returns");
}

#[test]
fn idle_feed_has_nothing_to_drain() {
    let feed = MessageFeed::idle();
    feed.set_roster([bot()]);
    assert!(feed.drain().is_empty());
}

/// Writes a human message the way the chat route does: through
/// `submit_chat_message`, together with its queue item.
fn write_human(store: &mut Store, session: SessionId, text: &str, now: u64) {
    let message = NewChatMessage {
        id: MessageId::from_ulid(Ulid::new()),
        turn_id: None,
        origin: Origin::Human,
        author_id: Some("tester".to_owned()),
        reply_to: None,
        parts: vec![NewChatPart {
            id: PartId::from_ulid(Ulid::new()),
            ordinal: 0,
            part: Part::Text {
                text: text.to_owned(),
                markdown: false,
            },
        }],
        created_at: ts(now),
    };
    let queue = NewQueueItem {
        id: QueueItemId::from_ulid(Ulid::new()),
        body: text.to_owned(),
        created_at: ts(now),
        retry_of: None,
    };
    let submission = SubmitChatMessage {
        session_id: session,
        message,
        queue: Some(queue),
    };
    store
        .submit_chat_message(submission, ts(now))
        .expect("submit human message");
}

#[test]
fn tracker_starts_at_the_end_of_the_real_store_and_then_reports_new_traffic() {
    let directory = tempfile::tempdir().expect("temp dir");
    let path = directory.path().join("state.sqlite3");
    let mut store = Store::open(&path).expect("open store");
    let sheep = bot();
    let session = SessionId::from_ulid(Ulid::new());
    let session_row = NewChatSession {
        id: session,
        flock_id: "flock-a".to_owned(),
        bot_id: sheep.to_string(),
        title: "chat".to_owned(),
        adapter_id: "test".to_owned(),
        created_at: ts(1),
    };
    store.create_chat_session(session_row).expect("session");
    store
        .pin_chat_sheep_bot_id(session, sheep)
        .expect("pin identity");
    write_human(&mut store, session, "written before the feed", 2);

    let reader = ReaderStore::open(&path).expect("reader");
    let known = roster(&[sheep]);
    let mut tracker = Tracker::default();
    let mut out = Vec::new();

    tracker.step(&reader, &known, &mut out).expect("first poll");
    assert!(
        out.is_empty(),
        "history before the first poll is not replayed"
    );

    write_human(&mut store, session, "written after the feed", 3);
    tracker
        .step(&reader, &known, &mut out)
        .expect("second poll");
    let expected = MessageEvent {
        from: Endpoint::Foreman,
        to: Endpoint::Sheep(sheep),
        gate: false,
    };
    assert_eq!(out, vec![expected]);

    out.clear();
    tracker.step(&reader, &known, &mut out).expect("idle poll");
    assert!(out.is_empty(), "a read never reports the same row twice");
}

/// Runtime that yields one scripted batch of message events per drain.
struct ScriptedRuntime {
    batches: Vec<Vec<MessageEvent>>,
}

impl RuntimePort for ScriptedRuntime {
    fn snapshot(&mut self) -> Result<Snapshot, String> {
        Ok(mock_snapshot(None))
    }

    fn bind_terminal(&mut self, _bot_id: BotId) -> Result<Option<TerminalBinding>, String> {
        Ok(None)
    }

    fn terminal_snapshot(&mut self, _bot_id: BotId) -> Result<Vec<u8>, String> {
        Ok(Vec::new())
    }

    fn subscribe(&mut self) -> Result<Receiver<RuntimeEvent>, String> {
        Err("scripted runtime has no event stream".into())
    }

    fn send_input(&mut self, _bot_id: BotId, _bytes: Vec<u8>) -> Result<(), String> {
        Ok(())
    }

    fn send_mouse(&mut self, _bot_id: BotId, _bytes: Vec<u8>) -> Result<(), String> {
        Ok(())
    }

    fn resize(&mut self, _bot_id: BotId, _rows: u16, _cols: u16) -> Result<(), String> {
        Ok(())
    }

    fn approve(&mut self, _bot_id: BotId, _approval_id: &str) -> Result<(), String> {
        Ok(())
    }

    fn reject(&mut self, _bot_id: BotId, _approval_id: &str) -> Result<(), String> {
        Ok(())
    }

    fn drain_message_events(&mut self) -> Vec<MessageEvent> {
        if self.batches.is_empty() {
            Vec::new()
        } else {
            self.batches.remove(0)
        }
    }
}

#[test]
fn events_drained_while_the_canvas_is_closed_are_discarded() {
    let sheep = bot();
    let event = MessageEvent {
        from: Endpoint::Foreman,
        to: Endpoint::Sheep(sheep),
        gate: false,
    };
    let runtime = ScriptedRuntime {
        batches: vec![vec![event], vec![event]],
    };
    let mut app = App::new(Box::new(runtime), TuiOptions::default());
    let now = Instant::now();

    // Closed canvas: the batch is taken from the runtime and thrown away.
    app.canvas_tick(now, true);
    assert_eq!(app.canvas.pulse_count(), 0);

    // Opening the canvas afterwards shows only what arrives from now on.
    app.show_canvas();
    app.canvas_tick(now, true);
    assert_eq!(app.canvas.pulse_count(), 1);
}

/// Polls until `ready` holds, failing the test after ten seconds.
fn wait_until(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready() {
        assert!(Instant::now() < deadline, "condition not reached in 10s");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Creates a store at `path` with one session for `sheep`.
fn store_with_session(path: &Path, sheep: BotId) -> (Store, SessionId) {
    let mut store = Store::open(path).expect("open store");
    let session = SessionId::from_ulid(Ulid::new());
    let row = NewChatSession {
        id: session,
        flock_id: "flock-a".to_owned(),
        bot_id: sheep.to_string(),
        title: "chat".to_owned(),
        adapter_id: "test".to_owned(),
        created_at: ts(1),
    };
    store.create_chat_session(row).expect("session");
    // Opening a session pins its registered identity; the feed needs it.
    store
        .pin_chat_sheep_bot_id(session, sheep)
        .expect("pin identity");
    (store, session)
}

fn human_event(sheep: BotId) -> MessageEvent {
    MessageEvent {
        from: Endpoint::Foreman,
        to: Endpoint::Sheep(sheep),
        gate: false,
    }
}

/// A feed that polls every 10 ms, with `sheep` on the roster and the canvas open.
fn open_feed(path: PathBuf, sheep: BotId) -> MessageFeed {
    let feed = MessageFeed::watch_every(path, Duration::from_millis(10));
    feed.set_roster([sheep]);
    feed.set_open(true);
    feed
}

/// Drains until at least one event arrives, returning all of them.
fn next_events(feed: &MessageFeed) -> Vec<MessageEvent> {
    let mut events = Vec::new();
    wait_until(|| {
        events.extend(feed.drain());
        !events.is_empty()
    });
    events
}

#[test]
fn watch_emits_new_traffic_and_never_replays_history() {
    let directory = tempfile::tempdir().expect("temp dir");
    let path = directory.path().join("state.sqlite3");
    let sheep = bot();
    let (mut store, session) = store_with_session(&path, sheep);
    write_human(&mut store, session, "history", 2);

    let feed = open_feed(path, sheep);
    wait_until(|| feed.completed_polls() >= 1);
    write_human(&mut store, session, "new", 3);

    assert_eq!(next_events(&feed), vec![human_event(sheep)]);
}

#[test]
fn a_store_that_appears_later_is_picked_up() {
    let directory = tempfile::tempdir().expect("temp dir");
    let path = directory.path().join("state.sqlite3");
    let sheep = bot();
    let feed = open_feed(path.clone(), sheep);

    // Several polls find no store; they must not emit or panic.
    std::thread::sleep(Duration::from_millis(60));
    assert_eq!(feed.completed_polls(), 0);
    assert!(feed.drain().is_empty());

    let (mut store, session) = store_with_session(&path, sheep);
    wait_until(|| feed.completed_polls() >= 1);
    write_human(&mut store, session, "after it appeared", 3);

    assert_eq!(next_events(&feed), vec![human_event(sheep)]);
}

/// Writes a database that is not a herd store at the current version, so the
/// reader must refuse it without panicking.
fn foreign_database(path: &Path, version: i64) {
    let connection = rusqlite::Connection::open(path).expect("foreign database");
    connection
        .execute_batch("CREATE TABLE unrelated (x INTEGER);")
        .expect("unrelated table");
    connection
        .pragma_update(None, "user_version", version)
        .expect("user_version");
}

#[test]
fn unusable_schemas_never_panic_and_emit_nothing() {
    let directory = tempfile::tempdir().expect("temp dir");
    let sheep = bot();
    // Not initialized, right version without the herd tables, and newer than supported.
    let versions = [0, SCHEMA_VERSION, SCHEMA_VERSION + 1];
    for (index, version) in versions.into_iter().enumerate() {
        let path = directory.path().join(format!("foreign-{index}.sqlite3"));
        foreign_database(&path, version);
        let feed = open_feed(path, sheep);
        std::thread::sleep(Duration::from_millis(60));
        assert_eq!(feed.completed_polls(), 0, "version {version} was read");
        assert!(feed.drain().is_empty());
        let worker = feed.worker.as_ref().expect("worker thread");
        assert!(!worker.is_finished(), "worker died on version {version}");
    }
}

#[test]
fn dropping_the_feed_ends_the_worker() {
    let directory = tempfile::tempdir().expect("temp dir");
    let feed = open_feed(directory.path().join("missing.sqlite3"), bot());
    let queue = Arc::clone(&feed.queue);
    assert!(Arc::strong_count(&queue) > 1, "the worker holds the queue");
    // `drop` joins the worker, so when it returns the worker has ended.
    drop(feed);
    assert_eq!(Arc::strong_count(&queue), 1);
}

#[test]
fn closing_the_canvas_stops_polling_and_reopening_starts_from_the_end() {
    let directory = tempfile::tempdir().expect("temp dir");
    let path = directory.path().join("state.sqlite3");
    let sheep = bot();
    let (mut store, session) = store_with_session(&path, sheep);
    let feed = open_feed(path, sheep);
    wait_until(|| feed.completed_polls() >= 1);

    feed.set_open(false);
    // A poll that was already running finishes first; then nothing reads.
    std::thread::sleep(Duration::from_millis(50));
    let paused_at = feed.completed_polls();
    write_human(&mut store, session, "written while closed", 2);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(feed.completed_polls(), paused_at, "polled while closed");

    feed.set_open(true);
    wait_until(|| feed.completed_polls() > paused_at);
    write_human(&mut store, session, "written after reopening", 3);

    let events = next_events(&feed);
    assert_eq!(
        events.len(),
        1,
        "the message written while closed is not shown"
    );
}

#[test]
fn a_store_with_lower_high_water_marks_restarts_from_its_end() {
    // One directory per store: the writer lock lives next to the database.
    let first_dir = tempfile::tempdir().expect("temp dir");
    let second_dir = tempfile::tempdir().expect("temp dir");
    let sheep = bot();
    let known: HashSet<BotId> = [sheep].into_iter().collect();

    let first = first_dir.path().join("state.sqlite3");
    let (mut store, session) = store_with_session(&first, sheep);
    for (index, text) in ["one", "two", "three"].into_iter().enumerate() {
        write_human(&mut store, session, text, 2 + index as u64);
    }
    let reader = ReaderStore::open(&first).expect("reader");
    let mut tracker = Tracker::default();
    let mut out = Vec::new();
    tracker.step(&reader, &known, &mut out).expect("first poll");
    write_human(&mut store, session, "four", 9);
    tracker
        .step(&reader, &known, &mut out)
        .expect("second poll");
    assert_eq!(out, vec![human_event(sheep)]);

    // A restored store has fewer rows, so its high-water marks are lower.
    let second = second_dir.path().join("state.sqlite3");
    let (mut restored, restored_session) = store_with_session(&second, sheep);
    write_human(&mut restored, restored_session, "only", 2);
    let restored_reader = ReaderStore::open(&second).expect("restored reader");
    out.clear();
    tracker
        .step(&restored_reader, &known, &mut out)
        .expect("reset poll");
    assert!(out.is_empty(), "the restored history is not replayed");

    write_human(&mut restored, restored_session, "after restore", 3);
    tracker
        .step(&restored_reader, &known, &mut out)
        .expect("next poll");
    assert_eq!(out, vec![human_event(sheep)]);
}

#[test]
fn closing_the_feed_empties_the_queue() {
    let feed = MessageFeed::idle();
    feed.set_open(true);
    push(&feed.queue, vec![human_event(bot())]);
    feed.set_open(false);
    assert!(feed.drain().is_empty());
}

#[test]
fn pulse_kind_distinguishes_sheep_and_sheep_to_sheep() {
    use crate::tui::canvas::PulseKind;

    let a = bot();
    let b = BotId::parse("01K46SHEEPS000000000000077").unwrap();
    assert_eq!(
        pulse_kind(MessageEvent {
            from: Endpoint::Sheep(a),
            to: Endpoint::Foreman,
            gate: false,
        }),
        PulseKind::Sheep
    );
    assert_eq!(
        pulse_kind(MessageEvent {
            from: Endpoint::Sheep(a),
            to: Endpoint::Sheep(b),
            gate: false,
        }),
        PulseKind::SheepToSheep
    );
}
