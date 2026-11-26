use std::path::PathBuf;

use crate::{
    AccountRecord, AdmitOutcome, AdmitRoute, ChangeWaitState, ClaimTicketProbes,
    CompleteEnrollment, NewAccount, NewQuotaWindow, RecordQuotaObservation, ReleaseAccountLease,
    Store, StoreError,
};
use sheeps_core::accounts::{
    ContinuityMode, DistinctSubjectStatus, ENGINE_CODEX, PROVIDER_OPENAI, RouteRequest,
};

struct Fixture {
    _directory: tempfile::TempDir,
    path: PathBuf,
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
}

fn create_account(store: &mut Store, id: &str, quota_scopes: Vec<String>) -> AccountRecord {
    let now = 1_000_i64;
    let engine_home = store
        .path()
        .parent()
        .unwrap()
        .join("engine-homes")
        .join(format!("{id}-{}", ulid::Ulid::new()));
    store
        .create_account(NewAccount {
            account_id: id.to_owned(),
            engine: ENGINE_CODEX.to_owned(),
            provider: PROVIDER_OPENAI.to_owned(),
            label: format!("label-{id}"),
            priority: 0,
            workspace_scopes: vec!["/workspace".to_owned()],
            quota_scopes,
            credential_ref: format!("codex-managed://{id}"),
            engine_home: engine_home.display().to_string(),
            endpoint_scope: sheeps_core::accounts::DEFAULT_ENDPOINT_SCOPE.to_owned(),
            created_at_ms: now,
        })
        .unwrap();
    complete_login(store, id, None)
}

fn complete_login(store: &mut Store, id: &str, subject_hmac: Option<String>) -> AccountRecord {
    let enrollment = store.begin_login(id, "uid:test", 2_000).unwrap();
    let current = store.account(id).unwrap();
    let credential_generation = current.binding.as_ref().unwrap().credential_generation;
    assert!(
        store
            .complete_enrollment(CompleteEnrollment {
                account_id: id.to_owned(),
                expected_generation: enrollment.expected_generation,
                runtime_generation: format!("runtime-{id}"),
                cli_version: "codex-test 1.0.0".to_owned(),
                protocol_version: "stdio-jsonrpc-v2".to_owned(),
                credential_generation,
                subject_hmac,
                distinct_subject_status: DistinctSubjectStatus::Unknown,
                models: vec!["gpt-test".to_owned()],
                continuity_mode: ContinuityMode::OpaqueCli,
                authenticated: true,
                updated_at_ms: 3_000,
            })
            .unwrap()
    );
    store.account(id).unwrap()
}

fn observe(
    store: &mut Store,
    account: &AccountRecord,
    used_percent: f64,
    reset_at_ms: Option<i64>,
    scope_key: &str,
) {
    let binding = account.binding.as_ref().unwrap();
    assert!(
        store
            .record_quota_observation(RecordQuotaObservation {
                account_id: account.account_id.clone(),
                expected_generation: account.generation,
                expected_credential_generation: binding.credential_generation,
                runtime_generation: "runtime-test".to_owned(),
                authenticated: true,
                evidence_hash: "a".repeat(64),
                issue_codes: Vec::new(),
                windows: vec![NewQuotaWindow {
                    window_key: "window".to_owned(),
                    scope_key: scope_key.to_owned(),
                    limit_id: "codex".to_owned(),
                    dimension: "primary".to_owned(),
                    model_family: None,
                    used_percent: Some(used_percent),
                    reset_at_ms,
                    not_before_ms: None,
                    blocking: used_percent >= 100.0,
                    blocking_known: true,
                    source: "test".to_owned(),
                    confidence: "provider_reported".to_owned(),
                    observed_at_ms: 4_000,
                    expires_at_ms: None,
                }],
                observed_at_ms: 4_000,
            })
            .unwrap()
    );
}

fn request(run_id: &str, pool_id: &str) -> RouteRequest {
    RouteRequest {
        run_id: run_id.to_owned(),
        attempt_id: None,
        pool_id: pool_id.to_owned(),
        model: "gpt-test".to_owned(),
        model_family: None,
        tier: Some("medium".to_owned()),
        workspace: "/workspace".to_owned(),
        preferred_account_id: None,
        required_account_id: None,
        current_account_id: None,
        continuity_mode: ContinuityMode::NewThread,
    }
}

fn admit(store: &mut Store, request: RouteRequest, now_ms: i64) -> AdmitOutcome {
    store
        .admit_route(AdmitRoute {
            request,
            owner: "uid:test".to_owned(),
            reserved_tokens: 123,
            reserved_spend_micros: 456,
            lease_ttl_ms: 60_000,
            now_ms,
        })
        .unwrap()
}

