use sheeps_core::accounts::{ContinuityMode, RouteRequest};
use sheeps_core::ids::{BotId, RunId};
use ulid::Ulid;

use crate::account_model::AdmitRoute;
use crate::idempotency::lookup_receipt;
use crate::model::{RunFilter, TimelinePage};
use crate::{ReaderStore, Store, StoreError};

struct Fixture {
    _directory: tempfile::TempDir,
    path: std::path::PathBuf,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(format!("{name}.sqlite3"));
        Self {
            _directory: directory,
            path,
        }
    }

    fn open(&self) -> Store {
        Store::open(&self.path).unwrap()
    }

    fn reader(&self) -> ReaderStore {
        ReaderStore::open(&self.path).unwrap()
    }
}

fn disable_guards(store: &Store) {
    store
        .connection()
        .execute_batch("PRAGMA foreign_keys = OFF; PRAGMA ignore_check_constraints = ON;")
        .unwrap();
}

#[test]
fn corrupt_bot_and_bot_version_rows_return_corrupt() {
    let fixture = Fixture::new("corrupt_bots");
    let store = fixture.open();
    disable_guards(&store);

    store
        .connection()
        .execute(
            "INSERT INTO bots(bot_id, name, created_at_ms, updated_at_ms)
             VALUES ('invalid-bot-id', 'broken', 1, 1)",
            [],
        )
        .unwrap();
    assert!(matches!(store.list_bots(10, 0), Err(StoreError::Corrupt)));

    let bot_id = BotId::from_ulid(Ulid::new());
    store
        .connection()
        .execute(
            "INSERT INTO bot_versions(bot_id, version, spec_json, spec_hash,
                 policy_snapshot_json, policy_hash, created_at_ms)
             VALUES (?1, 1, '{bad', 'bad-hash', '{}', ?2, 1)",
            rusqlite::params![bot_id.to_string(), "0".repeat(64)],
        )
        .unwrap();
    assert!(matches!(
        store.get_bot_version(bot_id, 1),
        Err(StoreError::Corrupt)
    ));
}

#[test]
fn corrupt_run_and_attempt_rows_return_corrupt() {
    let fixture = Fixture::new("corrupt_runs");
    let store = fixture.open();
    disable_guards(&store);

    let run_id = RunId::from_ulid(Ulid::new());
    let bot_id = BotId::from_ulid(Ulid::new());
    store
        .connection()
        .execute(
            "INSERT INTO runs(run_id, bot_id, bot_version, spec_hash, policy_version,
                 acceptance_json, desired_state, observed_state, request_hash,
                 created_at_ms, updated_at_ms)
             VALUES (?1, ?2, 1, ?3, 'v1', '{bad', 'queued', 'queued', ?3, 1, 1)",
            rusqlite::params![run_id.to_string(), bot_id.to_string(), "0".repeat(64)],
        )
        .unwrap();
    assert!(matches!(store.get_run(run_id), Err(StoreError::Corrupt)));
    assert!(matches!(
        store.list_runs(RunFilter {
            bot_id: None,
            desired_state: None,
            before_created_at_ms: None,
            before_run_id: None,
            limit: 10,
        }),
        Err(StoreError::Corrupt)
    ));

    let attempt_id = Ulid::new();
    store
        .connection()
        .execute(
            "INSERT INTO run_attempts(attempt_id, run_id, attempt_no, desired_state,
                 observed_state, started_at_ms, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, 1, 'bogus', 'queued', 1, 1, 1)",
            rusqlite::params![attempt_id.to_string(), run_id.to_string()],
        )
        .unwrap();
    assert!(matches!(
        store.get_attempt(attempt_id),
        Err(StoreError::Corrupt)
    ));
}

