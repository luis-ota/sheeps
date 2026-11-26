//! Store-level account tests, grouped by behaviour. Shared fixtures live here.

mod credential_ref;
mod enrollment;
mod leases;
mod qualification;
mod quota;
mod routes;
mod waits;

use std::path::PathBuf;

use crate::{
    AccountRecord, AdmitOutcome, AdmitRoute, CompleteEnrollment, NewAccount, NewQuotaWindow,
    RecordQuotaObservation, Store, StoreError,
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
                expected_credential_generation: credential_generation,
                expected_subject_hmac: current.subject_hmac.clone(),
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
                    window_key: format!("window-{}", account.account_id),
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
                snapshot_complete: true,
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
fn only_one_writer_can_own_the_flock() {
    let fixture = Fixture::new("writer");
    let _store = fixture.open();
    assert!(matches!(
        Store::open(&fixture.path),
        Err(StoreError::WriterAlreadyRunning { .. })
    ));
}
