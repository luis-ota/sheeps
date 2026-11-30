//! Sheep identity of a chat session (migration 0014): resolved only from an
//! active registered bot, pinned once, never created implicitly, and the
//! canvas feed reads it with a fallback to the display name.

mod common;

use common::database_path;
use sheeps_core::chat::{MessageId, Origin, Part, PartId, SessionId};
use sheeps_core::ids::BotId;
use sheeps_core::time::Timestamp;
use sheeps_store::chat_model::{NewChatMessage, NewChatPart, NewChatSession, SubmitChatMessage};
use sheeps_store::chat_traffic::{ChatTrafficCursor, ChatTrafficKind};
use sheeps_store::model::NewBot;
use sheeps_store::{ReaderStore, Store};
use ulid::Ulid;

fn ts(value: u64) -> Timestamp {
    Timestamp::from_millis(value)
}

fn open(directory: &tempfile::TempDir) -> Store {
    Store::open(database_path(directory)).expect("open store")
}

fn register(store: &mut Store, name: &str) -> BotId {
    let bot_id = BotId::from_ulid(Ulid::new());
    store
        .create_bot(NewBot {
            bot_id,
            name: name.to_owned(),
            role: None,
            provider: None,
            workspace: None,
            policy_version: None,
            created_at_ms: 1,
        })
        .expect("register bot");
    bot_id
}

fn new_session(store: &mut Store, bot: &str) -> SessionId {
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
    id
}

/// Human message through the real submit path, without a queue item.
fn write_human(store: &mut Store, session: SessionId, now: u64) {
    store
        .submit_chat_message(
            SubmitChatMessage {
                session_id: session,
                message: NewChatMessage {
                    id: MessageId::from_ulid(Ulid::new()),
                    turn_id: None,
                    origin: Origin::Human,
                    author_id: None,
                    reply_to: None,
                    parts: vec![NewChatPart {
                        id: PartId::from_ulid(Ulid::new()),
                        ordinal: 0,
                        part: Part::Text {
                            text: "hello".to_owned(),
                            markdown: false,
                        },
                    }],
                    created_at: ts(now),
                },
                queue: None,
            },
            ts(now),
        )
        .expect("submit human message");
}

fn bot_count(store: &Store) -> i64 {
    store
        .connection()
        .query_row("SELECT COUNT(*) FROM bots", [], |row| row.get(0))
        .expect("count bots")
}

#[test]
fn registered_identity_is_pinned_once() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let mimosa = register(&mut store, "mimosa");
    let session = new_session(&mut store, "mimosa");
    assert_eq!(store.get_chat_session(session).unwrap().sheep_bot_id, None);

    assert_eq!(store.active_bot_id_by_name("mimosa").unwrap(), Some(mimosa));
    let pinned = store.pin_chat_sheep_bot_id(session, mimosa).unwrap();
    assert_eq!(pinned.sheep_bot_id, Some(mimosa));
    assert_eq!(pinned.bot_id, "mimosa", "the display name is untouched");

    // A second pin with another identity never overwrites the first.
    let other = BotId::from_ulid(Ulid::new());
    let again = store.pin_chat_sheep_bot_id(session, other).unwrap();
    assert_eq!(again.sheep_bot_id, Some(mimosa));
}

#[test]
fn unregistered_name_pins_nothing_and_creates_no_bot() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let session = new_session(&mut store, "ghost");

    assert_eq!(store.active_bot_id_by_name("ghost").unwrap(), None);
    assert_eq!(store.get_chat_session(session).unwrap().sheep_bot_id, None);
    assert_eq!(bot_count(&store), 0, "a chat session never registers a bot");
}

#[test]
fn archived_bot_is_not_resolved_and_a_pinned_identity_survives_rename_and_archive() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let mimosa = register(&mut store, "mimosa");
    let session = new_session(&mut store, "mimosa");
    store.pin_chat_sheep_bot_id(session, mimosa).unwrap();

    store
        .connection()
        .execute(
            "UPDATE bots SET name = 'renamed' WHERE bot_id = ?1",
            [mimosa.to_string()],
        )
        .expect("rename bot");
    assert_eq!(
        store.get_chat_session(session).unwrap().sheep_bot_id,
        Some(mimosa),
        "a rename does not move the session to another identity"
    );

    store.archive_bot(mimosa, 5).unwrap();
    assert_eq!(store.active_bot_id_by_name("renamed").unwrap(), None);
    assert_eq!(
        store.get_chat_session(session).unwrap().sheep_bot_id,
        Some(mimosa),
        "archiving keeps the pinned identity; the session stays on its tile"
    );
}

