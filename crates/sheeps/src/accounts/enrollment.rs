use std::io::IsTerminal;
use std::path::PathBuf;
use std::time::Duration;

use serde_json::json;
use sheeps_core::accounts::{ContinuityMode, DistinctSubjectStatus, ENGINE_CODEX, PROVIDER_OPENAI};
use sheeps_store::{AccountRecord, CompleteEnrollment, EnrollmentResult, NewAccount};
use ulid::Ulid;

use crate::service::AppContext;

use super::codex;
use super::render::{emit, render_account, render_login_prompt};
use super::runtime::{
    AccountRuntimeLock, actor, canonical_workspace, engine_root, ensure_private_directory, now_ms,
};
use super::{AccountCliError, probe::record_probe};

pub(super) struct AddAccountOptions {
    pub(super) engine: String,
    pub(super) provider: String,
    pub(super) label: String,
    pub(super) workspace: Option<PathBuf>,
    pub(super) priority: i32,
    pub(super) device_code: bool,
    pub(super) login_timeout_secs: u64,
    pub(super) json: bool,
}

pub(super) fn add_account(options: AddAccountOptions) -> Result<(), AccountCliError> {
    let AddAccountOptions {
        engine,
        provider,
        label,
        workspace,
        priority,
        device_code,
        login_timeout_secs,
        json,
    } = options;
    if engine != ENGINE_CODEX || provider != PROVIDER_OPENAI {
        return Err(AccountCliError::new(
            2,
            "only the codex/openai account pool is supported",
        ));
    }
    let label = label.trim().to_owned();
    if label.is_empty() || label.len() > 128 || label.contains('@') {
        return Err(AccountCliError::new(
            2,
            "label must be 1-128 characters and must not be an email address",
        ));
    }
    let workspace = canonical_workspace(workspace)?;
    let context = AppContext::default();
    let account_id = format!("acct_{}", Ulid::new());
    let engine_root = engine_root(&context);
    ensure_private_directory(&engine_root)?;
    let engine_home = engine_root.join(&account_id);
    let enrollment = context.open_store()?.create_account(NewAccount {
        account_id: account_id.clone(),
        engine,
        provider,
        label,
        priority,
        workspace_scopes: vec![workspace],
        quota_scopes: vec![format!("account:{account_id}")],
        credential_ref: format!("codex-managed://{account_id}"),
        engine_home: engine_home.display().to_string(),
        endpoint_scope: sheeps_core::accounts::DEFAULT_ENDPOINT_SCOPE.to_owned(),
        created_at_ms: now_ms(),
    })?;
    let login_type = if device_code {
        codex::LoginType::DeviceCode
    } else {
        codex::LoginType::Browser
    };
    let _lock = AccountRuntimeLock::acquire(&engine_root, &account_id)?;
    let account = login_account_with_enrollment(
        &enrollment,
        login_type,
        Duration::from_secs(login_timeout_secs),
    )?;
    emit(
        json || !std::io::stdout().is_terminal(),
        || json!({"account": account}),
        || render_account(&account),
    )
}

pub(super) fn login_account(
    account_id: &str,
    login_type: codex::LoginType,
    login_timeout: Duration,
) -> Result<AccountRecord, AccountCliError> {
    let context = AppContext::default();
    let _lock = AccountRuntimeLock::acquire(&engine_root(&context), account_id)?;
    let enrollment = context
        .open_store()?
        .begin_login(account_id, &actor(), now_ms())?;
    login_account_with_enrollment(&enrollment, login_type, login_timeout)
}

fn login_account_with_enrollment(
    enrollment: &EnrollmentResult,
    login_type: codex::LoginType,
    login_timeout: Duration,
) -> Result<AccountRecord, AccountCliError> {
    let context = AppContext::default();
    let result = (|| -> Result<AccountRecord, AccountCliError> {
        let binary = codex::find_codex_binary()?;
        let engine_home = PathBuf::from(&enrollment.engine_home);
        let mut runtime = codex::CodexRuntime::start(&binary, &engine_home)?;
        runtime.login(login_type, login_timeout, |prompt| {
            render_login_prompt(&prompt)
        })?;
        let probe = runtime.probe()?;
        let current = context.open_store()?.account(&enrollment.account_id)?;
        let binding = current
            .binding
            .as_ref()
            .ok_or_else(|| AccountCliError::new(3, "engine binding is missing"))?;
        let credential_generation = binding.credential_generation;
        let expected_subject_hmac = current.subject_hmac.clone();
        let key = codex::load_or_create_identity_key(&engine_root(&context))?;
        let subject_hmac = probe
            .account
            .as_ref()
            .and_then(|account| account.email.as_deref())
            .map(|email| codex::subject_fingerprint(email, &key));
        let distinct_subject_status = if subject_hmac.is_some() {
            DistinctSubjectStatus::Confirmed
        } else {
            DistinctSubjectStatus::Unknown
        };
        let authenticated = probe.account.is_some();
        let completed = context
            .open_store()?
            .complete_enrollment(CompleteEnrollment {
                account_id: enrollment.account_id.clone(),
                expected_generation: enrollment.expected_generation,
                expected_credential_generation: credential_generation,
                expected_subject_hmac,
                runtime_generation: probe.runtime_generation.clone(),
                cli_version: probe.cli_version.clone(),
                protocol_version: probe.protocol_version.clone(),
                credential_generation,
                subject_hmac,
                distinct_subject_status,
                models: probe.models.clone(),
                continuity_mode: ContinuityMode::OpaqueCli,
                authenticated,
                updated_at_ms: now_ms(),
            })?;
        if !completed {
            return Err(AccountCliError::new(
                6,
                "account changed while login was in progress; stale login ignored",
            ));
        }
        let current = context.open_store()?.account(&enrollment.account_id)?;
        let mut store = context.open_store()?;
        record_probe(&mut store, &current, &probe)?;
        Ok(store.account(&enrollment.account_id)?)
    })();
    if let Err(error) = &result {
        let _ = context.open_store().and_then(|mut store| {
            store.fail_login(
                &enrollment.account_id,
                enrollment.expected_generation,
                &actor(),
                now_ms(),
            )
        });
        tracing::warn!(account_id = %enrollment.account_id, code = error.code, "account login failed");
    }
    result
}
