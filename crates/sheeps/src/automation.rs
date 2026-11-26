//! Composition root of the automation edge.
//!
//! One canonical [`sheeps_store::Store`] is opened here and lent to
//! `sheeps-server` through `EdgeBackend`. `CanonicalCoordinator` implements the
//! server's `CoordinatorApi` by running `sheeps_core::DomainService` over
//! `sheeps_store::DomainStore` (a `StorePort`) on that same connection. Runs,
//! attempts, approvals, outbox and audit therefore live in the canonical
//! store; the edge never opens `automation.sqlite3` and never becomes a second
//! writer.
//!
//! The listener is disabled by default. Enabling it binds the configured
//! address; a non-loopback bind requires an operator token for management
//! routes while signed hooks keep their HMAC credential. Action mediation,
//! allowlists, Browser and WebTools are deliberately not wired here.

use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension};
use sheeps_core::error::{DomainError, DomainResult};
use sheeps_core::ids::{AttemptId, RunId};
use sheeps_core::model::schedule::RunTrigger;
use sheeps_core::model::{Bot, IdempotencyKey, NewRun, ProviderConfig, RunLimits, RunState};
use sheeps_core::policy::{Fence as CoreFence, PolicySnapshot, PolicyVersion};
use sheeps_core::ports::{
    Clock, RuntimeObservation, RuntimePort, SpawnRequest, TerminalRef, UlidIdGenerator,
};
use sheeps_core::secret::SecretValue;
use sheeps_core::service::DomainService;
use sheeps_core::time::Timestamp;
use sheeps_server::auth::{ApiToken, Scope, TokenRegistry};
use sheeps_server::automation::{AutomationConfig, AutomationRegistry};
use sheeps_server::hooks::{HookConfig, HookRegistry};
use sheeps_server::runtime::{CoordinatorApi, Fence, InvocationRequest, PersistedRun, SheepSpec};
use sheeps_server::server::{ListenerPolicy, ServerConfig, ServerState, serve};
use sheeps_server::{EdgeBackend, ServerError, ServerResult, ServerStore};
use sheeps_store::{DomainStore, Store};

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

