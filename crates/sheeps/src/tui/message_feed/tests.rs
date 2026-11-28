//! Tests for the canvas message feed. They live in their own module so canvas
//! test changes do not touch them.

use std::collections::HashSet;
use std::sync::mpsc::Receiver;
use std::time::Instant;

use sheeps_core::chat::{MessageId, Origin, Part, PartId, QueueItemId, SessionId};
use sheeps_core::ids::BotId;
use sheeps_core::time::Timestamp;
use sheeps_store::chat_model::{
    NewChatMessage, NewChatPart, NewChatSession, NewQueueItem, SubmitChatMessage,
};
use sheeps_store::chat_traffic::{ChatTrafficKind, ChatTrafficRecord};
use sheeps_store::{ReaderStore, Store};
use ulid::Ulid;

use super::{FOREMAN_ID, MAX_QUEUED, MessageFeed, Tracker, push, to_event};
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
