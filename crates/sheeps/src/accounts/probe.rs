use std::path::PathBuf;

use serde_json::json;
use sheeps_core::accounts::{AccountState, quota};
use sheeps_store::{AccountRecord, NewQuotaWindow, ProbeClaim, RecordQuotaObservation, Store};
use ulid::Ulid;

use crate::service::AppContext;

use super::AccountCliError;
use super::codex;
use super::runtime::{AccountRuntimeLock, actor, engine_root, now_ms, open_reader_if_present};

pub(super) fn check_account_with_own_probe(
    account_id: &str,
) -> Result<AccountRecord, AccountCliError> {
    let context = AppContext::default();
    let _lock = AccountRuntimeLock::acquire(&engine_root(&context), account_id)?;
    let claim = context
        .open_store()?
        .claim_account_probe(account_id, &actor(), now_ms(), 120_000)?
        .ok_or_else(|| {
            AccountCliError::new(6, "account probe is unavailable or already in progress")
        })?;
    let result = probe_account_locked(account_id, &claim);
    let release = context
        .open_store()
        .and_then(|mut store| store.release_probe(&claim, now_ms()));
    match (result, release) {
        (Ok(account), Ok(())) => Ok(account),
        (Err(error), _) => Err(error),
        (Ok(_), Err(error)) => Err(error.into()),
    }
}

pub(super) fn probe_account(
    account_id: &str,
    claim: &ProbeClaim,
) -> Result<AccountRecord, AccountCliError> {
    let context = AppContext::default();
    let _lock = AccountRuntimeLock::acquire(&engine_root(&context), account_id)?;
    probe_account_locked(account_id, claim)
}

fn probe_account_locked(
    account_id: &str,
    claim: &ProbeClaim,
) -> Result<AccountRecord, AccountCliError> {
    let context = AppContext::default();
    if claim.account_id != account_id || claim.scope_key != quota::probe_scope_key(account_id) {
        return Err(AccountCliError::new(
            6,
            "probe claim does not match the account",
        ));
    }
    if !context
        .open_store()?
        .probe_claim_is_valid(claim, now_ms())?
    {
        return Err(AccountCliError::new(6, "probe claim expired or was fenced"));
    }
    let current = open_reader_if_present()?
        .ok_or_else(|| AccountCliError::new(3, "account store is not initialized"))?
        .account(account_id)?;
    if !matches!(current.state, AccountState::Ready | AccountState::NeedsAuth) {
        return Err(AccountCliError::new(
            6,
            "account state does not permit a quota probe",
        ));
    }
    let engine_home = current
        .binding
        .as_ref()
        .map(|binding| PathBuf::from(&binding.engine_home))
        .ok_or_else(|| AccountCliError::new(3, "engine binding is missing"))?;
    let binary = codex::find_codex_binary()?;
    let mut runtime = codex::CodexRuntime::start(&binary, &engine_home)?;
    let probe = runtime.probe()?;
    if !context
        .open_store()?
        .probe_claim_is_valid(claim, now_ms())?
    {
        return Err(AccountCliError::new(
            6,
            "probe claim expired before persistence",
        ));
    }
    let mut store = context.open_store()?;
    record_probe(&mut store, &current, &probe)?;
    store.account(account_id).map_err(AccountCliError::from)
}

pub(super) fn record_probe(
    store: &mut Store,
    account: &AccountRecord,
    probe: &codex::CodexProbe,
) -> Result<(), AccountCliError> {
    let binding = account
        .binding
        .as_ref()
        .ok_or_else(|| AccountCliError::new(3, "engine binding is missing"))?;
    let (normalized, mut issue_codes, snapshot_complete) = match probe.quota.as_ref() {
        Some(value) => {
            let parsed = quota::parse_codex_rate_limits(&json!({"result": value}));
            (
                parsed.windows,
                parsed
                    .issues
                    .iter()
                    .map(|issue| issue.as_str().to_owned())
                    .collect(),
                parsed.issues.is_empty(),
            )
        }
        None => (Vec::new(), Vec::new(), false),
    };
    issue_codes.extend(probe.quota_issue_codes.iter().cloned());
    let observed_at_ms = now_ms();
    let windows = normalized
        .into_iter()
        .map(|window| NewQuotaWindow {
            window_key: format!("win_{}", Ulid::new()),
            scope_key: quota::probe_scope_key(&account.account_id),
            limit_id: window.limit_id,
            dimension: window.dimension,
            model_family: window.model_family,
            used_percent: window.used_percent,
            reset_at_ms: window.reset_at_ms,
            not_before_ms: window.not_before_ms,
            blocking: window.blocking,
            blocking_known: window.blocking_known,
            source: "codex_account_rate_limits".to_owned(),
            confidence: "provider_reported".to_owned(),
            observed_at_ms,
            expires_at_ms: None,
        })
        .collect();
    let recorded = store.record_quota_observation(RecordQuotaObservation {
        account_id: account.account_id.clone(),
        expected_generation: account.generation,
        expected_credential_generation: binding.credential_generation,
        runtime_generation: probe.runtime_generation.clone(),
        authenticated: probe.account.is_some(),
        evidence_hash: codex::evidence_hash(&json!({"quota": probe.quota})),
        issue_codes,
        windows,
        snapshot_complete,
        observed_at_ms,
    })?;
    if !recorded {
        return Err(AccountCliError::new(
            6,
            "account changed during the probe; stale observation ignored",
        ));
    }
    Ok(())
}
