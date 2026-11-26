//! Enrollment, subject duplication, login and enable transitions, and inventory.

use super::*;
use sheeps_core::accounts::{AccountState, AccountTransition};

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
                expected_credential_generation: current
                    .binding
                    .as_ref()
                    .unwrap()
                    .credential_generation,
                expected_subject_hmac: current.subject_hmac.clone(),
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
                expected_credential_generation: current
                    .binding
                    .as_ref()
                    .unwrap()
                    .credential_generation,
                expected_subject_hmac: current.subject_hmac.clone(),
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
fn disabled_login_cannot_resurrect_the_account() {
    let fixture = Fixture::new("disabled-login");
    let mut store = fixture.open();
    let account = create_account(&mut store, "a", vec!["account:a".to_owned()]);
    store
        .set_account_state(crate::SetAccountState {
            account_id: "a".to_owned(),
            expected_generation: account.generation,
            transition: AccountTransition::Disabled,
            actor: "uid:test".to_owned(),
            updated_at_ms: 5_000,
        })
        .unwrap();

    assert!(matches!(
        store.begin_login("a", "uid:test", 6_000),
        Err(StoreError::Conflict(_))
    ));
    let disabled = store.account("a").unwrap();
    assert_eq!(disabled.state, AccountState::Disabled);
    assert!(
        !store
            .record_quota_observation(RecordQuotaObservation {
                account_id: "a".to_owned(),
                expected_generation: disabled.generation,
                expected_credential_generation: disabled
                    .binding
                    .as_ref()
                    .unwrap()
                    .credential_generation,
                runtime_generation: "runtime-late".to_owned(),
                authenticated: true,
                evidence_hash: "c".repeat(64),
                issue_codes: Vec::new(),
                windows: Vec::new(),
                snapshot_complete: true,
                observed_at_ms: 7_000,
            })
            .unwrap()
    );
    assert_eq!(store.account("a").unwrap().state, AccountState::Disabled);
}

#[test]
fn enable_only_accepts_disabled_and_never_coerces_auth_states() {
    let fixture = Fixture::new("enable");
    let mut store = fixture.open();
    let account = create_account(&mut store, "a", vec!["account:a".to_owned()]);
    assert!(matches!(
        store.set_account_state(crate::SetAccountState {
            account_id: "a".to_owned(),
            expected_generation: account.generation,
            transition: AccountTransition::Enabled,
            actor: "uid:test".to_owned(),
            updated_at_ms: 5_000,
        }),
        Err(StoreError::Conflict(_))
    ));

    let enrollment = store.begin_login("a", "uid:test", 6_000).unwrap();
    let pending = store.account("a").unwrap();
    assert!(matches!(
        store.set_account_state(crate::SetAccountState {
            account_id: "a".to_owned(),
            expected_generation: pending.generation,
            transition: AccountTransition::Enabled,
            actor: "uid:test".to_owned(),
            updated_at_ms: 7_000,
        }),
        Err(StoreError::Conflict(_))
    ));
    assert!(
        store
            .fail_login("a", enrollment.expected_generation, "uid:test", 8_000)
            .unwrap()
    );
    let needs_auth = store.account("a").unwrap();
    assert_eq!(needs_auth.state, AccountState::NeedsAuth);
    assert!(matches!(
        store.set_account_state(crate::SetAccountState {
            account_id: "a".to_owned(),
            expected_generation: needs_auth.generation,
            transition: AccountTransition::Enabled,
            actor: "uid:test".to_owned(),
            updated_at_ms: 9_000,
        }),
        Err(StoreError::Conflict(_))
    ));

    let disabled = store
        .set_account_state(crate::SetAccountState {
            account_id: "a".to_owned(),
            expected_generation: needs_auth.generation,
            transition: AccountTransition::Disabled,
            actor: "uid:test".to_owned(),
            updated_at_ms: 10_000,
        })
        .unwrap();
    let enabled = store
        .set_account_state(crate::SetAccountState {
            account_id: "a".to_owned(),
            expected_generation: disabled.generation,
            transition: AccountTransition::Enabled,
            actor: "uid:test".to_owned(),
            updated_at_ms: 11_000,
        })
        .unwrap();
    assert_eq!(enabled.state, AccountState::Ready);
}

