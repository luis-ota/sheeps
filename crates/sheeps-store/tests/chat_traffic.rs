//! Chat traffic feed for the canvas: records come from the real write paths,
//! carry only ids and kinds, start from the end and page without skipping rows.

mod common;

use common::database_path;
use sheeps_core::chat::{
    ActionCommand, ActionKind, ChatApproval, ChatApprovalId, MessageId, Origin, Part, PartId,
    QueueItemId, RiskClass, SessionId,
};
use sheeps_core::ids::BotId;
use sheeps_core::time::Timestamp;
use sheeps_store::chat_model::{
    NewChatApproval, NewChatMessage, NewChatPart, NewChatSession, NewQueueItem, SubmitChatMessage,
};
use sheeps_store::chat_traffic::{ChatTrafficCursor, ChatTrafficKind, ChatTrafficRecord};
use sheeps_store::model::NewBot;
use sheeps_store::{ReaderStore, Store};
use ulid::Ulid;

fn ts(value: u64) -> Timestamp {
    Timestamp::from_millis(value)
}

fn open(directory: &tempfile::TempDir) -> Store {
    Store::open(database_path(directory)).expect("open store")
}

/// The registered identity of the test sheep. Traffic reports this ULID, not
/// the display name.
const SHEEP: &str = "01K46SHEEPS000000000000001";

/// Registers the sheep under `bot`, opens a session and pins the identity, as
/// opening a chat session does.
fn new_session(store: &mut Store, bot: &str) -> SessionId {
    let sheep = BotId::parse(SHEEP).expect("sheep id");
    store
        .create_bot(NewBot {
            bot_id: sheep,
            name: bot.to_owned(),
            role: None,
            provider: None,
            workspace: None,
            policy_version: None,
            created_at_ms: 1,
        })
        .expect("register sheep");
    let id = SessionId::from_ulid(Ulid::new());
    store
        .create_chat_session(NewChatSession {
            id,
            flock_id: "test-flock".to_owned(),
            bot_id: bot.to_owned(),
            title: format!("chat with {bot}"),
            adapter_id: "fake".to_owned(),
            created_at: ts(1),
        })
        .expect("create session");
    store
        .pin_chat_sheep_bot_id(id, sheep)
        .expect("pin identity");
    id
}

fn message(origin: Origin, text: &str, now: u64) -> NewChatMessage {
    NewChatMessage {
        id: MessageId::from_ulid(Ulid::new()),
        turn_id: None,
        origin,
        author_id: None,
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
    }
}

/// Human message through the composer path, with its queue item.
fn human(store: &mut Store, session: SessionId, text: &str, now: u64) -> String {
    let message = message(Origin::Human, text, now);
    let id = message.id.to_string();
    let queue = NewQueueItem {
        id: QueueItemId::from_ulid(Ulid::new()),
        body: text.to_owned(),
        created_at: ts(now),
        retry_of: None,
    };
    store
        .submit_chat_message(
            SubmitChatMessage {
                session_id: session,
                message,
                queue: Some(queue),
            },
            ts(now),
        )
        .expect("submit human message");
    id
}

/// Non-human message through the path the coordinator uses for sheep, system
/// and sheep-to-sheep messages.
fn appended(store: &mut Store, session: SessionId, origin: Origin, text: &str, now: u64) -> String {
    let message = message(origin, text, now);
    let id = message.id.to_string();
    store
        .append_chat_message(session, message, ts(now))
        .expect("append message");
    id
}

/// A pending gate requested by the session, through the coordinator's path.
fn gate(store: &mut Store, session: SessionId, now: u64) -> String {
    gate_with_ttl(store, session, now, 600_000)
}

