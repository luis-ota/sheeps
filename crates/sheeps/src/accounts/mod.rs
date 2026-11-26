//! Account registry, Codex enrollment, quota probing, and capacity coordination.

mod cli;
mod codex;
mod identity;

pub use cli::{AccountAction, AccountsCommand, PoolAction, PoolsCommand, WaitAction};

use std::fs::{File, OpenOptions};
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::time::Duration;

use fs2::FileExt;
use serde_json::{Value, json};
use sheeps_core::accounts::{
    AccountState, ContinuityMode, DistinctSubjectStatus, ENGINE_CODEX, PROVIDER_OPENAI,
    RouteRequest, quota,
};
use sheeps_store::{
    AccountRecord, AdmitOutcome, AdmitRoute, ChangeWaitState, CompleteEnrollment, EnrollmentResult,
    NewAccount, NewQuotaWindow, ProbeClaim, ReaderStore, RecordQuotaObservation,
    ReleaseAccountLease, Store, StoreError, WaitTicketRecord,
};
use ulid::Ulid;

use crate::service::AppContext;

#[derive(Debug)]
pub struct AccountCliError {
    pub code: u8,
    pub message: String,
}

impl AccountCliError {
    fn new(code: u8, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for AccountCliError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl From<StoreError> for AccountCliError {
    fn from(error: StoreError) -> Self {
        match error {
            StoreError::NotFound(_) => Self::new(4, "account resource not found"),
            StoreError::NotInitialized(_) => Self::new(3, "account store is not initialized"),
            StoreError::WriterAlreadyRunning { .. } => {
                Self::new(6, "another coordinator owns this flock")
            }
            StoreError::Conflict(message) => Self::new(6, message),
            StoreError::InvalidValue(message) => Self::new(2, message),
            StoreError::DiskFull => Self::new(3, "account state could not be persisted: disk full"),
            StoreError::PermissionDenied => Self::new(3, "account state permission denied"),
            StoreError::Corrupt => Self::new(3, "account state is corrupt"),
            _ => Self::new(3, "account operation failed"),
        }
    }
}

impl From<CodexError> for AccountCliError {
    fn from(error: CodexError) -> Self {
        Self::new(3, error.to_string())
    }
}

use codex::CodexError;

pub fn run(command: AccountsCommand) -> Result<(), AccountCliError> {
    match command.action {
        AccountAction::Add {
            engine,
            provider,
            label,
            workspace,
            priority,
            device_code,
            login_timeout_secs,
            json,
        } => add_account(AddAccountOptions {
            engine,
            provider,
            label,
            workspace,
            priority,
            device_code,
            login_timeout_secs,
            json,
        }),
        AccountAction::List {
            engine,
            provider,
            include_removed,
            json,
        } => {
            let accounts = match open_reader_if_present()? {
                Some(reader) => {
                    reader.list_accounts(engine.as_deref(), provider.as_deref(), include_removed)?
                }
                None => Vec::new(),
            };
            emit(
                json || !std::io::stdout().is_terminal(),
                || json!({"accounts": accounts}),
                || render_account_list(&accounts),
            )
        }
        AccountAction::Inspect { account_id, json } => {
            let account = open_reader_if_present()?
                .ok_or_else(|| AccountCliError::new(3, "account store is not initialized"))?
                .account(&account_id)?;
            emit(
                json || !std::io::stdout().is_terminal(),
                || json!({"account": account}),
                || render_account(&account),
            )
        }
        AccountAction::Login {
            account_id,
            device_code,
            login_timeout_secs,
            json,
        } => {
            let account = login_account(
                &account_id,
                if device_code {
                    codex::LoginType::DeviceCode
                } else {
                    codex::LoginType::Browser
                },
                Duration::from_secs(login_timeout_secs),
            )?;
            emit(
                json || !std::io::stdout().is_terminal(),
                || json!({"account": account}),
                || render_account(&account),
            )
        }
        AccountAction::Check {
            account_id,
            all,
            json,
        } => {
            if all == account_id.is_some() {
                return Err(AccountCliError::new(
                    2,
                    "choose exactly one of account_id or --all",
                ));
            }
            let ids = if let Some(account_id) = account_id {
                vec![account_id]
            } else {
                open_reader_if_present()?
                    .ok_or_else(|| AccountCliError::new(3, "account store is not initialized"))?
                    .list_accounts(Some(ENGINE_CODEX), Some(PROVIDER_OPENAI), false)?
                    .into_iter()
                    .filter(|account| account.state != AccountState::PendingLogin)
                    .map(|account| account.account_id)
                    .collect()
            };
            let mut accounts = Vec::with_capacity(ids.len());
            for account_id in ids {
                accounts.push(check_account_with_own_probe(&account_id)?);
            }
            emit(
                json || !std::io::stdout().is_terminal(),
                || json!({"accounts": accounts}),
                || render_account_list(&accounts),
            )
        }
        AccountAction::Disable { account_id, json } => {
            let account = change_account_state(&account_id, AccountState::Disabled)?;
            emit(
                json || !std::io::stdout().is_terminal(),
                || json!({"account": account}),
                || render_account(&account),
            )
        }
        AccountAction::Enable { account_id, json } => {
            let account = change_account_state(&account_id, AccountState::Ready)?;
            emit(
                json || !std::io::stdout().is_terminal(),
                || json!({"account": account}),
                || render_account(&account),
            )
        }
        AccountAction::Remove { account_id, json } => {
            let context = AppContext::default();
            let current = context.open_store()?.account(&account_id)?;
            let account = context.open_store()?.remove_account(
                &account_id,
                current.generation,
                &actor(),
                now_ms(),
            )?;
            emit(
                json || !std::io::stdout().is_terminal(),
                || json!({"account": account, "upstream_revoked": false}),
                || {
                    println!(
                        "removed local account {} · upstream credentials were not revoked",
                        crate::sanitize::text(&account.account_id)
                    );
                },
            )
        }
        AccountAction::Audit {
            account_id,
            pool_id,
            limit,
            json,
        } => {
            let events = open_reader_if_present()?
                .ok_or_else(|| AccountCliError::new(3, "account store is not initialized"))?
                .routing_audit(account_id.as_deref(), pool_id.as_deref(), limit)?;
            emit(
                json || !std::io::stdout().is_terminal(),
                || json!({"events": events}),
                || {
                    for event in &events {
                        println!(
                            "{} {} {}",
                            event.occurred_at_ms,
                            crate::sanitize::text(&event.kind),
                            event.account_id.as_deref().unwrap_or("-")
                        );
                    }
                },
            )
        }
        AccountAction::Route {
            run_id,
            pool_id,
            model,
            model_family,
            tier,
            workspace,
            preferred_account_id,
            required_account_id,
            current_account_id,
            continuity,
            owner,
            reserved_tokens,
            reserved_spend_micros,
            lease_ttl_secs,
            json,
        } => {
            if matches!(
                continuity.as_domain(),
                ContinuityMode::NativeResume | ContinuityMode::PortableCheckpoint
            ) {
                return Err(AccountCliError::new(
                    2,
                    "cross-account continuation is not qualified for this adapter",
                ));
            }
            let context = AppContext::default();
            let pool_id = match pool_id {
                Some(pool_id) => pool_id,
                None => resolve_default_pool()?,
            };
            let workspace = canonical_workspace(workspace)?;
            let outcome = context.open_store()?.admit_route(AdmitRoute {
                request: RouteRequest {
                    run_id,
                    attempt_id: None,
                    pool_id,
                    model,
                    model_family,
                    tier,
                    workspace,
                    preferred_account_id,
                    required_account_id,
                    current_account_id,
                    continuity_mode: continuity.as_domain(),
                },
                owner: owner.unwrap_or_else(actor),
                reserved_tokens,
                reserved_spend_micros,
                lease_ttl_ms: lease_ttl_secs.saturating_mul(1_000),
                now_ms: now_ms(),
            })?;
            emit(
                json || !std::io::stdout().is_terminal(),
                || json!({"admission": outcome}),
                || render_admission(&outcome),
            )
        }
        AccountAction::Release {
            lease_id,
            fencing_token,
            owner,
            json,
        } => {
            let context = AppContext::default();
            context
                .open_store()?
                .release_account_lease(ReleaseAccountLease {
                    lease_id: lease_id.clone(),
                    owner: owner.unwrap_or_else(actor),
                    expected_fencing_token: fencing_token,
                    released_at_ms: now_ms(),
                })?;
            emit(
                json || !std::io::stdout().is_terminal(),
                || json!({"released": true, "lease_id": lease_id}),
                || println!("released lease {}", crate::sanitize::text(&lease_id)),
            )
        }
        AccountAction::Wait { action } => match action {
            WaitAction::Inspect { ticket_id, json } => {
                let ticket = open_reader_if_present()?
                    .ok_or_else(|| AccountCliError::new(3, "account store is not initialized"))?
                    .wait_ticket(&ticket_id)?;
                emit(
                    json || !std::io::stdout().is_terminal(),
                    || json!({"ticket": ticket}),
                    || render_ticket(&ticket),
                )
            }
            WaitAction::Pause { ticket_id, json } => change_wait_state(&ticket_id, "paused", json),
            WaitAction::Resume { ticket_id, json } => {
                change_wait_state(&ticket_id, "waiting", json)
            }
            WaitAction::Cancel { ticket_id, json } => {
                change_wait_state(&ticket_id, "cancelled", json)
            }
        },
        AccountAction::Coordinator {
            once,
            interval_ms,
            json,
        } => run_coordinator(once, interval_ms, json),
    }
}

pub fn run_pools(command: PoolsCommand) -> Result<(), AccountCliError> {
    let PoolAction::Inspect { pool_id, json } = command.action;
    let reader = open_reader_if_present()?
        .ok_or_else(|| AccountCliError::new(3, "account store is not initialized"))?;
    let pool_id = match pool_id {
        Some(pool_id) => pool_id,
        None => resolve_default_pool()?,
    };
    let inspection = reader.inspect_pool(&pool_id)?;
    emit(
        json || !std::io::stdout().is_terminal(),
        || json!({"pool": inspection}),
        || render_pool(&inspection),
    )
}

struct AddAccountOptions {
    engine: String,
    provider: String,
    label: String,
    workspace: Option<PathBuf>,
    priority: i32,
    device_code: bool,
    login_timeout_secs: u64,
    json: bool,
}

fn add_account(options: AddAccountOptions) -> Result<(), AccountCliError> {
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
    let _lock = EnrollmentLock::acquire(&engine_root)?;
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

fn login_account(
    account_id: &str,
    login_type: codex::LoginType,
    login_timeout: Duration,
) -> Result<AccountRecord, AccountCliError> {
    let context = AppContext::default();
    let _lock = EnrollmentLock::acquire(&engine_root(&context))?;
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
        let credential_generation = current
            .binding
            .as_ref()
            .map(|binding| binding.credential_generation)
            .ok_or_else(|| AccountCliError::new(3, "engine binding is missing"))?;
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

fn check_account_with_own_probe(account_id: &str) -> Result<AccountRecord, AccountCliError> {
    let context = AppContext::default();
    let claim = context
        .open_store()?
        .claim_account_probe(account_id, &actor(), now_ms(), 60_000)?
        .ok_or_else(|| AccountCliError::new(6, "an account probe is already in progress"))?;
    let result = probe_account(account_id, &claim);
    let release = context
        .open_store()
        .and_then(|mut store| store.release_probe(&claim, now_ms()));
    match (result, release) {
        (Ok(account), Ok(())) => Ok(account),
        (Err(error), _) => Err(error),
        (Ok(_), Err(error)) => Err(error.into()),
    }
}

fn probe_account(account_id: &str, _claim: &ProbeClaim) -> Result<AccountRecord, AccountCliError> {
    let context = AppContext::default();
    let current = open_reader_if_present()?
        .ok_or_else(|| AccountCliError::new(3, "account store is not initialized"))?
        .account(account_id)?;
    if current.state == AccountState::Removed {
        return Err(AccountCliError::new(4, "account not found"));
    }
    let engine_home = current
        .binding
        .as_ref()
        .map(|binding| PathBuf::from(&binding.engine_home))
        .ok_or_else(|| AccountCliError::new(3, "engine binding is missing"))?;
    let binary = codex::find_codex_binary()?;
    let mut runtime = codex::CodexRuntime::start(&binary, &engine_home)?;
    let probe = runtime.probe()?;
    let mut store = context.open_store()?;
    record_probe(&mut store, &current, &probe)?;
    store.account(account_id).map_err(AccountCliError::from)
}

fn record_probe(
    store: &mut Store,
    account: &AccountRecord,
    probe: &codex::CodexProbe,
) -> Result<(), AccountCliError> {
    let binding = account
        .binding
        .as_ref()
        .ok_or_else(|| AccountCliError::new(3, "engine binding is missing"))?;
    let (normalized, mut issue_codes) = match probe.quota.as_ref() {
        Some(value) => {
            let parsed = quota::parse_codex_rate_limits(&json!({"result": value}));
            (
                parsed.windows,
                parsed
                    .issues
                    .into_iter()
                    .map(|issue| issue.as_str().to_owned())
                    .collect(),
            )
        }
        None => (Vec::new(), Vec::new()),
    };
    issue_codes.extend(probe.quota_issue_codes.iter().cloned());
    let windows = normalized
        .into_iter()
        .map(|window| NewQuotaWindow {
            window_key: format!("win_{}", Ulid::new()),
            scope_key: format!("account:{}", account.account_id),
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
            observed_at_ms: now_ms(),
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
        observed_at_ms: now_ms(),
    })?;
    if !recorded {
        return Err(AccountCliError::new(
            6,
            "account changed during the probe; stale observation ignored",
        ));
    }
    Ok(())
}

fn change_account_state(
    account_id: &str,
    state: AccountState,
) -> Result<AccountRecord, AccountCliError> {
    let context = AppContext::default();
    let current = context.open_store()?.account(account_id)?;
    context
        .open_store()?
        .set_account_state(sheeps_store::SetAccountState {
            account_id: account_id.to_owned(),
            expected_generation: current.generation,
            state,
            actor: actor(),
            updated_at_ms: now_ms(),
        })
        .map_err(AccountCliError::from)
}

fn change_wait_state(ticket_id: &str, state: &str, json: bool) -> Result<(), AccountCliError> {
    let context = AppContext::default();
    let current = context.open_store()?.wait_ticket(ticket_id)?;
    let ticket = context.open_store()?.change_wait_state(ChangeWaitState {
        ticket_id: ticket_id.to_owned(),
        expected_generation: current.generation,
        state: state.to_owned(),
        actor: actor(),
        now_ms: now_ms(),
    })?;
    emit(
        json || !std::io::stdout().is_terminal(),
        || json!({"ticket": ticket}),
        || render_ticket(&ticket),
    )
}

fn run_coordinator(once: bool, interval_ms: u64, json: bool) -> Result<(), AccountCliError> {
    if interval_ms == 0 {
        return Err(AccountCliError::new(2, "interval_ms must be positive"));
    }
    let _coordinator_lock = CoordinatorLock::acquire(&engine_root(&AppContext::default()))?;
    loop {
        let processed = coordinator_tick()?;
        if once {
            emit(
                json || !std::io::stdout().is_terminal(),
                || json!({"processed": processed}),
                || println!("coordinator tick processed {processed} wait ticket(s)"),
            )?;
            break;
        }
        std::thread::sleep(Duration::from_millis(interval_ms));
    }
    Ok(())
}

fn coordinator_tick() -> Result<usize, AccountCliError> {
    let context = AppContext::default();
    let due = context.open_store()?.due_wait_tickets(now_ms(), 16)?;
    let mut processed = 0;
    for ticket in due {
        let claims =
            context
                .open_store()?
                .claim_ticket_probes(sheeps_store::ClaimTicketProbes {
                    ticket_id: ticket.ticket_id.clone(),
                    expected_generation: ticket.generation,
                    owner: actor(),
                    now_ms: now_ms(),
                    lease_ttl_ms: 60_000,
                })?;
        for claim in &claims {
            let probe_result = probe_account(&claim.account_id, claim);
            let release = context
                .open_store()
                .and_then(|mut store| store.release_probe(claim, now_ms()));
            if let Err(error) = probe_result {
                let _ = release;
                return Err(error);
            }
            release?;
        }
        let current = context.open_store()?.wait_ticket(&ticket.ticket_id)?;
        if current.state != "waiting" {
            continue;
        }
        let outcome = context.open_store()?.admit_route(AdmitRoute {
            request: current.request.clone(),
            owner: current.owner.clone(),
            reserved_tokens: current.reserved_tokens,
            reserved_spend_micros: current.reserved_spend_micros,
            lease_ttl_ms: current.lease_ttl_ms,
            now_ms: now_ms(),
        })?;
        if matches!(outcome, AdmitOutcome::Selected { .. }) {
            processed += 1;
        }
    }
    Ok(processed)
}

fn resolve_default_pool() -> Result<String, AccountCliError> {
    let pools = open_reader_if_present()?
        .ok_or_else(|| AccountCliError::new(3, "account store is not initialized"))?
        .list_pools()?;
    pools
        .into_iter()
        .find(|pool| pool.engine == ENGINE_CODEX && pool.provider == PROVIDER_OPENAI)
        .map(|pool| pool.pool_id)
        .ok_or_else(|| AccountCliError::new(3, "codex/openai pool is not configured"))
}

fn open_reader_if_present() -> Result<Option<ReaderStore>, AccountCliError> {
    let path = AppContext::default().state_path;
    if !path.exists() {
        return Ok(None);
    }
    ReaderStore::open(path)
        .map(Some)
        .map_err(AccountCliError::from)
}

fn canonical_workspace(workspace: Option<PathBuf>) -> Result<String, AccountCliError> {
    let path =
        workspace.unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let canonical = path
        .canonicalize()
        .map_err(|_| AccountCliError::new(2, "workspace path does not exist"))?;
    Ok(canonical.to_string_lossy().into_owned())
}

fn engine_root(context: &AppContext) -> PathBuf {
    context
        .state_path
        .parent()
        .unwrap_or(Path::new("."))
        .join("engines")
        .join(ENGINE_CODEX)
}

fn ensure_private_directory(path: &Path) -> Result<(), AccountCliError> {
    std::fs::create_dir_all(path)
        .map_err(|_| AccountCliError::new(3, "could not create the codex engine directory"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
            .map_err(|_| AccountCliError::new(3, "could not protect the codex engine directory"))?;
    }
    Ok(())
}

struct EnrollmentLock {
    _file: File,
}

impl EnrollmentLock {
    fn acquire(engine_root: &Path) -> Result<Self, AccountCliError> {
        Ok(Self {
            _file: acquire_lock_file(
                engine_root,
                "enrollment.lock",
                "another account login is in progress",
            )?,
        })
    }
}

struct CoordinatorLock {
    _file: File,
}

impl CoordinatorLock {
    fn acquire(engine_root: &Path) -> Result<Self, AccountCliError> {
        Ok(Self {
            _file: acquire_lock_file(
                engine_root,
                "coordinator.lock",
                "another account coordinator is already running",
            )?,
        })
    }
}

fn acquire_lock_file(
    engine_root: &Path,
    name: &str,
    busy_message: &'static str,
) -> Result<File, AccountCliError> {
    ensure_private_directory(engine_root)?;
    let path = engine_root.join(name);
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(|_| AccountCliError::new(3, "could not open the account runtime lock"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .map_err(|_| AccountCliError::new(3, "could not protect the account runtime lock"))?;
    }
    file.try_lock_exclusive()
        .map_err(|_| AccountCliError::new(6, busy_message))?;
    Ok(file)
}

fn render_login_prompt(prompt: &codex::LoginPrompt) {
    if let Some(url) = &prompt.auth_url {
        eprintln!(
            "open this url to finish codex login: {}",
            crate::sanitize::text(url)
        );
    }
    if let Some(url) = &prompt.verification_url {
        eprintln!("verification url: {}", crate::sanitize::text(url));
    }
    if let Some(code) = &prompt.user_code {
        eprintln!("device code: {}", crate::sanitize::text(code));
    }
}

fn emit(
    json_output: bool,
    json_render: impl FnOnce() -> Value,
    human_render: impl FnOnce(),
) -> Result<(), AccountCliError> {
    if json_output {
        let value = json_render();
        let text = serde_json::to_string(&value)
            .map_err(|_| AccountCliError::new(3, "could not render json output"))?;
        println!("{text}");
    } else {
        human_render();
    }
    Ok(())
}

fn render_account_list(accounts: &[AccountRecord]) {
    if accounts.is_empty() {
        println!("no accounts enrolled");
        return;
    }
    for account in accounts {
        println!(
            "{} · {} · {} · {} · {}/{} active",
            crate::sanitize::text(&account.account_id),
            crate::sanitize::text(&account.label),
            account.state.as_str(),
            account.distinct_subject_status.as_str(),
            account.active_leases,
            account.max_concurrency
        );
    }
}

fn render_account(account: &AccountRecord) {
    render_account_list(std::slice::from_ref(account));
    println!("  pool: {}", crate::sanitize::text(&account.pool_id));
    println!("  provider: {}/{}", account.engine, account.provider);
    println!("  generation: {}", account.generation);
    if let Some(binding) = &account.binding {
        println!(
            "  codex version: {}",
            crate::sanitize::text(&binding.cli_version)
        );
        println!(
            "  credential reference: {}",
            crate::sanitize::text(&binding.credential_ref)
        );
        println!("  credential storage: codex-managed private file");
        println!("  continuity: {}", binding.continuity_mode.as_str());
        println!("  models: {}", binding.models.join(", "));
    }
    for window in &account.quota_windows {
        println!(
            "  quota {} {} · {} · reset {}",
            crate::sanitize::text(&window.limit_id),
            crate::sanitize::text(&window.dimension),
            if window.blocking {
                "blocking"
            } else {
                "available"
            },
            window
                .reset_at_ms
                .map(|value| value.to_string())
                .unwrap_or_else(|| "unknown".to_owned())
        );
    }
}

fn render_admission(outcome: &AdmitOutcome) {
    match outcome {
        AdmitOutcome::Selected {
            route_id,
            account_id,
            lease_id,
            fencing_token,
            ..
        } => println!(
            "selected {} · route {} · lease {} · fencing {}",
            crate::sanitize::text(account_id),
            crate::sanitize::text(route_id),
            crate::sanitize::text(lease_id),
            fencing_token
        ),
        AdmitOutcome::Waiting {
            ticket_id,
            reason,
            wake_at_ms,
            ticket_state,
            ..
        } => println!(
            "{} {} · ticket {} · {}",
            ticket_state,
            reason.as_str(),
            crate::sanitize::text(ticket_id),
            wake_at_ms
                .map(|value| format!("next check {value}"))
                .unwrap_or_else(|| "no timed reset".to_owned())
        ),
        AdmitOutcome::Blocked { reason } => {
            println!("blocked · {}", reason.as_str())
        }
    }
}

fn render_ticket(ticket: &WaitTicketRecord) {
    println!(
        "{} · {} · {} · generation {}",
        crate::sanitize::text(&ticket.ticket_id),
        ticket.state,
        ticket.reason.as_str(),
        ticket.generation
    );
    println!("  run: {}", crate::sanitize::text(&ticket.run_id));
    if let Some(wake_at_ms) = ticket.wake_at_ms {
        println!("  next check: {wake_at_ms}");
    } else {
        println!("  next check: none");
    }
}

fn render_pool(inspection: &sheeps_store::PoolInspection) {
    println!(
        "{} · {}/{} · generation {} · cycle {}",
        crate::sanitize::text(&inspection.pool.pool_id),
        inspection.pool.engine,
        inspection.pool.provider,
        inspection.pool.generation,
        inspection.pool.selection_cycle
    );
    render_account_list(&inspection.accounts);
    if let Some(wait_state) = &inspection.wait_state {
        println!(
            "  pool next check: {}",
            wait_state
                .next_check_at_ms
                .map(|value| value.to_string())
                .unwrap_or_else(|| "none".to_owned())
        );
    }
    for ticket in &inspection.waiting_tickets {
        render_ticket(ticket);
    }
}

fn actor() -> String {
    if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
        if let Some(line) = status.lines().find(|line| line.starts_with("Uid:")) {
            if let Some(uid) = line.split_whitespace().nth(1) {
                return format!("uid:{uid}");
            }
        }
    }
    "uid:unavailable".to_owned()
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or_default()
        .min(i64::MAX as u128) as i64
}