#[test]
fn pending_login_rejects_probe_state_changes_and_enrollment_uses_subject_cas() {
    let fixture = Fixture::new("pending-probe");
    let mut store = fixture.open();
    let _account = create_account(&mut store, "a", vec!["account:a".to_owned()]);
    let enrollment = store.begin_login("a", "uid:test", 5_000).unwrap();
    let pending = store.account("a").unwrap();
    assert_eq!(pending.state, AccountState::PendingLogin);
    assert!(
        store
            .claim_account_probe("a", "uid:test", 5_100, 60_000)
            .unwrap()
            .is_none()
    );
    assert!(
        !store
            .record_quota_observation(RecordQuotaObservation {
                account_id: "a".to_owned(),
                expected_generation: pending.generation,
                expected_credential_generation: pending
                    .binding
                    .as_ref()
                    .unwrap()
                    .credential_generation,
                runtime_generation: "runtime-probe".to_owned(),
                authenticated: true,
                evidence_hash: "d".repeat(64),
                issue_codes: Vec::new(),
                windows: Vec::new(),
                snapshot_complete: true,
                observed_at_ms: 5_200,
            })
            .unwrap()
    );
    assert_eq!(
        store.account("a").unwrap().state,
        AccountState::PendingLogin
    );

    assert!(
        !store
            .complete_enrollment(CompleteEnrollment {
                account_id: "a".to_owned(),
                expected_generation: enrollment.expected_generation,
                expected_credential_generation: pending
                    .binding
                    .as_ref()
                    .unwrap()
                    .credential_generation,
                expected_subject_hmac: Some("wrong-subject".to_owned()),
                runtime_generation: "runtime-login".to_owned(),
                cli_version: "codex-test 1.0.0".to_owned(),
                protocol_version: "stdio-jsonrpc-v2".to_owned(),
                credential_generation: pending.binding.as_ref().unwrap().credential_generation,
                subject_hmac: None,
                distinct_subject_status: DistinctSubjectStatus::Unknown,
                models: vec!["gpt-test".to_owned()],
                continuity_mode: ContinuityMode::OpaqueCli,
                authenticated: true,
                updated_at_ms: 5_300,
            })
            .unwrap()
    );
    assert_eq!(
        store.account("a").unwrap().state,
        AccountState::PendingLogin
    );
}

#[test]
fn direct_and_ticket_probes_share_one_fenced_account_scope() {
    let fixture = Fixture::new("probe-lock");
    let mut store = fixture.open();
    let account = create_account(&mut store, "a", vec!["account:a".to_owned()]);
    observe(&mut store, &account, 100.0, Some(5_000), "account:a");
    let AdmitOutcome::Waiting { ticket_id, .. } =
        admit(&mut store, request("run-1", &account.pool_id), 5_000)
    else {
        panic!("expected waiting outcome");
    };

    let first = store
        .claim_account_probe("a", "uid:first", 5_000, 60_000)
        .unwrap()
        .unwrap();
    assert_eq!(
        first.scope_key,
        sheeps_core::accounts::quota::probe_scope_key("a")
    );
    assert!(
        store
            .claim_account_probe("a", "uid:second", 5_001, 60_000)
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .claim_ticket_probes(ClaimTicketProbes {
                ticket_id,
                expected_generation: 1,
                owner: "uid:ticket".to_owned(),
                now_ms: 5_001,
                lease_ttl_ms: 60_000,
            })
            .unwrap()
            .is_empty()
    );
    store.release_probe(&first, 5_002).unwrap();
    let second = store
        .claim_account_probe("a", "uid:second", 5_003, 60_000)
        .unwrap()
        .unwrap();
    assert!(second.generation > first.generation);
}