#[test]
fn canvas_feed_reports_only_pinned_sessions_and_never_their_display_name() {
    let directory = tempfile::tempdir().unwrap();
    let path = database_path(&directory);
    let mut store = open(&directory);
    let mimosa = register(&mut store, "mimosa");
    let pinned = new_session(&mut store, "mimosa");
    store.pin_chat_sheep_bot_id(pinned, mimosa).unwrap();
    // A display name that looks like a ULID is still not an identity.
    let lookalike = "01K46SHEEPS000000000000009";
    let unpinned = new_session(&mut store, lookalike);
    write_human(&mut store, pinned, 2);
    write_human(&mut store, unpinned, 3);

    let reader = ReaderStore::open(&path).unwrap();
    let (records, cursor) = reader
        .chat_traffic_after(ChatTrafficCursor::default(), 100)
        .unwrap();

    assert_eq!(records.len(), 1, "the unpinned session emits nothing");
    assert_eq!(records[0].session_bot, mimosa.to_string());
    assert_eq!(records[0].kind, ChatTrafficKind::HumanMessage);
    assert!(
        records.iter().all(|record| record.session_bot != lookalike),
        "no record names a display name"
    );
    assert!(cursor.messages > 0, "rows without a pin are still consumed");
}

#[test]
fn a_pinned_identity_cannot_be_changed_by_an_update() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let mimosa = register(&mut store, "mimosa");
    let other = BotId::from_ulid(Ulid::new());
    let session = new_session(&mut store, "mimosa");
    store.pin_chat_sheep_bot_id(session, mimosa).unwrap();

    let changed = store.connection().execute(
        "UPDATE chat_sessions SET sheep_bot_id = ?2 WHERE id = ?1",
        rusqlite::params![session.to_string(), other.to_string()],
    );
    assert!(changed.is_err(), "the trigger aborts the change");
    let cleared = store.connection().execute(
        "UPDATE chat_sessions SET sheep_bot_id = NULL WHERE id = ?1",
        [session.to_string()],
    );
    assert!(cleared.is_err(), "a pinned identity cannot be cleared");
    assert_eq!(
        store.get_chat_session(session).unwrap().sheep_bot_id,
        Some(mimosa)
    );

    // Re-writing the same value is not a change and stays allowed.
    store
        .connection()
        .execute(
            "UPDATE chat_sessions SET sheep_bot_id = ?2 WHERE id = ?1",
            rusqlite::params![session.to_string(), mimosa.to_string()],
        )
        .expect("same identity is not a change");
}

#[test]
fn migration_13_to_14_keeps_rows_and_adds_a_null_identity() {
    let directory = tempfile::tempdir().unwrap();
    let path = database_path(&directory);
    let session = format!("sess_{}", Ulid::new());
    {
        let mut connection = rusqlite::Connection::open(&path).unwrap();
        sheeps_store::migrations::migrations_through(13)
            .to_latest(&mut connection)
            .unwrap();
        connection
            .execute(
                "INSERT INTO chat_sessions(id, flock_id, bot_id, title, state, paused, connection,
                     adapter_id, terminal_binding_json, terminal_generation, last_seq,
                     created_at_ms, updated_at_ms, archived_at_ms)
                 VALUES (?1, 'test-flock', 'mimosa', 'chat with mimosa', 'ready', 0, 'ok',
                     'fake', NULL, 0, 0, 1, 1, NULL)",
                [&session],
            )
            .unwrap();
    }

    let mut store = Store::open(&path).expect("13 upgrades to latest");
    let version: i64 = store
        .connection()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, sheeps_store::migrations::SCHEMA_VERSION);
    let id = SessionId::parse(&session).unwrap();
    let record = store.get_chat_session(id).unwrap();
    assert_eq!(record.bot_id, "mimosa", "existing rows keep their name");
    assert_eq!(record.sheep_bot_id, None);

    let mimosa = register(&mut store, "mimosa");
    assert_eq!(
        store
            .pin_chat_sheep_bot_id(id, mimosa)
            .unwrap()
            .sheep_bot_id,
        Some(mimosa)
    );
    drop(store);

    // Reopening an upgraded database is a no-op and keeps the pinned identity.
    let mut store = Store::open(&path).expect("reopen at 14");
    assert_eq!(
        store.get_chat_session(id).unwrap().sheep_bot_id,
        Some(mimosa)
    );
}

#[test]
fn schema_rejects_an_identity_that_is_not_a_ulid() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let session = new_session(&mut store, "mimosa");

    let rejected = store.connection().execute(
        "UPDATE chat_sessions SET sheep_bot_id = 'mimosa' WHERE id = ?1",
        [session.to_string()],
    );
    assert!(rejected.is_err(), "a display name is never an identity");
}
