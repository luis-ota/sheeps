//! Real crash: the process dies between transactions and reopening reconciles.
//!
//! The death point comes from the mode environment variable; the child process
//! uses the test binary itself. No automatic resend is ever observed.

mod common;

use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use common::database_path;
use sheeps_core::chat::{MessageId, Origin, Part, PartId, QueueItemId, QueueState, SessionId};
use sheeps_core::time::Timestamp;
use sheeps_store::Store;
use sheeps_store::chat_model::{
    NewChatMessage, NewChatPart, NewChatSession, NewQueueItem, SubmitChatMessage,
};
use ulid::Ulid;

const CHILD_ENV: &str = "SHEEPS_CHAT_CRASH_CHILD";
const MODE_ENV: &str = "SHEEPS_CHAT_CRASH_MODE";
const READY_ENV: &str = "SHEEPS_CHAT_CRASH_READY";

fn ts(value: u64) -> Timestamp {
    Timestamp::from_millis(value)
}

fn open(path: &std::path::Path) -> Store {
    Store::open(path).unwrap()
}

fn seed(store: &mut Store) -> (SessionId, QueueItemId) {
    let session = SessionId::from_ulid(Ulid::new());
    store
        .create_chat_session(NewChatSession {
            id: session,
            flock_id: "crash".to_owned(),
            bot_id: "mimosa".to_owned(),
            title: "crash".to_owned(),
            adapter_id: "fake".to_owned(),
            created_at: ts(1),
        })
        .unwrap();
    let item = QueueItemId::from_ulid(Ulid::new());
    store
        .submit_chat_message(
            SubmitChatMessage {
                session_id: session,
                message: NewChatMessage {
                    id: MessageId::from_ulid(Ulid::new()),
                    turn_id: None,
                    origin: Origin::Human,
                    author_id: Some("tester".into()),
                    reply_to: None,
                    parts: vec![NewChatPart {
                        id: PartId::from_ulid(Ulid::new()),
                        ordinal: 0,
                        part: Part::Text {
                            text: "do not lose me".into(),
                            markdown: false,
                        },
                    }],
                    created_at: ts(2),
                },
                queue: Some(NewQueueItem {
                    id: item,
                    body: "do not lose me".into(),
                    created_at: ts(2),
                    retry_of: None,
                }),
            },
            ts(2),
        )
        .unwrap();
    (session, item)
}

#[test]
fn crash_child_process() {
    let Ok(path) = std::env::var(CHILD_ENV) else {
        return;
    };
    let mode = std::env::var(MODE_ENV).unwrap_or_default();
    let ready = std::env::var(READY_ENV).unwrap();
    let mut store = open(std::path::Path::new(&path));
    let (session, item) = seed(&mut store);
    if mode == "after_claim" {
        store.claim_chat_item(session, ts(3)).unwrap().unwrap();
    }
    std::fs::write(&ready, format!("{session} {item}")).unwrap();
    std::thread::sleep(Duration::from_secs(120));
}

fn wait_ready(path: &std::path::Path) -> String {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Ok(value) = std::fs::read_to_string(path) {
            if !value.trim().is_empty() {
                return value;
            }
        }
        if Instant::now() > deadline {
            panic!("child did not become ready");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn spawn_child(path: &std::path::Path, ready: &std::path::Path, mode: &str) -> Child {
    Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "crash_child_process", "--nocapture"])
        .env(CHILD_ENV, path)
        .env(MODE_ENV, mode)
        .env(READY_ENV, ready)
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap()
}

#[test]
fn death_after_claim_becomes_unknown_without_resend() {
    let directory = tempfile::tempdir().unwrap();
    let path = database_path(&directory);
    let ready = directory.path().join("ready");
    let mut child = spawn_child(&path, &ready, "after_claim");
    let value = wait_ready(&ready);
    child.kill().unwrap();
    let _ = child.wait();
    let mut fields = value.split_whitespace();
    let session = SessionId::parse(fields.next().unwrap()).unwrap();
    let item = QueueItemId::parse(fields.next().unwrap()).unwrap();

    let mut store = open(&path);
    let report = store.reconcile_chat(ts(10)).unwrap();
    assert_eq!(report.items_unknown, 1);
    assert_eq!(
        store.chat_queue_item(item).unwrap().state,
        QueueState::Unknown
    );
    assert!(store.claim_chat_item(session, ts(11)).unwrap().is_none());
    let page = store.chat_timeline(session, 0, 10).unwrap();
    assert_eq!(page.messages.len(), 1, "an accepted message is never lost");
}

#[test]
fn death_after_submit_preserves_queued() {
    let directory = tempfile::tempdir().unwrap();
    let path = database_path(&directory);
    let ready = directory.path().join("ready");
    let mut child = spawn_child(&path, &ready, "after_submit");
    let value = wait_ready(&ready);
    child.kill().unwrap();
    let _ = child.wait();
    let mut fields = value.split_whitespace();
    let session = SessionId::parse(fields.next().unwrap()).unwrap();
    let item = QueueItemId::parse(fields.next().unwrap()).unwrap();

    let mut store = open(&path);
    let report = store.reconcile_chat(ts(10)).unwrap();
    assert_eq!(report.items_unknown, 0);
    assert_eq!(
        store.chat_queue_item(item).unwrap().state,
        QueueState::Queued
    );
    let claimed = store.claim_chat_item(session, ts(11)).unwrap().unwrap();
    assert_eq!(claimed.id, item);
}
