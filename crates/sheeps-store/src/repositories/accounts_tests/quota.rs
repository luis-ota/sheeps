//! Quota snapshots, stale observations, and probe fencing.

use super::*;
use crate::ClaimTicketProbes;
use sheeps_core::accounts::AccountTransition;

#[test]
fn disable_wins_over_a_delayed_quota_observation() {
    let fixture = Fixture::new("stale");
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
                snapshot_complete: true,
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
