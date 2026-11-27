// Each integration test binary includes this module and uses only part of it.
#![allow(dead_code)]

use std::path::PathBuf;

use sheeps_core::ids::{BotId, RunId};
use sheeps_core::model::RunState;
use sheeps_store::model::{
    CreateRunCommand, EventInput, NewBot, NewBotVersion, NewRun, OutboxDraft,
};
use sheeps_store::model::{EventKind, StoredDomainEvent};
use sheeps_store::{Sha256Hash, Store};
use ulid::Ulid;

pub fn hash(label: &str) -> Sha256Hash {
    use sha2::{Digest, Sha256};
    Sha256Hash::parse(&format!("{:x}", Sha256::digest(label.as_bytes()))).expect("hash de teste")
}

pub fn database_path(directory: &tempfile::TempDir) -> PathBuf {
    directory.path().join("state.sqlite3")
}

pub fn event(run_id: Option<RunId>, payload: serde_json::Value, now: i64) -> EventInput {
    EventInput {
        event_id: Ulid::new(),
        kind: EventKind::Note,
        payload,
        run_id,
        attempt_id: None,
        occurred_at_ms: now,
        actor: Some("test".to_owned()),
        correlation_id: None,
        source: Some("test".to_owned()),
        source_event_id: None,
        core_instance_id: None,
        core_seq: None,
    }
}

pub fn outbox(run_id: RunId, key: &str, now: i64) -> OutboxDraft {
    OutboxDraft {
        outbox_id: Ulid::new(),
        aggregate_type: "run".to_owned(),
        aggregate_id: run_id.to_string(),
        kind: "run.requested".to_owned(),
        event_version: 1,
        consumer: "herdr".to_owned(),
        payload: serde_json::json!({"run": run_id.to_string()}),
        idempotency_key: key.to_owned(),
        available_at_ms: now,
    }
}

pub fn create_bot(store: &mut Store, now: i64) -> BotId {
    let bot_id = BotId::from_ulid(Ulid::new());
    store
        .create_bot(NewBot {
            bot_id,
            name: format!("bot-{bot_id}"),
            role: Some("worker".to_owned()),
            provider: Some("test".to_owned()),
            workspace: Some("/tmp/workspace".to_owned()),
            policy_version: Some("v1".to_owned()),
            created_at_ms: now,
        })
        .expect("criar bot");
    store
        .create_bot_version(NewBotVersion {
            bot_id,
            version: 1,
            spec: serde_json::json!({"argv": ["echo", "ok"]}),
            spec_hash: hash("spec"),
            policy_snapshot: serde_json::json!({"allow": ["terminal"]}),
            policy_hash: hash("policy"),
            created_at_ms: now,
        })
        .expect("criar versão");
    bot_id
}

pub fn run_command(
    bot_id: BotId,
    now: i64,
    idempotency: Option<sheeps_store::model::IdempotencyKey>,
    outbox: Option<OutboxDraft>,
) -> CreateRunCommand {
    let run_id = RunId::from_ulid(Ulid::new());
    CreateRunCommand {
        run: NewRun {
            run_id,
            bot_id,
            bot_version: 1,
            thread_id: None,
            task_id: None,
            spec_hash: hash("spec"),
            policy_version: "v1".to_owned(),
            acceptance: serde_json::json!({"exit_code": 0}),
            desired_state: RunState::Queued,
            observed_state: RunState::Unknown,
            request_hash: hash("request"),
            idempotency,
            created_at_ms: now,
        },
        event: event(Some(run_id), serde_json::json!({"to": "queued"}), now),
        outbox,
    }
}

pub fn create_run(store: &mut Store, bot_id: BotId, now: i64) -> RunId {
    let command = run_command(bot_id, now, None, None);
    let run_id = command.run.run_id;
    store.create_run(command).expect("criar run");
    run_id
}

pub fn domain_event(kind: EventKind, payload: serde_json::Value) -> StoredDomainEvent {
    StoredDomainEvent {
        event_id: Ulid::new(),
        kind,
        payload,
    }
}