impl AutomationServerConfig {
    /// Builds configuration from environment variables, keeping all secrets as
    /// `SecretValue` references and defaulting to disabled.
    pub fn from_env() -> Result<Self, String> {
        let enabled = matches!(
            std::env::var("SHEEPS_SERVER_ENABLED").as_deref(),
            Ok("1" | "true" | "TRUE")
        );
        let bind = match std::env::var("SHEEPS_SERVER_BIND") {
            Ok(raw) => raw
                .parse()
                .map_err(|_| "invalid SHEEPS_SERVER_BIND".to_owned())?,
            Err(_) => "127.0.0.1:8787".parse().expect("valid loopback address"),
        };
        let operator_token = std::env::var("SHEEPS_SERVER_OPERATOR_TOKEN")
            .ok()
            .map(SecretValue::new);
        let api_token = std::env::var("SHEEPS_SERVER_API_TOKEN")
            .ok()
            .map(SecretValue::new);
        let api_workspace = std::env::var("SHEEPS_SERVER_API_WORKSPACE").ok();
        let tick_ms = match std::env::var("SHEEPS_SERVER_TICK_MS") {
            Ok(raw) => raw
                .parse()
                .map_err(|_| "invalid SHEEPS_SERVER_TICK_MS".to_owned())?,
            Err(_) => 1_000,
        };
        if tick_ms == 0 {
            return Err("SHEEPS_SERVER_TICK_MS must be positive".to_owned());
        }
        let allow_local_approvals = matches!(
            std::env::var("SHEEPS_SERVER_LOCAL_APPROVALS").as_deref(),
            Ok("1" | "true" | "TRUE")
        );
        Ok(Self {
            enabled,
            bind,
            operator_token,
            api_token,
            api_workspace,
            tick_ms,
            allow_local_approvals,
            ..Self::default()
        })
    }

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

fn stable_bot_id(workspace: &str, name: &str) -> sheeps_core::ids::BotId {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(format!("automation:{workspace}:{name}").as_bytes());
    let mut bytes = [0_u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    let timestamp = u64::from_be_bytes(bytes[..8].try_into().expect("eight bytes"));
    let random = u128::from_be_bytes(bytes);
    sheeps_core::ids::BotId::from_ulid(ulid::Ulid::from_parts(timestamp, random))
}

/// Ensures the sheep has a durable bot and a frozen version before a run is
/// created. Permissions are taken from the registered fence; no allowlist or
/// action mediation is granted here.
fn ensure_bot(store: &mut ServerStore, spec: &SheepSpec) -> Result<Bot, String> {
    let id = stable_bot_id(&spec.workspace_id, &spec.name);
    let key = format!("automation.domain.bot.{id}");
    let existing: Option<i64> = store
        .connection()
        .query_row(
            "SELECT 1 FROM bots WHERE bot_id = ?1",
            [id.to_string()],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| format!("lookup bot: {error}"))?;
    if existing.is_none() {
        let now = Timestamp::from_millis(sheeps_server::store::now_ms() as u64);
        let policy = PolicySnapshot::new(
            PolicyVersion::new(1),
            match spec.fence {
                Fence::Read => CoreFence::Read,
                Fence::Write => CoreFence::Write,
                Fence::Act => CoreFence::Act,
            },
            BTreeSet::new(),
        );
        let bot = Bot::new(
            id,
            spec.name.clone(),
            sheeps_core::model::HumanId::new("local-operator")
                .map_err(|_| "invalid local operator".to_owned())?,
            "automation sheep".to_owned(),
            ProviderConfig::new(
                "automation".to_owned(),
                spec.argv.clone(),
                spec.name.clone(),
            )
            .map_err(|error| format!("provider config: {error}"))?,
            spec.cwd.clone(),
            policy.clone(),
            RunLimits::default(),
            now,
        )
        .map_err(|error| format!("bot: {error}"))?;
        let bot_json = serde_json::to_string(&bot).map_err(|_| "bot json".to_owned())?;
        let policy_json = serde_json::to_string(&policy).map_err(|_| "policy json".to_owned())?;
        let spec_hash = sheeps_core::hash::ContentHash::compute_json(&bot)
            .map_err(|_| "bot hash".to_owned())?
            .to_string();
        let policy_hash = sheeps_core::hash::ContentHash::compute_json(&policy)
            .map_err(|_| "policy hash".to_owned())?
            .to_string();
        let now_ms = now.as_millis() as i64;
        let transaction = store
            .transaction()
            .map_err(|error| format!("begin: {error}"))?;
        transaction
            .execute(
                "INSERT INTO bots(bot_id, name, role, provider, workspace, policy_version,
                     archived_at_ms, created_at_ms, updated_at_ms)
                 VALUES (?1, ?2, 'automation', 'automation', ?3, ?4, NULL, ?5, ?5)",
                rusqlite::params![
                    id.to_string(),
                    &spec.name,
                    &spec.workspace_id,
                    policy.version.to_string(),
                    now_ms,
                ],
            )
            .map_err(|error| format!("create bot: {error}"))?;
        transaction
            .execute(
                "INSERT INTO bot_versions(bot_id, version, spec_json, spec_hash,
                     policy_snapshot_json, policy_hash, created_at_ms)
                 VALUES (?1, 1, ?2, ?3, ?4, ?5, ?6)",
                rusqlite::params![
                    id.to_string(),
                    bot_json,
                    spec_hash,
                    policy_json,
                    policy_hash,
                    now_ms,
                ],
            )
            .map_err(|error| format!("create bot version: {error}"))?;
        transaction
            .execute(
                "INSERT INTO settings(key, value_json, updated_at_ms) VALUES (?1, ?2, ?3)
                 ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json,
                     updated_at_ms = excluded.updated_at_ms",
                rusqlite::params![key, bot_json, now_ms],
            )
            .map_err(|error| format!("save bot: {error}"))?;
        transaction
            .commit()
            .map_err(|error| format!("commit: {error}"))?;
    }
    let raw: Option<String> = store
        .connection()
        .query_row(
            "SELECT value_json FROM settings WHERE key = ?1",
            [key],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| format!("load bot: {error}"))?;
    let raw = raw.ok_or_else(|| "bot setting missing".to_owned())?;
    serde_json::from_str(&raw).map_err(|_| "invalid bot setting".to_owned())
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
            let bot = ensure_bot(store, &request.sheep).map_err(|_| ServerError::Unavailable)?;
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
            // An idempotent replay returns the already persisted run. The
            // attempt is created once and reused: `create_attempt` does not
            // link the run, so the attempt is looked up in its projection.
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
}

/// Starts the configured listener and autonomy loop. Returns immediately when
/// the configuration is disabled.
pub async fn run(config: AutomationServerConfig, store: Store) -> ServerResult<()> {
    if !config.enabled {
        tracing::info!("automation server disabled by default");
        return Ok(());
    }
    let policy = config.listener_policy()?;
    let state = Arc::new(config.build_state(store)?);
    let listener = tokio::net::TcpListener::bind(config.bind).await?;
    let tick_interval = Duration::from_millis(config.tick_ms);
    let tick_state = Arc::clone(&state);
    let ticks = async move {
        loop {
            tokio::time::sleep(tick_interval).await;
            let invoker = sheeps_server::RuntimePortInvoker::new(
                DisabledRuntime,
                CanonicalCoordinator::new(Arc::clone(&tick_state)),
            );
            let now = sheeps_server::store::now_ms();
            if let Err(error) = tick_state.tick(&invoker, now) {
                tracing::warn!(code = error.code(), "automation tick failed");
            }
        }
    };
    let (result, ()) = tokio::join!(serve(Arc::clone(&state), listener, policy), ticks);
    result
}