#[test]
fn complete_quota_snapshot_removes_absent_windows_and_null_metadata() {
    let fixture = Fixture::new("quota-snapshot");
    let mut store = fixture.open();
    let account = create_account(&mut store, "a", vec!["account:a".to_owned()]);
    let binding = account.binding.as_ref().unwrap();
    let mut windows = Vec::new();
    for (dimension, reset) in [("primary", Some(20_000)), ("secondary", Some(30_000))] {
        windows.push(NewQuotaWindow {
            window_key: format!("window-{dimension}"),
            scope_key: "account:a".to_owned(),
            limit_id: "codex".to_owned(),
            dimension: dimension.to_owned(),
            model_family: None,
            used_percent: Some(100.0),
            reset_at_ms: reset,
            not_before_ms: None,
            blocking: true,
            blocking_known: true,
            source: "test".to_owned(),
            confidence: "provider_reported".to_owned(),
            observed_at_ms: 4_000,
            expires_at_ms: None,
        });
    }
    assert!(
        store
            .record_quota_observation(RecordQuotaObservation {
                account_id: "a".to_owned(),
                expected_generation: account.generation,
                expected_credential_generation: binding.credential_generation,
                runtime_generation: "runtime-1".to_owned(),
                authenticated: true,
                evidence_hash: "e".repeat(64),
                issue_codes: Vec::new(),
                windows,
                snapshot_complete: true,
                observed_at_ms: 4_000,
            })
            .unwrap()
    );
    let current = store.account("a").unwrap();
    assert_eq!(current.quota_windows.len(), 2);
    assert!(
        store
            .record_quota_observation(RecordQuotaObservation {
                account_id: "a".to_owned(),
                expected_generation: current.generation,
                expected_credential_generation: current
                    .binding
                    .as_ref()
                    .unwrap()
                    .credential_generation,
                runtime_generation: "runtime-2".to_owned(),
                authenticated: true,
                evidence_hash: "f".repeat(64),
                issue_codes: Vec::new(),
                windows: vec![NewQuotaWindow {
                    window_key: "window-primary".to_owned(),
                    scope_key: "account:a".to_owned(),
                    limit_id: "codex".to_owned(),
                    dimension: "primary".to_owned(),
                    model_family: None,
                    used_percent: Some(100.0),
                    reset_at_ms: None,
                    not_before_ms: None,
                    blocking: true,
                    blocking_known: true,
                    source: "test".to_owned(),
                    confidence: "provider_reported".to_owned(),
                    observed_at_ms: 5_000,
                    expires_at_ms: None,
                }],
                snapshot_complete: true,
                observed_at_ms: 5_000,
            })
            .unwrap()
    );
    let snapshot = store.account("a").unwrap();
    assert_eq!(snapshot.quota_windows.len(), 1);
    assert_eq!(snapshot.quota_windows[0].dimension, "primary");
    assert_eq!(snapshot.quota_windows[0].reset_at_ms, None);
}

#[test]
fn resume_reschedules_and_probe_failure_persists_backoff() {
    let fixture = Fixture::new("resume-backoff");
    let mut store = fixture.open();
    let account = create_account(&mut store, "a", vec!["account:a".to_owned()]);
    observe(&mut store, &account, 100.0, Some(50_000), "account:a");
    let AdmitOutcome::Waiting { ticket_id, .. } =
        admit(&mut store, request("run-1", &account.pool_id), 5_000)
    else {
        panic!("expected waiting outcome");
    };
    let generation = store.wait_ticket(&ticket_id).unwrap().generation;
    store
        .change_wait_state(ChangeWaitState {
            ticket_id: ticket_id.clone(),
            expected_generation: generation,
            state: WaitState::Paused,
            actor: "uid:test".to_owned(),
            now_ms: 6_000,
        })
        .unwrap();
    let paused = store.wait_ticket(&ticket_id).unwrap();
    let resumed = store
        .change_wait_state(ChangeWaitState {
            ticket_id: ticket_id.clone(),
            expected_generation: paused.generation,
            state: WaitState::Waiting,
            actor: "uid:test".to_owned(),
            now_ms: 7_000,
        })
        .unwrap();
    assert_eq!(resumed.wake_at_ms, Some(7_000));
    assert_eq!(store.due_wait_tickets(7_000, 10).unwrap().len(), 1);
    assert!(
        store
            .reschedule_wait_after_probe_failure(RescheduleWaitAfterProbeFailure {
                ticket_id: ticket_id.clone(),
                expected_generation: resumed.generation,
                error_code: "timeout".to_owned(),
                now_ms: 8_000,
            })
            .unwrap()
    );
    let backed_off = store.wait_ticket(&ticket_id).unwrap();
    assert_eq!(backed_off.probe_count, 1);
    assert_eq!(backed_off.wake_at_ms, Some(908_000));
    assert!(store.due_wait_tickets(8_000, 10).unwrap().is_empty());
}