#[test]
fn corrupt_approval_artifact_schedule_lease_and_setting_rows_return_corrupt() {
    let fixture = Fixture::new("corrupt_controls");
    let store = fixture.open();
    disable_guards(&store);

    let approval_id = Ulid::new();
    let run_id = RunId::from_ulid(Ulid::new());
    store
        .connection()
        .execute(
            "INSERT INTO approvals(approval_id, run_id, action, payload_json, payload_hash,
                 policy_version, requested_by, state, requested_at_ms)
             VALUES (?1, ?2, 'act', '{bad', ?3, 'v1', 'user', 'pending', 1)",
            rusqlite::params![approval_id.to_string(), run_id.to_string(), "0".repeat(64)],
        )
        .unwrap();
    assert!(matches!(
        store.get_approval(approval_id),
        Err(StoreError::Corrupt)
    ));

    let artifact_id = Ulid::new();
    store
        .connection()
        .execute(
            "INSERT INTO artifacts(artifact_id, run_id, kind, relative_path, sha256,
                 size_bytes, verification_state, created_at_ms)
             VALUES (?1, ?2, 'log', 'out.log', 'bad-hash', 10, 'pending', 1)",
            rusqlite::params![artifact_id.to_string(), run_id.to_string()],
        )
        .unwrap();
    assert!(matches!(
        store.get_artifact(artifact_id),
        Err(StoreError::Corrupt)
    ));

    let schedule_id = Ulid::new();
    let bot_id = BotId::from_ulid(Ulid::new());
    store
        .connection()
        .execute(
            "INSERT INTO schedules(schedule_id, bot_id, name, cron, timezone, payload_json,
                 payload_hash, state, missed_policy, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, 's', '* * * * *', 'UTC', '{bad', ?3, 'enabled', 'skip', 1, 1)",
            rusqlite::params![schedule_id.to_string(), bot_id.to_string(), "0".repeat(64)],
        )
        .unwrap();
    assert!(matches!(
        store.get_schedule(schedule_id),
        Err(StoreError::Corrupt)
    ));

    store
        .connection()
        .execute(
            "INSERT INTO leases(lease_id, resource_type, resource_key, owner, fencing_token,
                 acquired_at_ms, expires_at_ms)
             VALUES ('ZZZZZZZZZZZZZZZZZZZZZZZZZZ', 'bot', 'k1', 'o1', 1, 1, 1000)",
            [],
        )
        .unwrap();
    assert!(matches!(
        store.get_active_lease("bot", "k1", 10),
        Err(StoreError::Corrupt)
    ));

    store
        .connection()
        .execute(
            "INSERT INTO settings(key, value_json, updated_at_ms) VALUES ('k', '{bad', 1)",
            [],
        )
        .unwrap();
    assert!(matches!(store.get_setting("k"), Err(StoreError::Corrupt)));
}

#[test]
fn corrupt_event_outbox_and_idempotency_rows_return_corrupt() {
    let fixture = Fixture::new("corrupt_events_outbox");
    let store = fixture.open();
    disable_guards(&store);

    let run_id = RunId::from_ulid(Ulid::new());
    let bot_id = BotId::from_ulid(Ulid::new());
    store
        .connection()
        .execute(
            "INSERT INTO runs(run_id, bot_id, bot_version, spec_hash, policy_version,
                 acceptance_json, desired_state, observed_state, request_hash,
                 created_at_ms, updated_at_ms)
             VALUES (?1, ?2, 1, ?3, 'v1', '{}', 'queued', 'queued', ?3, 1, 1)",
            rusqlite::params![run_id.to_string(), bot_id.to_string(), "0".repeat(64)],
        )
        .unwrap();
    store
        .connection()
        .execute(
            "INSERT INTO run_events(event_id, run_id, kind, payload_json, payload_hash, occurred_at_ms)
             VALUES ('ZZZZZZZZZZZZZZZZZZZZZZZZZZ', ?1, 'note', '{}', ?2, 1)",
            rusqlite::params![run_id.to_string(), "0".repeat(64)],
        )
        .unwrap();
    assert!(matches!(
        store.timeline(
            run_id,
            &TimelinePage {
                after_seq: None,
                limit: 10
            }
        ),
        Err(StoreError::Corrupt)
    ));

    store
        .connection()
        .execute(
            "INSERT INTO audit_events(event_id, actor, action, resource_type, resource_id,
                 decision, payload_json, payload_hash, occurred_at_ms)
             VALUES ('ZZZZZZZZZZZZZZZZZZZZZZZZZZ', 'a', 'act', 'res', 'id1', 'allowed', '{}', ?1, 1)",
            rusqlite::params!["0".repeat(64)],
        )
        .unwrap();
    assert!(matches!(
        store.list_audit("res", "id1", 10),
        Err(StoreError::Corrupt)
    ));

    let outbox_id = Ulid::new();
    store
        .connection()
        .execute(
            "INSERT INTO outbox(outbox_id, aggregate_type, aggregate_id, aggregate_seq,
                 kind, event_version, consumer, payload_json, payload_hash, idempotency_key,
                 state, available_at_ms, created_at_ms, updated_at_ms)
             VALUES (?1, 'run', 'r1', 1, 'k', 1, 'c1', '{bad', ?2, 'idem-1', 'pending', 1, 1, 1)",
            rusqlite::params![outbox_id.to_string(), "0".repeat(64)],
        )
        .unwrap();
    assert!(matches!(
        store.get_outbox(outbox_id),
        Err(StoreError::Corrupt)
    ));

    store
        .connection()
        .execute(
            "INSERT INTO command_receipts(scope, key, request_hash, resource_type,
                 resource_id, result_json, created_at_ms)
             VALUES ('s', 'k', 'bad-hash', 'run', 'r1', '{}', 1)",
            [],
        )
        .unwrap();
    assert!(matches!(
        lookup_receipt(store.connection(), "s", "k"),
        Err(StoreError::Corrupt)
    ));
}