/// CLI entry point. Without `--enable` nothing is bound or persisted.
pub async fn run_cli(
    enable: bool,
    bind: Option<String>,
    tick_ms: Option<u64>,
) -> Result<(), String> {
    let mut config = AutomationServerConfig::from_env()?;
    if enable {
        config.enabled = true;
    }
    if let Some(raw) = bind {
        config.bind = raw.parse().map_err(|_| "invalid bind address".to_owned())?;
    }
    if let Some(tick_ms) = tick_ms {
        config.tick_ms = tick_ms;
    }
    if config.tick_ms == 0 {
        return Err("tick interval must be positive".to_owned());
    }
    if !config.enabled {
        println!("automation server is disabled; pass --enable to start it");
        return Ok(());
    }
    let context = crate::service::AppContext::default();
    let store = context.open_store().map_err(|error| error.to_string())?;
    run(config, store).await.map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    use sheeps_server::crypto::sign;
    use sheeps_server::http::Headers;
    use sheeps_server::server::WebhookReceipt;

    fn state_with(store: Store) -> Arc<ServerState> {
        let config = AutomationServerConfig::default();
        Arc::new(config.build_state(store).unwrap())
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

    fn invocation() -> InvocationRequest {
        InvocationRequest {
            workspace_id: "ws".into(),
            automation_id: "auto".into(),
            work_item_id: "work_1".into(),
            sheep: sheep(),
            task: "review the push".into(),
        }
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

    #[test]
    fn coordinator_reuses_the_canonical_store_without_a_second_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("state.sqlite3");
        let store = Store::open(&path).unwrap();
        let state = state_with(store);
        let coordinator = CanonicalCoordinator::new(Arc::clone(&state));
        let first = coordinator
            .create_automation_run(&invocation())
            .expect("canonical run");
        let second = coordinator
            .create_automation_run(&invocation())
            .expect("idempotent run");
        assert_eq!(first.run_id, second.run_id);
        assert_eq!(first.attempt_id, second.attempt_id);

        state.with_store(|edge| {
            let connection = edge.connection();
            let runs: i64 = connection
                .query_row("SELECT COUNT(*) FROM runs", [], |row| row.get(0))
                .unwrap();
            let attempts: i64 = connection
                .query_row("SELECT COUNT(*) FROM run_attempts", [], |row| row.get(0))
                .unwrap();
            let outbox: i64 = connection
                .query_row("SELECT COUNT(*) FROM outbox", [], |row| row.get(0))
                .unwrap();
            let audit: i64 = connection
                .query_row("SELECT COUNT(*) FROM audit_events", [], |row| row.get(0))
                .unwrap();
            assert_eq!(runs, 1);
            assert_eq!(attempts, 1);
            assert!(outbox > 0, "domain events must reach the canonical outbox");
            assert!(audit > 0, "domain events must reach the canonical audit");
        });
        assert!(!directory.path().join("automation.sqlite3").exists());
    }

    #[test]
    fn configured_hook_accepts_only_signed_deliveries() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().join("state.sqlite3")).unwrap();
        let mut config = AutomationServerConfig::default();
        config.hooks.push(HookConfig::new(
            "hk_test",
            "ws",
            "github",
            "key_1",
            "hook-secret",
        ));
        let state = Arc::new(config.build_state(store).unwrap());
        let body = br#"{"action":"push"}"#;
        let timestamp = sheeps_server::store::now_ms() / 1000;
        let event = "github.push";
        let signature = sign(b"hook-secret", timestamp, event, "idem_1", body).unwrap();
        let mut headers = Headers::new();
        headers.insert("content-type", "application/json");
        headers.insert("sheeps-key-id", "key_1");
        headers.insert("sheeps-timestamp", &timestamp.to_string());
        headers.insert("sheeps-signature", &format!("t={timestamp},v1={signature}"));
        headers.insert("sheeps-event", event);
        headers.insert("idempotency-key", "idem_1");
        let receipt: WebhookReceipt = state
            .accept_webhook("hk_test", &headers, body, timestamp * 1000)
            .expect("signed delivery");
        assert_eq!(receipt.status, "accepted");
        assert!(!receipt.duplicate);

        headers.insert("sheeps-event", "github.pull_request");
        assert!(
            state
                .accept_webhook("hk_test", &headers, body, timestamp * 1000)
                .is_err()
        );
    }
}