fn gate_with_ttl(store: &mut Store, session: SessionId, now: u64, ttl_ms: u64) -> String {
    let command = ActionCommand::new(
        ActionKind::Exec,
        vec!["cargo".into(), "test".into()],
        "/repo",
        Vec::new(),
    )
    .unwrap();
    let approval = ChatApproval::request(
        ChatApprovalId::from_ulid(Ulid::new()),
        session,
        None,
        command,
        RiskClass::Execute,
        None,
        "policy-1",
        ts(now),
        ttl_ms,
    )
    .unwrap();
    let id = approval.id.to_string();
    store
        .request_chat_approval(
            NewChatApproval {
                approval,
                flock_id: "test-flock".into(),
            },
            ts(now),
        )
        .expect("request gate");
    id
}

fn read(
    directory: &tempfile::TempDir,
    cursor: ChatTrafficCursor,
    limit: usize,
) -> (Vec<ChatTrafficRecord>, ChatTrafficCursor) {
    ReaderStore::open(database_path(directory))
        .expect("reader")
        .chat_traffic_after(cursor, limit)
        .expect("traffic")
}

#[test]
fn records_from_real_writes_carry_their_ids_and_kinds_and_skip_system() {
    let directory = tempfile::tempdir().expect("temp dir");
    let mut store = open(&directory);
    let session = new_session(&mut store, "bot-a");

    let human_id = human(&mut store, session, "hello", 2);
    let to_capataz = appended(
        &mut store,
        session,
        Origin::SheepToSheep {
            from: "bot-a".to_owned(),
            to: "capataz".to_owned(),
        },
        "ping",
        3,
    );
    appended(&mut store, session, Origin::System, "turn started", 4);
    let reply_id = appended(&mut store, session, Origin::Sheep, "done", 5);
    let gate_id = gate(&mut store, session, 6);

    let (records, cursor) = read(&directory, ChatTrafficCursor::default(), 100);

    let expected = vec![
        ChatTrafficRecord {
            id: human_id,
            session_bot: SHEEP.to_owned(),
            kind: ChatTrafficKind::HumanMessage,
        },
        ChatTrafficRecord {
            id: to_capataz,
            session_bot: SHEEP.to_owned(),
            kind: ChatTrafficKind::SheepMessage {
                from: "bot-a".to_owned(),
                to: "capataz".to_owned(),
            },
        },
        ChatTrafficRecord {
            id: reply_id,
            session_bot: SHEEP.to_owned(),
            kind: ChatTrafficKind::SheepReply,
        },
        ChatTrafficRecord {
            id: gate_id,
            session_bot: SHEEP.to_owned(),
            kind: ChatTrafficKind::Gate,
        },
    ];
    assert_eq!(records, expected);
    assert!(cursor.messages > 0 && cursor.gates > 0);
}

#[test]
fn history_before_the_head_is_never_returned() {
    let directory = tempfile::tempdir().expect("temp dir");
    let mut store = open(&directory);
    let session = new_session(&mut store, "bot-a");
    human(&mut store, session, "old one", 2);
    human(&mut store, session, "old two", 3);

    let reader = ReaderStore::open(database_path(&directory)).expect("reader");
    let head = reader.chat_traffic_head().expect("head");

    let new_id = human(&mut store, session, "new", 4);
    let (records, _) = reader.chat_traffic_after(head, 100).expect("traffic");
    let ids: Vec<String> = records.into_iter().map(|record| record.id).collect();
    assert_eq!(ids, vec![new_id]);
}

#[test]
fn reads_page_by_limit_without_skipping_or_repeating() {
    let directory = tempfile::tempdir().expect("temp dir");
    let mut store = open(&directory);
    let session = new_session(&mut store, "bot-a");
    let ids: Vec<String> = (0..5)
        .map(|index| human(&mut store, session, "page", 2 + index))
        .collect();

    let reader = ReaderStore::open(database_path(&directory)).expect("reader");
    let mut cursor = ChatTrafficCursor::default();
    let mut seen = Vec::new();
    for _ in 0..3 {
        let (records, next) = reader.chat_traffic_after(cursor, 2).expect("traffic");
        assert!(
            records.len() <= 2,
            "one call never returns more than the limit"
        );
        seen.extend(records.into_iter().map(|record| record.id));
        cursor = next;
    }
    assert_eq!(seen, ids);

    let (records, again) = reader.chat_traffic_after(cursor, 2).expect("traffic");
    assert!(records.is_empty());
    assert_eq!(again, cursor, "an empty read keeps the cursor");
}