#[test]
fn authentication_repair_wakes_a_ticket_without_a_quota_timer() {
    let fixture = Fixture::new("auth-wake");
    let mut store = fixture.open();
    let account = create_account(&mut store, "a", vec!["account:a".to_owned()]);
    let enrollment = store.begin_login("a", "uid:test", 5_000).unwrap();
    assert!(
        store
            .fail_login("a", enrollment.expected_generation, "uid:test", 6_000)
            .unwrap()
    );
    let AdmitOutcome::Waiting {
        ticket_id,
        reason,
        wake_at_ms,
        ..
    } = admit(&mut store, request("run-1", &account.pool_id), 7_000)
    else {
        panic!("expected waiting outcome");
    };
    assert_eq!(reason, sheeps_core::accounts::WaitReason::Authentication);
    assert_eq!(wake_at_ms, None);
    complete_login(&mut store, "a", None);
    assert_eq!(
        store.wait_ticket(&ticket_id).unwrap().wake_at_ms,
        Some(3_000)
    );
}

#[test]
fn expired_lease_requires_fenced_reconciliation_before_capacity_is_reused() {
    let fixture = Fixture::new("lease-reconcile");
    let mut store = fixture.open();
    let account = create_account(&mut store, "a", vec!["account:a".to_owned()]);
    let AdmitOutcome::Selected {
        lease_id,
        fencing_token,
        ..
    } = admit(&mut store, request("run-1", &account.pool_id), 5_000)
    else {
        panic!("expected selected outcome");
    };
    let heartbeat = store
        .heartbeat_account_lease(HeartbeatAccountLease {
            lease_id: lease_id.clone(),
            owner: "uid:test".to_owned(),
            expected_fencing_token: fencing_token,
            lease_ttl_ms: 120_000,
            now_ms: 6_000,
        })
        .unwrap();
    assert_eq!(heartbeat.expires_at_ms, 126_000);
    assert!(matches!(
        store.heartbeat_account_lease(HeartbeatAccountLease {
            lease_id: lease_id.clone(),
            owner: "uid:test".to_owned(),
            expected_fencing_token: fencing_token + 1,
            lease_ttl_ms: 120_000,
            now_ms: 6_001,
        }),
        Err(StoreError::Conflict(_))
    ));
    assert_eq!(
        store.account_lease(&lease_id, 126_001).unwrap().status,
        LeaseStatus::Expired
    );
    assert_eq!(store.account("a").unwrap().active_leases, 1);
    assert!(matches!(
        store.admit_route(AdmitRoute {
            request: request("run-1", &account.pool_id),
            owner: "uid:test".to_owned(),
            reserved_tokens: 123,
            reserved_spend_micros: 456,
            lease_ttl_ms: 60_000,
            now_ms: 126_001,
        }),
        Err(StoreError::Conflict(_))
    ));
    let reconciled = store
        .reconcile_account_lease(ReconcileAccountLease {
            lease_id: lease_id.clone(),
            owner: "uid:test".to_owned(),
            expected_fencing_token: fencing_token,
            action: LeaseReconciliationAction::Abandon,
            reason: "executor stopped after crash".to_owned(),
            now_ms: 126_002,
        })
        .unwrap();
    assert_eq!(reconciled.status, LeaseStatus::Reconciled);
    assert_eq!(
        reconciled.reconciliation_state,
        ReconciliationState::Reconciled
    );
    assert_eq!(store.account("a").unwrap().active_leases, 0);
    let route_state: String = store
        .connection()
        .query_row(
            "SELECT reconciliation_state FROM route_selection WHERE lease_id = ?1",
            [&lease_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(route_state, "reconciled");
    assert!(matches!(
        admit(&mut store, request("run-1", &account.pool_id), 126_003),
        AdmitOutcome::Selected {
            fencing_token: 2,
            ..
        }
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
use std::path::PathBuf;

use super::*;
use crate::{
    HeartbeatAccountLease, ReconcileAccountLease, ReleaseAccountLease,
    RescheduleWaitAfterProbeFailure,
};
use sheeps_core::accounts::{
    AccountState, LeaseReconciliationAction, LeaseStatus, ReconciliationState,
};
