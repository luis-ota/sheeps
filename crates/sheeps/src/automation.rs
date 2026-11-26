//! Composition root of the automation edge.
//!
//! One canonical [`sheeps_store::Store`] is opened here and lent to
//! `sheeps-server` through `EdgeBackend`. `CanonicalCoordinator` implements the
//! server's `CoordinatorApi` by running `sheeps_core::DomainService` over
//! `sheeps_store::DomainStore` (a `StorePort`) on that same connection. Bots,
//! runs, attempts, approvals, outbox and audit therefore live in the canonical
//! store; the edge never opens `automation.sqlite3` and never becomes a second
//! writer.
//!
//! The listener is disabled by default. It is configured by an explicit TOML
//! file (`--config`) and flags; secrets are referenced by environment variable
//! name and never written in the file. Action mediation, allowlists, Browser
//! and WebTools are deliberately not wired here.

use std::collections::BTreeSet;
use std::future::Future;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension};
use serde::Deserialize;
use sheeps_core::error::{DomainError, DomainResult};
use sheeps_core::ids::{AttemptId, BotId, RunId};
use sheeps_core::model::run::FailureKind;
use sheeps_core::model::schedule::RunTrigger;
use sheeps_core::model::{
    Bot, IdempotencyKey, NewRun, ProviderConfig, ReasonCode, RunLimits, RunState,
};
use sheeps_core::policy::{Fence as CoreFence, PolicySnapshot, PolicyVersion};
use sheeps_core::ports::store::StorePort;
use sheeps_core::ports::{
    Clock, RuntimeObservation, RuntimePort, SpawnRequest, TerminalRef, UlidIdGenerator,
};
use sheeps_core::secret::SecretValue;
use sheeps_core::service::DomainService;
use sheeps_core::time::Timestamp;
use sheeps_server::auth::{ApiToken, Scope, TokenRegistry};
use sheeps_server::automation::{AutomationConfig, AutomationRegistry};
use sheeps_server::hooks::{HookConfig, HookRegistry};
use sheeps_server::runtime::{
    CoordinatorApi, Fence, InvocationReceipt, InvocationRequest, PersistedRun, RuntimePortInvoker,
    SheepInvoker, SheepSpec,
};
use sheeps_server::server::{ListenerPolicy, ServerConfig, ServerState, serve};
use sheeps_server::{EdgeBackend, ServerError, ServerResult, ServerStore};
use sheeps_store::{DomainStore, Store};

/// Whether a herdr runtime adapter is wired into this composition root. It is
/// not yet: while `false`, the worker claims no work and no run, attempt or
/// approval is created for it.
const RUNTIME_ADAPTER_WIRED: bool = false;

/// Configuration of the embedded automation listener.
#[derive(Debug, Clone)]
pub struct AutomationServerConfig {
    /// Off by default: nothing listens until this is enabled explicitly.
    pub enabled: bool,
    /// Bind address of the HTTP listener.
    pub bind: SocketAddr,
    /// Operator bearer token for remote management routes.
    pub operator_token: Option<SecretValue>,
    /// Scoped token for read-only API routes.
    pub api_token: Option<SecretValue>,
    /// Workspace the API token is bound to.
    pub api_workspace: Option<String>,
    /// Autonomy tick interval in milliseconds.
    pub tick_ms: u64,
    /// Enables the loopback human decision route.
    pub allow_local_approvals: bool,
    /// Signed webhook sources.
    pub hooks: Vec<HookConfig>,
    /// Durable automations.
    pub automations: Vec<AutomationConfig>,
    /// Registered sheep (typed argv, no shell).
    pub sheep: Vec<SheepSpec>,
}

impl Default for AutomationServerConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            bind: "127.0.0.1:8787".parse().expect("valid loopback address"),
            operator_token: None,
            api_token: None,
            api_workspace: None,
            tick_ms: 1_000,
            allow_local_approvals: false,
            hooks: Vec::new(),
            automations: Vec::new(),
            sheep: Vec::new(),
        }
    }
}

/// Flags of `sheeps server`. Flags take precedence over the file.
#[derive(Debug, Clone, Default)]
pub struct ServerArgs {
    /// Explicitly enables the listener.
    pub enable: bool,
    /// Bind address override.
    pub bind: Option<String>,
    /// Tick interval override, in milliseconds.
    pub tick_ms: Option<u64>,
    /// Operator TOML file with `[server]`, `[[hooks]]`, `[[sheep]]` and
    /// `[[automations]]`.
    pub config: Option<PathBuf>,
}