#[test]
fn content_never_leaves_the_store_read() {
    let directory = tempfile::tempdir().expect("temp dir");
    let mut store = open(&directory);
    let session = new_session(&mut store, "bot-a");
    human(&mut store, session, "PRIVATE-BODY-7f3a", 2);
    let command = ActionCommand::new(
        ActionKind::Exec,
        vec!["secret-command-xyz".into()],
        "/repo",
        Vec::new(),
    )
    .unwrap();
    let approval = ChatApproval::request(
        ChatApprovalId::from_ulid(Ulid::new()),
        session,
        None,
        command,
        RiskClass::Execute,
        Some("PRIVATE-REASON-91".to_owned()),
        "policy-1",
        ts(3),
        600_000,
    )
    .unwrap();
    store
        .request_chat_approval(
            NewChatApproval {
                approval,
                flock_id: "test-flock".into(),
            },
            ts(3),
        )
        .expect("request gate");

    let (records, _) = read(&directory, ChatTrafficCursor::default(), 100);
    assert_eq!(records.len(), 2);
    let debug = format!("{records:?}");
    for secret in [
        "PRIVATE-BODY-7f3a",
        "secret-command-xyz",
        "PRIVATE-REASON-91",
    ] {
        assert!(!debug.contains(secret), "{secret} leaked into traffic");
    }
}

#[test]
fn messages_and_gates_page_independently_and_an_expired_gate_is_skipped() {
    let directory = tempfile::tempdir().expect("temp dir");
    let mut store = open(&directory);
    let session = new_session(&mut store, "bot-a");

    let mut expected = vec![
        human(&mut store, session, "m1", 2),
        gate(&mut store, session, 3),
        human(&mut store, session, "m2", 4),
        appended(&mut store, session, Origin::Sheep, "m3", 5),
        gate(&mut store, session, 6),
    ];
    // Pending gate that expires before the poll: it must not be reported.
    let expired = gate_with_ttl(&mut store, session, 7, 100);
    let closed = store.expire_chat_approvals(ts(1_000)).expect("expire");
    assert_eq!(closed, 1, "only the short gate expires");
    expected.sort();

    // One row per table per call: records interleave between the two tables.
    let reader = ReaderStore::open(database_path(&directory)).expect("reader");
    let mut cursor = ChatTrafficCursor::default();
    let mut seen = Vec::new();
    for _ in 0..10 {
        let (records, next) = reader.chat_traffic_after(cursor, 1).expect("traffic");
        assert!(records.len() <= 2, "at most one row per table per call");
        seen.extend(records.iter().map(|record| record.id.clone()));
        if records.is_empty() {
            break;
        }
        cursor = next;
    }

    seen.sort();
    assert_eq!(seen, expected, "every live row is read exactly once");
    assert!(
        !seen.contains(&expired),
        "an expired gate is never reported"
    );
}

#[test]
fn an_empty_store_has_no_traffic_and_a_zero_head() {
    let directory = tempfile::tempdir().expect("temp dir");
    drop(open(&directory));
    let reader = ReaderStore::open(database_path(&directory)).expect("reader");
    assert_eq!(
        reader.chat_traffic_head().expect("head"),
        ChatTrafficCursor::default()
    );
    let (records, cursor) = reader
        .chat_traffic_after(ChatTrafficCursor::default(), 10)
        .expect("traffic");
    assert!(records.is_empty());
    assert_eq!(cursor, ChatTrafficCursor::default());
}