#[test]
fn exhausted_account_rotates_to_the_other_ready_account() {
    let fixture = Fixture::new("rotation");
    let mut store = fixture.open();
    let a = create_account(&mut store, "a", vec!["account:a".to_owned()]);
    let _b = create_account(&mut store, "b", vec!["account:b".to_owned()]);
    observe(&mut store, &a, 100.0, Some(20_000), "account:a");

    let outcome = admit(&mut store, request("run-1", &a.pool_id), 5_000);
    match outcome {
        AdmitOutcome::Selected {
            account_id,
            fencing_token,
            ..
        } => {
            assert_eq!(account_id, "b");
            assert_eq!(fencing_token, 1);
        }
        other => panic!("unexpected outcome: {other:?}"),
    }
    let audit = store.routing_audit(Some("b"), None, 20).unwrap();
    assert!(audit.iter().any(|event| event.kind == "route_selected"));
    let outbox_count: i64 = store
        .connection()
        .query_row(
            "SELECT count(*) FROM outbox WHERE kind = 'account_route_selected'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(outbox_count, 1);
}

#[test]
fn all_exhausted_wait_uses_earliest_fully_eligible_account() {
    let fixture = Fixture::new("wait");
    let mut store = fixture.open();
    let a = create_account(&mut store, "a", vec!["account:a".to_owned()]);
    let b = create_account(&mut store, "b", vec!["account:b".to_owned()]);
    observe(&mut store, &a, 100.0, Some(20_000), "account:a");
    observe(&mut store, &b, 100.0, Some(15_000), "account:b");

    let outcome = admit(&mut store, request("run-1", &a.pool_id), 5_000);
    let AdmitOutcome::Waiting {
        ticket_id,
        wake_at_ms,
        reason,
        ..
    } = outcome
    else {
        panic!("expected waiting outcome");
    };
    assert_eq!(reason, sheeps_core::accounts::WaitReason::Capacity);
    assert_eq!(wake_at_ms, Some(15_000));
    let ticket = store.wait_ticket(&ticket_id).unwrap();
    assert_eq!(ticket.reserved_tokens, 123);
    assert_eq!(ticket.reserved_spend_micros, 456);
    assert_eq!(ticket.owner, "uid:test");
    assert!(store.due_wait_tickets(14_999, 10).unwrap().is_empty());
    assert_eq!(store.due_wait_tickets(15_000, 10).unwrap().len(), 1);
}

#[test]
fn pause_and_cancel_win_over_a_due_wake() {
    let fixture = Fixture::new("pause");
    let mut store = fixture.open();
    let a = create_account(&mut store, "a", vec!["account:a".to_owned()]);
    observe(&mut store, &a, 100.0, Some(10_000), "account:a");
    let AdmitOutcome::Waiting { ticket_id, .. } =
        admit(&mut store, request("run-1", &a.pool_id), 5_000)
    else {
        panic!("expected waiting outcome");
    };
    let generation = store.wait_ticket(&ticket_id).unwrap().generation;
    store
        .change_wait_state(ChangeWaitState {
            ticket_id: ticket_id.clone(),
            expected_generation: generation,
            state: "paused".to_owned(),
            actor: "uid:test".to_owned(),
            now_ms: 9_000,
        })
        .unwrap();
    assert!(
        store
            .claim_ticket_probes(ClaimTicketProbes {
                ticket_id: ticket_id.clone(),
                expected_generation: generation + 1,
                owner: "uid:test".to_owned(),
                now_ms: 10_000,
                lease_ttl_ms: 1_000,
            })
            .unwrap()
            .is_empty()
    );
    let outcome = admit(&mut store, request("run-1", &a.pool_id), 10_000);
    assert!(matches!(outcome, AdmitOutcome::Waiting { .. }));
    let active: i64 = store
        .connection()
        .query_row(
            "SELECT count(*) FROM account_lease WHERE released_at_ms IS NULL",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(active, 0);
}

#[test]
fn disable_wins_over_a_delayed_quota_observation() {
    let fixture = Fixture::new("stale");
    let mut store = fixture.open();
    let account = create_account(&mut store, "a", vec!["account:a".to_owned()]);
    store
        .set_account_state(crate::SetAccountState {
            account_id: "a".to_owned(),
            expected_generation: account.generation,
            state: sheeps_core::accounts::AccountState::Disabled,
            actor: "uid:test".to_owned(),
            updated_at_ms: 5_000,
        })
        .unwrap();
    assert!(
        !store
            .record_quota_observation(RecordQuotaObservation {
                account_id: "a".to_owned(),
                expected_generation: account.generation,
                expected_credential_generation: account
                    .binding
                    .as_ref()
                    .unwrap()
                    .credential_generation,
                runtime_generation: "runtime-late".to_owned(),
                authenticated: true,
                evidence_hash: "b".repeat(64),
                issue_codes: Vec::new(),
                windows: Vec::new(),
                observed_at_ms: 6_000,
            })
            .unwrap()
    );
    assert_eq!(
        store.account("a").unwrap().state,
        sheeps_core::accounts::AccountState::Disabled
    );
    assert!(
        store
            .routing_audit(Some("a"), None, 20)
            .unwrap()
            .iter()
            .any(|event| event.kind == "stale_quota_observation_ignored")
    );
}

#[test]
fn wait_ticket_survives_restart_and_keeps_queue_order() {
    let fixture = Fixture::new("restart");
    let pool_id;
    let first_ticket;
    let second_ticket;
    {
        let mut store = fixture.open();
        let a = create_account(&mut store, "a", vec!["account:a".to_owned()]);
        observe(&mut store, &a, 100.0, Some(50_000), "account:a");
        pool_id = a.pool_id.clone();
        let AdmitOutcome::Waiting { ticket_id, .. } =
            admit(&mut store, request("run-1", &pool_id), 5_000)
        else {
            panic!("expected waiting outcome");
        };
        first_ticket = ticket_id;
        let AdmitOutcome::Waiting { ticket_id, .. } =
            admit(&mut store, request("run-2", &pool_id), 5_100)
        else {
            panic!("expected waiting outcome");
        };
        second_ticket = ticket_id;
    }
    let store = fixture.open();
    let due = store.due_wait_tickets(50_000, 10).unwrap();
    assert_eq!(due.len(), 2);
    assert_eq!(due[0].ticket_id, first_ticket);
    assert_eq!(due[1].ticket_id, second_ticket);
    assert_eq!(due[0].request.model, "gpt-test");
    assert_eq!(due[0].reserved_tokens, 123);
}

#[test]
fn repeated_past_reset_uses_sparse_backoff_instead_of_busy_looping() {
    let fixture = Fixture::new("backoff");
    let mut store = fixture.open();
    let account = create_account(&mut store, "a", vec!["account:a".to_owned()]);
    observe(&mut store, &account, 100.0, Some(5_000), "account:a");
    let AdmitOutcome::Waiting {
        ticket_id,
        wake_at_ms,
        ..
    } = admit(&mut store, request("run-1", &account.pool_id), 5_000)
    else {
        panic!("expected waiting outcome");
    };
    assert_eq!(wake_at_ms, Some(5_000));
    let current = store.account("a").unwrap();
    observe(&mut store, &current, 100.0, Some(5_000), "account:a");
    let AdmitOutcome::Waiting {
        wake_at_ms,
        probe_count,
        ..
    } = admit(&mut store, request("run-1", &account.pool_id), 5_001)
    else {
        panic!("expected waiting outcome");
    };
    assert_eq!(probe_count, 1);
    assert_eq!(wake_at_ms, Some(905_001));
    assert_eq!(store.wait_ticket(&ticket_id).unwrap().probe_count, 1);
}

#[test]
fn only_one_writer_can_own_the_flock() {
    let fixture = Fixture::new("writer");
    let _store = fixture.open();
    assert!(matches!(
        Store::open(&fixture.path),
        Err(StoreError::WriterAlreadyRunning { .. })
    ));
}

#[test]
fn duplicate_subject_is_flagged_and_not_counted_as_independent_capacity() {
    let fixture = Fixture::new("duplicate");
    let mut store = fixture.open();
    let a = create_account(&mut store, "a", vec!["account:a".to_owned()]);
    let _b = create_account(&mut store, "b", vec!["account:b".to_owned()]);
    let enrollment = store.begin_login("a", "uid:test", 5_000).unwrap();
    let current = store.account("a").unwrap();
    assert!(
        store
            .complete_enrollment(CompleteEnrollment {
                account_id: "a".to_owned(),
                expected_generation: enrollment.expected_generation,
                runtime_generation: "runtime-a".to_owned(),
                cli_version: "codex-test 1.0.0".to_owned(),
                protocol_version: "stdio-jsonrpc-v2".to_owned(),
                credential_generation: current.binding.as_ref().unwrap().credential_generation,
                subject_hmac: Some("same-subject".to_owned()),
                distinct_subject_status: DistinctSubjectStatus::Confirmed,
                models: vec!["gpt-test".to_owned()],
                continuity_mode: ContinuityMode::OpaqueCli,
                authenticated: true,
                updated_at_ms: 6_000,
            })
            .unwrap()
    );
    let enrollment = store.begin_login("b", "uid:test", 7_000).unwrap();
    let current = store.account("b").unwrap();
    assert!(
        store
            .complete_enrollment(CompleteEnrollment {
                account_id: "b".to_owned(),
                expected_generation: enrollment.expected_generation,
                runtime_generation: "runtime-b".to_owned(),
                cli_version: "codex-test 1.0.0".to_owned(),
                protocol_version: "stdio-jsonrpc-v2".to_owned(),
                credential_generation: current.binding.as_ref().unwrap().credential_generation,
                subject_hmac: Some("same-subject".to_owned()),
                distinct_subject_status: DistinctSubjectStatus::Confirmed,
                models: vec!["gpt-test".to_owned()],
                continuity_mode: ContinuityMode::OpaqueCli,
                authenticated: true,
                updated_at_ms: 8_000,
            })
            .unwrap()
    );
    assert_eq!(
        store.account("b").unwrap().distinct_subject_status,
        DistinctSubjectStatus::SuspectedDuplicate
    );
    assert!(matches!(
        admit(&mut store, request("run-1", &a.pool_id), 9_000),
        AdmitOutcome::Selected { account_id, .. } if account_id == "a"
    ));
}

#[test]
fn lease_release_requires_owner_and_fencing_token() {
    let fixture = Fixture::new("lease");
    let mut store = fixture.open();
    let a = create_account(&mut store, "a", vec!["account:a".to_owned()]);
    let AdmitOutcome::Selected {
        lease_id,
        fencing_token,
        ..
    } = admit(&mut store, request("run-1", &a.pool_id), 5_000)
    else {
        panic!("expected selected outcome");
    };
    assert!(matches!(
        store.release_account_lease(ReleaseAccountLease {
            lease_id: lease_id.clone(),
            owner: "uid:other".to_owned(),
            expected_fencing_token: fencing_token,
            released_at_ms: 6_000,
        }),
        Err(StoreError::Conflict(_))
    ));
    store
        .release_account_lease(ReleaseAccountLease {
            lease_id,
            owner: "uid:test".to_owned(),
            expected_fencing_token: fencing_token,
            released_at_ms: 6_000,
        })
        .unwrap();
    assert_eq!(store.account("a").unwrap().active_leases, 0);
}

#[test]
fn active_route_is_idempotent_and_its_policy_is_frozen() {
    let fixture = Fixture::new("idempotent");
    let mut store = fixture.open();
    let account = create_account(&mut store, "a", vec!["account:a".to_owned()]);
    let AdmitOutcome::Selected { route_id, .. } =
        admit(&mut store, request("run-1", &account.pool_id), 5_000)
    else {
        panic!("expected selected outcome");
    };
    let AdmitOutcome::Selected {
        route_id: repeated_route,
        ..
    } = admit(&mut store, request("run-1", &account.pool_id), 5_001)
    else {
        panic!("expected idempotent selected outcome");
    };
    assert_eq!(route_id, repeated_route);

    let mut changed = request("run-1", &account.pool_id);
    changed.workspace = "/other".to_owned();
    assert!(matches!(
        store.admit_route(AdmitRoute {
            request: changed,
            owner: "uid:test".to_owned(),
            reserved_tokens: 123,
            reserved_spend_micros: 456,
            lease_ttl_ms: 60_000,
            now_ms: 5_002,
        }),
        Err(StoreError::Conflict(_))
    ));
}

#[test]
fn account_schema_and_inventory_contain_no_auth_token_fields() {
    let fixture = Fixture::new("secrets");
    let mut store = fixture.open();
    let account = create_account(&mut store, "a", vec!["account:a".to_owned()]);
    let sentinel = "seeded-access-token-that-must-never-be-persisted";
    let engine_home = PathBuf::from(&account.binding.as_ref().unwrap().engine_home);
    std::fs::create_dir_all(&engine_home).unwrap();
    std::fs::write(engine_home.join("auth.json"), sentinel).unwrap();
    let schema: String = store
        .connection()
        .query_row(
            "SELECT group_concat(sql, ' ') FROM sqlite_master WHERE type IN ('table', 'trigger')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    for forbidden in ["access_token", "refresh_token", "auth_json", "api_key"] {
        assert!(!schema.to_ascii_lowercase().contains(forbidden));
    }
    let inventory = serde_json::to_string(&store.account("a").unwrap()).unwrap();
    let audit = serde_json::to_string(&store.routing_audit(None, None, 100).unwrap()).unwrap();
    assert!(!inventory.contains(sentinel));
    assert!(!audit.contains(sentinel));
}