/// On-disk shape of the operator file. Unknown keys are errors, so a typo
/// never silently disables a hook.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct FileConfig {
    server: ServerSection,
    hooks: Vec<HookSection>,
    sheep: Vec<SheepSection>,
    automations: Vec<AutomationSection>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct ServerSection {
    enabled: bool,
    bind: Option<String>,
    tick_ms: Option<u64>,
    allow_local_approvals: bool,
    operator_token_env: Option<String>,
    api_token_env: Option<String>,
    api_workspace: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct HookSection {
    id: String,
    workspace: String,
    source: String,
    key_id: String,
    secret_env: String,
    #[serde(default)]
    allowed_events: Vec<String>,
    #[serde(default)]
    disabled: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SheepSection {
    name: String,
    workspace: String,
    argv: Vec<String>,
    cwd: PathBuf,
    fence: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AutomationSection {
    id: String,
    workspace: String,
    sheep: String,
    prompt: String,
    hook: Option<String>,
    event: Option<String>,
    #[serde(default)]
    requires_approval: bool,
    priority: Option<u8>,
    max_attempts: Option<u32>,
}

/// Resolves a secret by environment variable name. The error names the
/// variable, never its value.
fn secret_from(env: &dyn Fn(&str) -> Option<String>, name: &str) -> Result<String, String> {
    env(name).ok_or_else(|| format!("environment variable {name} is not set"))
}

fn parse_fence(raw: &str) -> Result<Fence, String> {
    match raw {
        "read" => Ok(Fence::Read),
        "write" => Ok(Fence::Write),
        "act" => Ok(Fence::Act),
        _ => Err(format!(
            "invalid sheep fence {raw:?}; use read, write or act"
        )),
    }
}

/// Builds the listener configuration from the optional file, the flags and
/// the environment. The listener stays disabled unless the file enables it or
/// `--enable` is passed.
pub fn load_config(
    args: &ServerArgs,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<AutomationServerConfig, String> {
    let file = match &args.config {
        Some(path) => {
            let raw = std::fs::read_to_string(path)
                .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
            toml::from_str::<FileConfig>(&raw)
                .map_err(|error| format!("invalid server config: {error}"))?
        }
        None => FileConfig::default(),
    };
    let bind_raw = args
        .bind
        .clone()
        .or(file.server.bind.clone())
        .unwrap_or_else(|| "127.0.0.1:8787".to_owned());
    let bind: SocketAddr = bind_raw
        .parse()
        .map_err(|_| "invalid bind address".to_owned())?;
    let tick_ms = args.tick_ms.or(file.server.tick_ms).unwrap_or(1_000);
    if tick_ms == 0 {
        return Err("tick interval must be positive".to_owned());
    }
    let operator_token = file
        .server
        .operator_token_env
        .as_deref()
        .map(|name| secret_from(env, name).map(SecretValue::new))
        .transpose()?;
    let api_token = file
        .server
        .api_token_env
        .as_deref()
        .map(|name| secret_from(env, name).map(SecretValue::new))
        .transpose()?;
    let mut hooks = Vec::new();
    for section in file.hooks {
        let secret = secret_from(env, &section.secret_env)?;
        let mut hook = HookConfig::new(
            section.id,
            section.workspace,
            section.source,
            section.key_id,
            &secret,
        );
        hook.allowed_events = section.allowed_events;
        hook.disabled = section.disabled;
        hooks.push(hook);
    }
    let mut sheep = Vec::new();
    for section in file.sheep {
        sheep.push(
            SheepSpec::new(
                section.name,
                section.workspace,
                section.argv,
                section.cwd,
                parse_fence(&section.fence)?,
            )
            .map_err(|error| format!("invalid sheep: {}", error.code()))?,
        );
    }
    let mut automations = Vec::new();
    for section in file.automations {
        let mut automation =
            AutomationConfig::new(section.id, section.workspace, section.sheep, section.prompt);
        automation.hook_id = section.hook;
        automation.event = section.event;
        automation.requires_approval = section.requires_approval;
        if let Some(priority) = section.priority {
            automation.priority = priority;
        }
        if let Some(max_attempts) = section.max_attempts {
            automation.max_attempts = max_attempts;
        }
        automations.push(automation);
    }
    Ok(AutomationServerConfig {
        enabled: args.enable || file.server.enabled,
        bind,
        operator_token,
        api_token,
        api_workspace: file.server.api_workspace,
        tick_ms,
        allow_local_approvals: file.server.allow_local_approvals,
        hooks,
        automations,
        sheep,
    })
}

impl AutomationServerConfig {
    /// Exposure policy for the configured listener.
    pub fn listener_policy(&self) -> ServerResult<ListenerPolicy> {
        match &self.operator_token {
            Some(token) => Ok(ListenerPolicy::OperatorToken(token.clone())),
            None if self.bind.ip().is_loopback() => Ok(ListenerPolicy::LoopbackOnly),
            None => Err(ServerError::BadRequest(
                "non-loopback listener requires an operator token",
            )),
        }
    }

    /// Builds the edge over the canonical store.
    pub fn build_state(&self, store: Store) -> ServerResult<ServerState> {
        let mut hooks = HookRegistry::new();
        for hook in &self.hooks {
            hooks.add(hook.clone())?;
        }
        let mut automations = AutomationRegistry::new();
        for automation in &self.automations {
            automations.add(automation.clone())?;
        }
        let mut sheep = sheeps_server::SheepRegistry::new();
        for spec in &self.sheep {
            sheep.add(spec.clone())?;
        }
        let mut tokens = TokenRegistry::new();
        if let (Some(token), Some(workspace)) = (&self.api_token, &self.api_workspace) {
            tokens.add(ApiToken::new(
                "api",
                token.expose(),
                workspace.clone(),
                vec![Scope::Read],
            ));
        }
        let edge = ServerStore::from_backend(Box::new(CanonicalEdgeBackend { store }));
        Ok(ServerState::new(
            edge,
            hooks,
            tokens,
            automations,
            sheep,
            ServerConfig {
                allow_local_approvals: self.allow_local_approvals,
                ..ServerConfig::default()
            },
        ))
    }
}

/// Backend that lends the canonical writer connection to the edge.
pub struct CanonicalEdgeBackend {
    store: Store,
}

impl EdgeBackend for CanonicalEdgeBackend {
    fn connection(&self) -> &Connection {
        self.store.connection()
    }

    fn connection_mut(&mut self) -> &mut Connection {
        self.store.connection_mut()
    }
}

struct WallClock;

impl Clock for WallClock {
    fn now(&self) -> Timestamp {
        Timestamp::from_millis(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_millis() as u64)
                .unwrap_or_default(),
        )
    }
}

/// Runtime port used until a real herdr adapter is wired: every spawn fails
/// closed instead of executing an unverified command.
#[derive(Debug, Clone, Copy)]
struct DisabledRuntime;

fn runtime_failure(operation: &'static str) -> DomainError {
    DomainError::RuntimeFailure {
        operation,
        retryable: false,
    }
}

impl RuntimePort for DisabledRuntime {
    fn spawn(&self, _request: SpawnRequest) -> DomainResult<TerminalRef> {
        Err(runtime_failure("spawn"))
    }

    fn send(&self, _terminal: &TerminalRef, _input: &str) -> DomainResult<()> {
        Err(runtime_failure("send"))
    }

    fn observe(&self, _terminal: &TerminalRef) -> DomainResult<RuntimeObservation> {
        Err(runtime_failure("observe"))
    }

    fn stop(&self, _terminal: &TerminalRef) -> DomainResult<()> {
        Err(runtime_failure("stop"))
    }
}

/// Refuses to start sheeps while the runtime adapter is not wired. The worker
/// also checks `ready` before claiming, so a refused tick creates no state.
struct GatedInvoker<I> {
    inner: I,
    runtime_enabled: bool,
}

impl<I: SheepInvoker> SheepInvoker for GatedInvoker<I> {
    fn ready(&self) -> ServerResult<()> {
        if self.runtime_enabled {
            self.inner.ready()
        } else {
            Err(ServerError::Runtime("runtime adapter is not wired"))
        }
    }

    fn invoke(&self, request: &InvocationRequest) -> ServerResult<InvocationReceipt> {
        self.ready()?;
        self.inner.invoke(request)
    }
}

fn map_domain(error: DomainError) -> ServerError {
    match error {
        DomainError::InvalidValue { .. } => ServerError::BadRequest("domain_invalid_value"),
        DomainError::InvalidTransition { .. } => ServerError::Conflict("domain_invalid_transition"),
        DomainError::Conflict(_) => ServerError::Conflict("domain_conflict"),
        DomainError::NotFound { .. } => ServerError::NotFound("domain"),
        DomainError::PolicyDenied { .. } => ServerError::PolicyDenied,
        DomainError::ApprovalRequired { .. } => ServerError::ApprovalRequired,
        DomainError::ApprovalExpired { .. } => ServerError::ApprovalExpired,
        DomainError::ApprovalPayloadMismatch { .. } => {
            ServerError::Conflict("domain_payload_mismatch")
        }
        DomainError::NotHumanApprover => ServerError::ApprovalHumanOnly,
        DomainError::IdGenerationFailed => ServerError::Internal,
        DomainError::InvariantViolated(_) => ServerError::Conflict("domain_invariant"),
        DomainError::StoreFailure { .. } => ServerError::Unavailable,
        DomainError::RuntimeFailure { .. } => ServerError::Runtime("runtime unavailable"),
    }
}

fn core_fence(fence: Fence) -> CoreFence {
    match fence {
        Fence::Read => CoreFence::Read,
        Fence::Write => CoreFence::Write,
        Fence::Act => CoreFence::Act,
    }
}

fn stable_bot_id(workspace: &str, name: &str) -> BotId {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(format!("automation:{workspace}:{name}").as_bytes());
    let mut bytes = [0_u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    let timestamp = u64::from_be_bytes(bytes[..8].try_into().expect("eight bytes"));
    let random = u128::from_be_bytes(bytes);
    BotId::from_ulid(ulid::Ulid::from_parts(timestamp, random))
}

/// Ensures the sheep's bot matches its configuration, through the canonical
/// `StorePort`. `save_bot` compares the content hash: a new immutable version
/// is written only when the sheep's configuration (argv, cwd, fence, name or
/// workspace) changes; an unchanged configuration writes nothing.
fn ensure_bot(store: &mut ServerStore, spec: &SheepSpec) -> ServerResult<Bot> {
    let id = stable_bot_id(&spec.workspace_id, &spec.name);
    let now = Timestamp::from_millis(sheeps_server::store::now_ms() as u64);
    let policy = PolicySnapshot::new(
        PolicyVersion::new(1),
        core_fence(spec.fence),
        BTreeSet::new(),
    );
    let mut port = DomainStore::new(store.connection_mut());
    let mut tx = port.transaction().map_err(map_domain)?;
    // A changed configuration keeps the bot's identity and creation instant,
    // so only the content hash differs between versions.
    let created_at = match tx.load_bot(id).map_err(map_domain)? {
        Some(existing) => existing.created_at,
        None => now,
    };
    let bot = Bot::new(
        id,
        spec.name.clone(),
        sheeps_core::model::HumanId::new("local-operator").map_err(|_| ServerError::Internal)?,
        "automation sheep".to_owned(),
        ProviderConfig::new(
            "automation".to_owned(),
            spec.argv.clone(),
            spec.name.clone(),
        )
        .map_err(|_| ServerError::Internal)?,
        spec.cwd.clone(),
        policy,
        RunLimits::default(),
        created_at,
    )
    .map_err(|_| ServerError::Internal)?;
    tx.save_bot(&bot).map_err(map_domain)?;
    tx.commit().map_err(map_domain)?;
    Ok(bot)
}

/// Returns the attempt already persisted for a run, if any. Reads the canonical
/// `run_attempts` projection written in the same transaction as the attempt.
fn existing_attempt_id(connection: &Connection, run_id: RunId) -> ServerResult<Option<AttemptId>> {
    let raw: Option<String> = connection
        .query_row(
            "SELECT attempt_id FROM run_attempts WHERE run_id = ?1
             ORDER BY attempt_no ASC LIMIT 1",
            [run_id.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    raw.map(|raw| AttemptId::parse(&raw).map_err(|_| ServerError::Internal))
        .transpose()
}

/// `CoordinatorApi` implementation used by the edge's invoker.
pub struct CanonicalCoordinator {
    state: Arc<ServerState>,
}

impl CanonicalCoordinator {
    /// Wraps the shared edge state; all writes go through its single writer.
    pub const fn new(state: Arc<ServerState>) -> Self {
        Self { state }
    }
}

impl CoordinatorApi for CanonicalCoordinator {
    fn create_automation_run(&self, request: &InvocationRequest) -> ServerResult<PersistedRun> {
        self.state.with_store(|store| {
            let bot = ensure_bot(store, &request.sheep)?;
            let key = IdempotencyKey::new(format!(
                "automation:{automation}:{work}",
                automation = request.automation_id,
                work = request.work_item_id,
            ))
            .map_err(|_| ServerError::BadRequest("invalid idempotency key"))?;
            let creation = NewRun {
                idempotency_key: key.clone(),
                trigger: RunTrigger::Manual,
                task: request.task.clone(),
                acceptance_criteria: vec!["automation delivery completed".to_owned()],
            };
            let clock = WallClock;
            let mut ids = UlidIdGenerator;
            let mut service = DomainService::new(&clock, &mut ids);
            let creation = {
                let mut port = DomainStore::new(store.connection_mut());
                service
                    .create_run(&mut port, bot.id, creation)
                    .map_err(map_domain)?
            };
            let run = creation.into_run();
            // `create_attempt` does not link the run, so an idempotent replay
            // reuses the attempt from the canonical projection. A new attempt
            // is prepared only for a run that has none yet.
            let attempt_id = match existing_attempt_id(store.connection(), run.id)? {
                Some(id) => id,
                None => {
                    let mut port = DomainStore::new(store.connection_mut());
                    if matches!(run.state, RunState::Queued | RunState::Provisioning) {
                        service.prepare_run(&mut port, run.id).map_err(map_domain)?;
                    }
                    service
                        .create_attempt(&mut port, run.id)
                        .map_err(map_domain)?
                        .id
                }
            };
            Ok(PersistedRun {
                run_id: run.id,
                attempt_id,
                bot_id: bot.id,
                idempotency_key: key,
            })
        })
    }

    fn fail_run(&self, run_id: RunId, reason: &'static str) -> ServerResult<()> {
        self.state.with_store(|store| {
            let clock = WallClock;
            let mut ids = UlidIdGenerator;
            let mut service = DomainService::new(&clock, &mut ids);
            let reason = ReasonCode::new(reason.to_ascii_lowercase())
                .or_else(|_| ReasonCode::new("runtime_failed"))
                .map_err(map_domain)?;
            let mut port = DomainStore::new(store.connection_mut());
            service
                .fail_run(&mut port, run_id, FailureKind::Infrastructure, reason)
                .map_err(map_domain)
        })
    }
}

/// Builds the shutdown-aware tick loop. Each tick runs on the single writer;
/// the loop ends as soon as the stop signal is sent.
async fn tick_loop(
    state: Arc<ServerState>,
    interval: Duration,
    mut stop: tokio::sync::watch::Receiver<bool>,
) {
    loop {
        tokio::select! {
            () = tokio::time::sleep(interval) => {}
            _ = stop.changed() => break,
        }
        let invoker = GatedInvoker {
            inner: RuntimePortInvoker::new(
                DisabledRuntime,
                CanonicalCoordinator::new(Arc::clone(&state)),
            ),
            runtime_enabled: RUNTIME_ADAPTER_WIRED,
        };
        let now = sheeps_server::store::now_ms();
        if let Err(error) = state.tick(&invoker, now) {
            tracing::warn!(code = error.code(), "automation tick failed");
        }
    }
}

/// Runs the listener and the autonomy loop until `shutdown` resolves.
///
/// Shutdown order: the listener stops accepting, the stop signal ends the
/// tick loop after its current tick, and the canonical WAL is checkpointed on
/// the single writer. The function returns once all three are done. A bind or
/// accept error ends the run the same way.
pub async fn run<S>(config: AutomationServerConfig, store: Store, shutdown: S) -> ServerResult<()>
where
    S: Future<Output = ()>,
{
    if !config.enabled {
        tracing::info!("automation server disabled by default");
        return Ok(());
    }
    let policy = config.listener_policy()?;
    let state = Arc::new(config.build_state(store)?);
    let listener = tokio::net::TcpListener::bind(config.bind).await?;
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    let ticks = tick_loop(
        Arc::clone(&state),
        Duration::from_millis(config.tick_ms),
        stop_rx,
    );
    let serving = async {
        let outcome = tokio::select! {
            result = serve(Arc::clone(&state), listener, policy) => result,
            () = shutdown => Ok(()),
        };
        let _ = stop_tx.send(true);
        outcome
    };
    let (outcome, ()) = tokio::join!(serving, ticks);
    if let Err(error) = state.with_store(|store| store.checkpoint()) {
        tracing::warn!(code = error.code(), "checkpoint on shutdown failed");
    }
    outcome
}

/// CLI entry point. Without an enabled listener nothing is bound, persisted or
/// opened. `env` and `open_store` are injected so the same path serves the
/// binary (process environment, the coordinator store) and tests.
pub async fn run_cli_with<S>(
    args: ServerArgs,
    env: &dyn Fn(&str) -> Option<String>,
    open_store: impl FnOnce() -> Result<Store, String>,
    shutdown: S,
) -> Result<(), String>
where
    S: Future<Output = ()>,
{
    let config = load_config(&args, env)?;
    if !config.enabled {
        println!("automation server is disabled; enable it in the config or pass --enable");
        return Ok(());
    }
    let store = open_store()?;
    run(config, store, shutdown)
        .await
        .map_err(|error| error.to_string())
}

/// CLI entry point used by `sheeps server`: process environment, the
/// coordinator store, and Ctrl-C as the shutdown signal.
pub async fn run_cli(args: ServerArgs) -> Result<(), String> {
    run_cli_with(
        args,
        &|name: &str| std::env::var(name).ok(),
        || {
            crate::service::AppContext::default()
                .open_store()
                .map_err(|error| error.to_string())
        },
        async {
            let _ = tokio::signal::ctrl_c().await;
        },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    use sheeps_server::crypto::sign;
    use sheeps_server::http::Headers;
    use sheeps_server::server::WebhookReceipt;

    const OPERATOR_FILE: &str = r#"
[server]
enabled = false
tick_ms = 10

[[hooks]]
id = "hk_github"
workspace = "ws"
source = "github"
key_id = "key_github"
secret_env = "SHEEPS_TEST_HOOK_SECRET"
allowed_events = ["github.push"]

[[sheep]]
name = "reviewer"
workspace = "ws"
argv = ["provider", "--model", "small"]
cwd = "/srv/pasture"
fence = "read"

[[automations]]
id = "auto_review"
workspace = "ws"
sheep = "reviewer"
prompt = "review the push"
hook = "hk_github"
event = "github.push"
"#;

    const HOOK_SECRET: &str = "hook-secret";

    fn hook_env(name: &str) -> Option<String> {
        (name == "SHEEPS_TEST_HOOK_SECRET").then(|| HOOK_SECRET.to_owned())
    }

    fn write_operator_file(directory: &Path, contents: &str) -> PathBuf {
        let path = directory.join("sheeps.toml");
        std::fs::write(&path, contents).unwrap();
        path
    }

    fn file_args(path: PathBuf) -> ServerArgs {
        ServerArgs {
            config: Some(path),
            ..ServerArgs::default()
        }
    }

    fn canonical_store(directory: &Path) -> Store {
        Store::open(directory.join("state.sqlite3")).unwrap()
    }

    fn count(state: &ServerState, sql: &str) -> i64 {
        state.with_store(|store| {
            store
                .connection()
                .query_row(sql, [], |row| row.get::<_, i64>(0))
                .unwrap()
        })
    }

    fn sheep() -> SheepSpec {
        SheepSpec::new(
            "reviewer",
            "ws",
            vec![
                "provider".to_owned(),
                "--model".to_owned(),
                "small".to_owned(),
            ],
            PathBuf::from("/pasture"),
            Fence::Read,
        )
        .unwrap()
    }

    fn invocation(work_item_id: &str) -> InvocationRequest {
        InvocationRequest {
            workspace_id: "ws".into(),
            automation_id: "auto".into(),
            work_item_id: work_item_id.into(),
            sheep: sheep(),
            task: "review the push".into(),
        }
    }

    fn signed_push_headers(timestamp: i64, body: &[u8]) -> Headers {
        let signature = sign(
            HOOK_SECRET.as_bytes(),
            timestamp,
            "github.push",
            "idem_1",
            body,
        )
        .unwrap();
        let mut headers = Headers::new();
        headers.insert("content-type", "application/json");
        headers.insert("sheeps-key-id", "key_github");
        headers.insert("sheeps-timestamp", &timestamp.to_string());
        headers.insert("sheeps-signature", &format!("t={timestamp},v2={signature}"));
        headers.insert("sheeps-event", "github.push");
        headers.insert("idempotency-key", "idem_1");
        headers
    }

    fn block_on<F: Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(future)
    }

    #[test]
    fn defaults_are_off_and_loopback_only() {
        let config = AutomationServerConfig::default();
        assert!(!config.enabled);
        assert!(config.bind.ip().is_loopback());
        assert!(config.operator_token.is_none());
        assert!(config.api_token.is_none());
        assert!(!config.allow_local_approvals);
        assert!(matches!(
            config.listener_policy().unwrap(),
            ListenerPolicy::LoopbackOnly
        ));
    }

    #[test]
    fn remote_bind_requires_an_operator_token() {
        let config = AutomationServerConfig {
            bind: "0.0.0.0:8787".parse().unwrap(),
            ..AutomationServerConfig::default()
        };
        assert!(config.listener_policy().is_err());
        let authenticated = AutomationServerConfig {
            operator_token: Some(SecretValue::new("operator-secret")),
            ..config
        };
        assert!(matches!(
            authenticated.listener_policy().unwrap(),
            ListenerPolicy::OperatorToken(_)
        ));
    }

    /// The operator file is the only source of hooks, automations and sheep
    /// through the CLI path; the listener stays off without `enabled` or
    /// `--enable`, and nothing is opened.
    #[test]
    fn operator_file_configures_the_edge_and_the_listener_is_off_by_default() {
        let directory = tempfile::tempdir().unwrap();
        let path = write_operator_file(directory.path(), OPERATOR_FILE);
        let config = load_config(&file_args(path.clone()), &hook_env).unwrap();
        assert!(!config.enabled, "listener must be off by default");
        assert_eq!(config.hooks.len(), 1);
        assert_eq!(config.automations.len(), 1);
        assert_eq!(config.sheep.len(), 1);

        // Same CLI path as `sheeps server --config`: disabled means that the
        // store is never opened (the closure would panic).
        block_on(run_cli_with(
            file_args(path),
            &hook_env,
            || panic!("a disabled listener must not open the store"),
            std::future::ready(()),
        ))
        .unwrap();
    }

    /// A signed delivery is accepted by the edge built from the operator file,
    /// and the configuration writes no aggregate to `settings`.
    #[test]
    fn configured_hook_accepts_signed_deliveries_from_the_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = write_operator_file(directory.path(), OPERATOR_FILE);
        let config = load_config(&file_args(path), &hook_env).unwrap();
        let state = Arc::new(
            config
                .build_state(canonical_store(directory.path()))
                .unwrap(),
        );
        let body = br#"{"ref":"refs/heads/main"}"#;
        let now = sheeps_server::store::now_ms();
        let receipt: WebhookReceipt = state
            .accept_webhook(
                "hk_github",
                &signed_push_headers(now / 1000, body),
                body,
                now,
            )
            .expect("signed delivery");
        assert_eq!(receipt.status, "accepted");
        assert_eq!(
            count(
                &state,
                "SELECT COUNT(*) FROM settings WHERE key LIKE 'automation.domain.%'"
            ),
            0
        );
        assert!(!directory.path().join("automation.sqlite3").exists());
    }

    #[test]
    fn missing_secret_is_refused_by_variable_name_only() {
        let directory = tempfile::tempdir().unwrap();
        let path = write_operator_file(directory.path(), OPERATOR_FILE);
        let error = load_config(&file_args(path), &|_: &str| None).unwrap_err();
        assert!(error.contains("SHEEPS_TEST_HOOK_SECRET"));
        assert!(!error.contains(HOOK_SECRET));
    }

    #[test]
    fn unknown_keys_in_the_operator_file_are_errors() {
        let directory = tempfile::tempdir().unwrap();
        let path = write_operator_file(directory.path(), "[server]\nenabeld = true\n");
        assert!(load_config(&file_args(path), &hook_env).is_err());
    }

    /// Lifecycle through the CLI path: the enabled listener binds an ephemeral
    /// port, and `run_cli_with` returns once the shutdown signal resolves.
    #[test]
    fn enabled_listener_returns_when_shutdown_is_signalled() {
        let directory = tempfile::tempdir().unwrap();
        let path = write_operator_file(directory.path(), OPERATOR_FILE);
        let args = ServerArgs {
            enable: true,
            bind: Some("127.0.0.1:0".to_owned()),
            tick_ms: Some(5),
            config: Some(path),
        };
        let store_directory = directory.path().to_path_buf();
        let outcome = block_on(async {
            tokio::time::timeout(
                Duration::from_secs(10),
                run_cli_with(
                    args,
                    &hook_env,
                    || Ok(canonical_store(&store_directory)),
                    async {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    },
                ),
            )
            .await
        });
        outcome
            .expect("the server returns after shutdown")
            .expect("clean shutdown");
    }

    #[test]
    fn coordinator_reuses_the_canonical_store_without_a_second_file() {
        let directory = tempfile::tempdir().unwrap();
        let config = AutomationServerConfig::default();
        let state = Arc::new(
            config
                .build_state(canonical_store(directory.path()))
                .unwrap(),
        );
        let coordinator = CanonicalCoordinator::new(Arc::clone(&state));
        let first = coordinator
            .create_automation_run(&invocation("work_1"))
            .expect("canonical run");
        let second = coordinator
            .create_automation_run(&invocation("work_1"))
            .expect("idempotent run");
        assert_eq!(first.run_id, second.run_id);
        assert_eq!(first.attempt_id, second.attempt_id);

        assert_eq!(count(&state, "SELECT COUNT(*) FROM runs"), 1);
        assert_eq!(count(&state, "SELECT COUNT(*) FROM run_attempts"), 1);
        assert!(count(&state, "SELECT COUNT(*) FROM outbox") > 0);
        assert!(count(&state, "SELECT COUNT(*) FROM audit_events") > 0);
        assert_eq!(
            count(
                &state,
                "SELECT COUNT(*) FROM settings WHERE key LIKE 'automation.domain.%'"
            ),
            0,
            "aggregates live in canonical rows, not in settings"
        );
        assert!(!directory.path().join("automation.sqlite3").exists());
    }

    /// The bot is versioned by configuration hash: an unchanged sheep writes
    /// nothing, a changed fence writes exactly one new immutable version.
    #[test]
    fn bot_version_changes_only_with_the_configuration_hash() {
        let directory = tempfile::tempdir().unwrap();
        let state = Arc::new(
            AutomationServerConfig::default()
                .build_state(canonical_store(directory.path()))
                .unwrap(),
        );
        let versions = "SELECT COUNT(*) FROM bot_versions";
        state
            .with_store(|store| ensure_bot(store, &sheep()))
            .unwrap();
        assert_eq!(count(&state, versions), 1);
        state
            .with_store(|store| ensure_bot(store, &sheep()))
            .unwrap();
        assert_eq!(
            count(&state, versions),
            1,
            "same configuration, same version"
        );

        let writer = SheepSpec::new(
            "reviewer",
            "ws",
            vec![
                "provider".to_owned(),
                "--model".to_owned(),
                "small".to_owned(),
            ],
            PathBuf::from("/pasture"),
            Fence::Write,
        )
        .unwrap();
        state
            .with_store(|store| ensure_bot(store, &writer))
            .unwrap();
        assert_eq!(count(&state, versions), 2, "changed fence, new version");
        assert_eq!(count(&state, "SELECT COUNT(*) FROM bots"), 1);
    }

    /// Item 4 regression: with the runtime not wired, a tick dispatches the
    /// delivery into the queue but claims nothing, so no run, attempt or gate
    /// is created and the bot stays free.
    #[test]
    fn disabled_runtime_creates_no_durable_run_or_attempt() {
        let directory = tempfile::tempdir().unwrap();
        let path = write_operator_file(directory.path(), OPERATOR_FILE);
        let config = load_config(&file_args(path), &hook_env).unwrap();
        let state = Arc::new(
            config
                .build_state(canonical_store(directory.path()))
                .unwrap(),
        );
        let body = br#"{"ref":"refs/heads/main"}"#;
        let now = sheeps_server::store::now_ms();
        state
            .accept_webhook(
                "hk_github",
                &signed_push_headers(now / 1000, body),
                body,
                now,
            )
            .expect("signed delivery");

        let gated = GatedInvoker {
            inner: RuntimePortInvoker::new(
                DisabledRuntime,
                CanonicalCoordinator::new(Arc::clone(&state)),
            ),
            runtime_enabled: RUNTIME_ADAPTER_WIRED,
        };
        let report = state.tick(&gated, now).unwrap();
        assert_eq!(report.deliveries_dispatched, 1);
        assert!(report.work_item_id.is_none(), "nothing is claimed");
        assert_eq!(count(&state, "SELECT COUNT(*) FROM runs"), 0);
        assert_eq!(count(&state, "SELECT COUNT(*) FROM run_attempts"), 0);
        assert_eq!(count(&state, "SELECT COUNT(*) FROM approvals"), 0);
        assert_eq!(
            count(
                &state,
                "SELECT COUNT(*) FROM work_items WHERE state = 'queued'"
            ),
            1
        );
    }

    /// Item 4 regression: a runtime that cannot start the attempt finishes the
    /// run as a terminal failure, so the next run of the bot is not blocked.
    #[test]
    fn failed_start_finishes_the_run_and_does_not_block_the_bot() {
        let directory = tempfile::tempdir().unwrap();
        let state = Arc::new(
            AutomationServerConfig::default()
                .build_state(canonical_store(directory.path()))
                .unwrap(),
        );
        let invoker = RuntimePortInvoker::new(
            DisabledRuntime,
            CanonicalCoordinator::new(Arc::clone(&state)),
        );
        assert!(invoker.invoke(&invocation("work_1")).is_err());
        assert_eq!(
            count(
                &state,
                "SELECT COUNT(*) FROM runs WHERE desired_state = 'failed'"
            ),
            1
        );
        assert_eq!(
            count(
                &state,
                "SELECT COUNT(*) FROM runs
                 WHERE desired_state NOT IN ('succeeded', 'failed', 'cancelled')"
            ),
            0
        );
        let next = CanonicalCoordinator::new(Arc::clone(&state))
            .create_automation_run(&invocation("work_2"));
        assert!(next.is_ok(), "the bot accepts a new run after the failure");
    }
}