#[test]
fn corrupt_account_wait_routing_and_reader_rows_return_corrupt() {
    let fixture = Fixture::new("corrupt_accounts");
    let mut store = fixture.open();
    disable_guards(&store);

    store
        .connection()
        .execute(
            "INSERT INTO account_pool(pool_id, engine, provider, policy_version, created_at_ms, updated_at_ms)
             VALUES ('pool-1', 'codex', 'openai', 'v1', 1, 1)",
            [],
        )
        .unwrap();

    store
        .connection()
        .execute(
            "INSERT INTO wait_ticket(ticket_id, run_id, step_id, pool_id, reason, state,
                 candidate_accounts_json, request_json, queued_at_ms, updated_at_ms)
             VALUES ('t1', 'r1', 'main', 'pool-1', 'capacity', 'waiting', '[]', '{}', 1, 1)",
            [],
        )
        .unwrap();

    store
        .connection()
        .execute(
            "INSERT INTO routing_event(routing_event_id, pool_id, kind, payload_json,
                 payload_hash, occurred_at_ms)
             VALUES ('re1', 'pool-1', 'test', '{bad', ?1, 1)",
            rusqlite::params!["0".repeat(64)],
        )
        .unwrap();

    assert!(matches!(
        store.routing_audit(None, Some("pool-1"), 10),
        Err(StoreError::Corrupt)
    ));

    let reader = fixture.reader();
    assert!(matches!(reader.wait_ticket("t1"), Err(StoreError::Corrupt)));
    assert!(matches!(
        reader.routing_audit(None, Some("pool-1"), 10),
        Err(StoreError::Corrupt)
    ));

    store
        .connection()
        .execute(
            "INSERT INTO account_lease(lease_id, account_id, run_id, owner, fencing_token,
                 acquired_at_ms, expires_at_ms, heartbeat_at_ms)
             VALUES ('l1', 'acc-1', 'run-route-1', 'owner-1', 1, 1, 10000, 1)",
            [],
        )
        .unwrap();
    store
        .connection()
        .execute(
            "INSERT INTO route_selection(route_id, run_id, pool_id, account_id, lease_id,
                 model, workspace, continuity_mode, route_generation, selection_cycle, created_at_ms)
             VALUES ('rt-1', 'run-route-1', 'pool-1', 'acc-1', 'l1', 'gpt', '/tmp', 'bogus', 1, 1, 1)",
            [],
        )
        .unwrap();

    let result = store.admit_route(AdmitRoute {
        request: RouteRequest {
            run_id: "run-route-1".to_owned(),
            attempt_id: None,
            pool_id: "pool-1".to_owned(),
            model: "gpt".to_owned(),
            model_family: None,
            tier: None,
            workspace: "/tmp".to_owned(),
            preferred_account_id: None,
            required_account_id: None,
            current_account_id: None,
            continuity_mode: ContinuityMode::OpaqueCli,
        },
        owner: "owner-1".to_owned(),
        reserved_tokens: 0,
        reserved_spend_micros: 0,
        lease_ttl_ms: 1_000,
        now_ms: 10,
    });
    assert!(matches!(result, Err(StoreError::Corrupt)));
}
