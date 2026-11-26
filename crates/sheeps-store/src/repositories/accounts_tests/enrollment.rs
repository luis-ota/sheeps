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
