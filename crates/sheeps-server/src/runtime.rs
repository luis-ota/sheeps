//! Sheep invocation through the typed runtime.
//!
//! The server never receives a shell, a raw `hc` client or a path to execute.
//! It receives an already registered [`SheepSpec`] and hands a structured
//! `argv` to the core's [`RuntimePort`], the real port to the runtime
//! (`herdr-core` in the composition root). Run, attempt and bot identities must
//! first be returned by [`CoordinatorApi`] after durable persistence; this
//! adapter never invents them. The server is therefore an adapter, not a
//! second executor or coordinator.

use std::path::PathBuf;
use std::sync::Mutex;

use rusqlite::{Connection, OptionalExtension};
use sheeps_core::DomainError;
use sheeps_core::ids::{AttemptId, BotId, RunId};
use sheeps_core::model::{FailureKind, IdempotencyKey, NewRun, ReasonCode, RunState, RunTrigger};
use sheeps_core::ports::runtime::RuntimeStatus;
use sheeps_core::ports::{Clock, RuntimePort, SpawnRequest, TerminalRef, UlidIdGenerator};
use sheeps_core::service::{DomainService, RunCreation};
use sheeps_core::time::Timestamp;
use sheeps_store::DomainStore;

use crate::error::{ServerError, ServerResult};
use crate::server::ServerState;
use crate::store::approvals::action_digest;
use crate::store::now_ms;

/// Effective sheep fence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fence {
    /// Read only.
    Read,
    /// Reversible mutation in the pasture.
    Write,
    /// External effect; requires a gate.
    Act,
}

impl Fence {
    /// Contract name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::Act => "act",
        }
    }
}

/// Registered sheep: name, argv and directory already resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SheepSpec {
    /// Stable name within the workspace.
    pub name: String,
    /// Owning workspace.
    pub workspace_id: String,
    /// Provider command and arguments, without a shell.
    pub argv: Vec<String>,
    /// Pasture working directory.
    pub cwd: PathBuf,
    /// Effective fence.
    pub fence: Fence,
}

impl SheepSpec {
    /// Validates the spec and rejects any shell.
    pub fn new(
        name: impl Into<String>,
        workspace_id: impl Into<String>,
        argv: Vec<String>,
        cwd: PathBuf,
        fence: Fence,
    ) -> ServerResult<Self> {
        let spec = Self {
            name: name.into(),
            workspace_id: workspace_id.into(),
            argv,
            cwd,
            fence,
        };
        spec.validate()?;
        Ok(spec)
    }

    fn validate(&self) -> ServerResult<()> {
        if self.name.is_empty() || self.name.len() > 200 || self.workspace_id.is_empty() {
            return Err(ServerError::BadRequest("invalid sheep name"));
        }
        if self.argv.is_empty() || self.argv[0].is_empty() || self.cwd.as_os_str().is_empty() {
            return Err(ServerError::BadRequest("invalid sheep command"));
        }
        if self.argv.len() > 64 {
            return Err(ServerError::BadRequest("too many arguments"));
        }
        for argument in &self.argv {
            if argument.len() > 8_192
                || argument.contains('\0')
                || argument.chars().any(char::is_control)
            {
                return Err(ServerError::BadRequest("invalid argument"));
            }
        }
        reject_shell(&self.argv[0])?;
        Ok(())
    }

    /// Exact digest used by the gate and by idempotency.
    pub fn action_digest(&self, automation_id: &str, task: &str) -> String {
        action_digest(&[
            automation_id,
            &self.name,
            &self.argv.join("\u{1f}"),
            &self.cwd.to_string_lossy(),
            self.fence.as_str(),
            &crate::crypto::sha256_hex(task.as_bytes()),
        ])
    }
}

/// Registry of sheep known to the edge.
#[derive(Debug, Default, Clone)]
pub struct SheepRegistry {
    sheep: Vec<SheepSpec>,
}

impl SheepRegistry {
    /// Empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a sheep; name is unique per workspace.
    pub fn add(&mut self, spec: SheepSpec) -> ServerResult<()> {
        spec.validate()?;
        if self
            .sheep
            .iter()
            .any(|item| item.workspace_id == spec.workspace_id && item.name == spec.name)
        {
            return Err(ServerError::Conflict("duplicate sheep"));
        }
        self.sheep.push(spec);
        Ok(())
    }

    /// Looks up the sheep by workspace and name.
    pub fn get(&self, workspace_id: &str, name: &str) -> Option<&SheepSpec> {
        self.sheep
            .iter()
            .find(|item| item.workspace_id == workspace_id && item.name == name)
    }

    /// Resolves the workspace id for a sheep name when unique.
    pub fn workspace_for_name(&self, name: &str) -> Option<&str> {
        let mut found = self
            .sheep
            .iter()
            .filter(|item| item.name == name)
            .map(|item| item.workspace_id.as_str());
        let first = found.next()?;
        if found.next().is_some() {
            None
        } else {
            Some(first)
        }
    }
}

fn reject_shell(program: &str) -> ServerResult<()> {
    const SHELLS: &[&str] = &[
        "sh",
        "bash",
        "zsh",
        "fish",
        "dash",
        "ksh",
        "csh",
        "tcsh",
        "ash",
        "busybox",
        "cmd",
        "cmd.exe",
        "powershell",
        "pwsh",
        "env",
        "xargs",
        "script",
    ];
    let base = std::path::Path::new(program)
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or(program)
        .to_ascii_lowercase();
    if SHELLS.contains(&base.as_str()) {
        return Err(ServerError::ShellForbidden);
    }
    Ok(())
}

/// Request to invoke a sheep.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvocationRequest {
    /// Workspace.
    pub workspace_id: String,
    /// Originating automation.
    pub automation_id: String,
    /// Work item.
    pub work_item_id: String,
    /// Resolved sheep.
    pub sheep: SheepSpec,
    /// Rendered task (data inside the untrusted block already applied).
    pub task: String,
}

/// Identifiers returned by the coordinator after the run and attempt are
/// durably persisted. The edge never invents these identities.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistedRun {
    /// Persisted run.
    pub run_id: RunId,
    /// Persisted attempt.
    pub attempt_id: AttemptId,
    /// Existing bot that owns the run.
    pub bot_id: BotId,
    /// Idempotency key of the persisted run.
    pub idempotency_key: IdempotencyKey,
}

/// Coordinator boundary required before any runtime side effect.
///
/// The production implementation is [`StoreCoordinator`]: it persists the run
/// and attempt with `DomainService` on the canonical writer and returns only
/// committed identities. Test doubles implement this trait too, but nothing in
/// this crate treats them as a production path.
pub trait CoordinatorApi {
    /// Persists the run and attempt, or returns the existing idempotent run.
    /// Fails with a conflict when the run already carries an attempt, so a
    /// replay can never spawn a second process for the same work.
    fn create_automation_run(&self, request: &InvocationRequest) -> ServerResult<PersistedRun>;

    /// Binds the runtime terminal to the persisted attempt and confirms
    /// `Starting -> Running` in one transaction.
    fn confirm_start(&self, persisted: &PersistedRun, terminal: &TerminalRef) -> ServerResult<()>;

    /// Finishes a persisted run as a terminal failure with a closed reason
    /// code, so a run that never started cannot block the bot.
    fn fail_run(&self, run_id: RunId, reason: &'static str) -> ServerResult<()>;

    /// Reconciles active runs against the runtime, returning the number of
    /// runs transitioned.
    fn reconcile_runs(&self, _port: &dyn RuntimePort, _now_ms: i64) -> ServerResult<u32> {
        Ok(0)
    }
}

/// Wall clock for the production coordinator. The domain never reads it
/// directly; it receives it through [`Clock`].
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Timestamp {
        Timestamp::from_millis(u64::try_from(now_ms()).unwrap_or(0))
    }
}

/// Production [`CoordinatorApi`] over the canonical writer.
///
/// Every call runs on the same connection that owns the edge tables, through
/// `DomainService` and [`DomainStore`]. The bot is the canonical `bots` row whose
/// `name` equals the sheep name; a missing or archived bot fails closed. Run
/// keys are `auto:<automation>:<work item>`, so a replayed work item resolves to
/// the same run.
#[derive(Debug, Clone, Copy)]
pub struct StoreCoordinator<'a> {
    state: &'a ServerState,
}

impl<'a> StoreCoordinator<'a> {
    /// Binds the coordinator to the edge's single writer.
    pub const fn new(state: &'a ServerState) -> Self {
        Self { state }
    }
}

impl CoordinatorApi for StoreCoordinator<'_> {
    fn create_automation_run(&self, request: &InvocationRequest) -> ServerResult<PersistedRun> {
        let mut store = self.state.lock_store()?;
        let connection = store.connection_mut();
        let bot_id = lookup_bot(connection, &request.sheep.name)?;
        let existing_key = lookup_work_item_run_key(connection, &request.work_item_id)?;
        let acceptance_criterion = if existing_key.is_some() {
            "complete the requested task"
        } else {
            "complete the automation task"
        };
        let raw_key = existing_key
            .unwrap_or_else(|| format!("auto:{}:{}", request.automation_id, request.work_item_id));
        let idempotency_key = IdempotencyKey::new(raw_key).map_err(domain_error)?;
        let clock = SystemClock;
        let mut ids = UlidIdGenerator;
        let mut service = DomainService::new(&clock, &mut ids);
        let mut port = DomainStore::new(connection);
        let new_run = NewRun {
            idempotency_key: idempotency_key.clone(),
            trigger: RunTrigger::Manual,
            task: request.task.clone(),
            acceptance_criteria: vec![acceptance_criterion.to_owned()],
        };
        let run = match service
            .create_run(&mut port, bot_id, new_run)
            .map_err(domain_error)?
        {
            RunCreation::Created(run) | RunCreation::Existing(run) => run,
        };
        if run.current_attempt_id.is_some() {
            // The attempt was already persisted, so a runtime may already own
            // it. Refuse instead of spawning a second process.
            return Err(ServerError::Conflict("run already started"));
        }
        if matches!(run.state, RunState::Queued | RunState::Provisioning) {
            service
                .prepare_run(&mut port, run.id)
                .map_err(domain_error)?;
        }
        let attempt = service
            .create_attempt(&mut port, run.id)
            .map_err(domain_error)?;
        Ok(PersistedRun {
            run_id: run.id,
            attempt_id: attempt.id,
            bot_id: run.bot_id,
            idempotency_key,
        })
    }

    fn confirm_start(&self, persisted: &PersistedRun, terminal: &TerminalRef) -> ServerResult<()> {
        let mut store = self.state.lock_store()?;
        let clock = SystemClock;
        let mut ids = UlidIdGenerator;
        let mut service = DomainService::new(&clock, &mut ids);
        let mut port = DomainStore::new(store.connection_mut());
        service
            .confirm_attempt_start(
                &mut port,
                persisted.run_id,
                persisted.attempt_id,
                terminal.clone(),
            )
            .map_err(domain_error)
    }

    fn fail_run(&self, run_id: RunId, reason: &'static str) -> ServerResult<()> {
        let mut store = self.state.lock_store()?;
        let clock = SystemClock;
        let mut ids = UlidIdGenerator;
        let mut service = DomainService::new(&clock, &mut ids);
        let mut port = DomainStore::new(store.connection_mut());
        let reason = ReasonCode::new(reason).map_err(domain_error)?;
        service
            .fail_run(&mut port, run_id, FailureKind::Infrastructure, reason)
            .map_err(domain_error)
    }

    fn reconcile_runs(&self, port: &dyn RuntimePort, now_ms: i64) -> ServerResult<u32> {
        struct PendingReconcile {
            run_id: RunId,
            attempt_id: AttemptId,
            attempt_finished: bool,
            terminal: TerminalRef,
            workspace_id: Option<String>,
        }

        let candidates: Vec<PendingReconcile> = {
            let store = self.state.lock_store()?;
            let connection = store.connection();
            let mut stmt = connection.prepare(
                "SELECT r.run_id, ra.attempt_id, ra.attempt_json, b.name,
                        (SELECT wi.workspace_id FROM work_items wi
                         WHERE json_extract(wi.payload_json, '$.run_id') = r.run_id
                         LIMIT 1)
                 FROM runs r
                 JOIN run_attempts ra ON ra.run_id = r.run_id
                 JOIN bots b ON b.bot_id = r.bot_id
                 WHERE r.observed_state IN ('starting', 'running', 'waiting_approval', 'blocked_human')
                   AND ra.attempt_json IS NOT NULL
                 ORDER BY r.created_at_ms ASC, ra.attempt_no DESC",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, Option<String>>(4)?,
                ))
            })?;
            let mut seen = std::collections::HashSet::new();
            let mut out = Vec::new();
            for row in rows {
                let (run_raw, attempt_raw, attempt_json, bot_name, wi_ws) = row?;
                if !seen.insert(run_raw.clone()) {
                    continue;
                }
                let Ok(attempt) =
                    serde_json::from_str::<sheeps_core::model::Attempt>(&attempt_json)
                else {
                    continue;
                };
                let Some(terminal) = attempt.terminal else {
                    continue;
                };
                let Ok(run_id) = RunId::parse(&run_raw) else {
                    continue;
                };
                let Ok(attempt_id) = AttemptId::parse(&attempt_raw) else {
                    continue;
                };
                let workspace_id = wi_ws.or_else(|| {
                    self.state
                        .sheep
                        .workspace_for_name(&bot_name)
                        .map(str::to_owned)
                });
                out.push(PendingReconcile {
                    run_id,
                    attempt_id,
                    attempt_finished: attempt.finished_at.is_some(),
                    terminal,
                    workspace_id,
                });
            }
            out
        };

        let mut transitioned = 0_u32;
        for item in candidates {
            let observation = match port.observe(&item.terminal) {
                Ok(obs) => obs,
                Err(_) => sheeps_core::ports::RuntimeObservation::new(RuntimeStatus::Lost),
            };
            let status_snapshot = observation.status.clone();
            let mut store = self.state.lock_store()?;
            let clock = SystemClock;
            let mut ids = UlidIdGenerator;
            let mut service = DomainService::new(&clock, &mut ids);
            let mut domain_port = DomainStore::new(store.connection_mut());
            let disposition = service
                .apply_runtime_observation(&mut domain_port, item.run_id, observation)
                .map_err(domain_error)?;
            if matches!(
                disposition,
                sheeps_core::model::run::RuntimeDisposition::Transitioned(_)
            ) {
                transitioned += 1;
                if !item.attempt_finished {
                    let finish_reason = match status_snapshot {
                        RuntimeStatus::Done | RuntimeStatus::Idle => {
                            Some(sheeps_core::model::attempt::FinishReason::Exited(0))
                        }
                        RuntimeStatus::Exited { code } => {
                            Some(sheeps_core::model::attempt::FinishReason::Exited(code))
                        }
                        RuntimeStatus::Error => {
                            Some(sheeps_core::model::attempt::FinishReason::Exited(1))
                        }
                        RuntimeStatus::Lost => {
                            Some(sheeps_core::model::attempt::FinishReason::RuntimeLost)
                        }
                        _ => None,
                    };
                    if let Some(reason) = finish_reason {
                        let _ = service.finish_attempt(
                            &mut domain_port,
                            item.run_id,
                            item.attempt_id,
                            reason,
                        );
                    }
                }
                if let Some(workspace_id) = item.workspace_id.as_deref() {
                    let (kind, state_str) = match status_snapshot {
                        RuntimeStatus::Done | RuntimeStatus::Idle => {
                            ("run.completed", "needs_review")
                        }
                        RuntimeStatus::Exited { code: 0 } => ("run.completed", "needs_review"),
                        RuntimeStatus::Exited { .. } | RuntimeStatus::Error => {
                            ("run.failed", "failed")
                        }
                        RuntimeStatus::Lost => ("run.lost", "unknown"),
                        RuntimeStatus::Blocked(_) => ("run.blocked", "blocked_human"),
                        RuntimeStatus::Working => ("run.running", "running"),
                    };
                    let run_id_str = item.run_id.to_string();
                    let payload = serde_json::json!({
                        "run_id": &run_id_str,
                        "state": state_str,
                        "terminal_id": &item.terminal.terminal_id,
                    });
                    if let Ok(published) = crate::store::wake::publish(
                        &mut store,
                        crate::store::wake::EventInput {
                            workspace_id,
                            kind,
                            aggregate_id: &run_id_str,
                            payload: &payload,
                            occurred_at_ms: now_ms,
                        },
                        &[],
                    ) {
                        self.state.broadcast_event(crate::server::StreamEvent {
                            workspace_id: workspace_id.to_owned(),
                            seq: published.workspace_seq,
                            event_id: published.event_id,
                            kind: kind.to_owned(),
                            aggregate_id: run_id_str,
                            payload,
                            occurred_at_ms: now_ms,
                        });
                    }
                }
            }
        }
        Ok(transitioned)
    }
}

fn lookup_work_item_run_key(
    connection: &Connection,
    work_item_id: &str,
) -> ServerResult<Option<String>> {
    let raw: Option<String> = connection
        .query_row(
            "SELECT json_extract(payload_json, '$.run_idempotency_key')
             FROM work_items WHERE work_item_id = ?1",
            [work_item_id],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    Ok(raw)
}

fn lookup_bot(connection: &Connection, sheep_name: &str) -> ServerResult<BotId> {
    let raw: Option<String> = connection
        .query_row(
            "SELECT bot_id FROM bots WHERE name = ?1 AND archived_at_ms IS NULL",
            [sheep_name],
            |row| row.get(0),
        )
        .optional()?;
    let raw = raw.ok_or(ServerError::NotFound("bot"))?;
    BotId::parse(&raw).map_err(|_| ServerError::Internal)
}

fn domain_error(error: DomainError) -> ServerError {
    match error {
        DomainError::NotFound { entity, .. } => ServerError::NotFound(entity),
        DomainError::Conflict(sheeps_core::error::ConflictCode::IdempotencyMismatch) => {
            ServerError::IdempotencyConflict
        }
        DomainError::Conflict(_) | DomainError::InvalidTransition { .. } => {
            ServerError::Conflict("domain state")
        }
        _ => ServerError::Internal,
    }
}

/// Invocation receipt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvocationReceipt {
    /// Coordinator-persisted run id.
    pub run_id: String,
    /// Terminal returned by the runtime (core id, never invented).
    pub terminal_id: String,
    /// Observed status.
    pub status: String,
    /// The runtime accepted and started the execution.
    pub started: bool,
}

/// Port used by the worker.
pub trait SheepInvoker {
    /// Whether sheeps can be started right now. The worker checks this before
    /// claiming work, so a disabled runtime leaves the queue untouched and no
    /// run or attempt is created for work it cannot execute.
    fn ready(&self) -> ServerResult<()> {
        Ok(())
    }

    /// Invokes the sheep and returns the runtime receipt.
    fn invoke(&self, request: &InvocationRequest) -> ServerResult<InvocationReceipt>;

    /// Reconciles active runs against the runtime.
    fn reconcile(&self, _now_ms: i64) -> ServerResult<u32> {
        Ok(0)
    }
}

/// Adapter from the coordinator and the core's real runtime port to the edge.
#[derive(Debug, Clone, Copy)]
pub struct RuntimePortInvoker<P, C> {
    port: P,
    coordinator: C,
}

impl<P, C> RuntimePortInvoker<P, C> {
    /// Wraps a real coordinator and runtime port.
    pub const fn new(port: P, coordinator: C) -> Self {
        Self { port, coordinator }
    }
}

impl<P: RuntimePort, C: CoordinatorApi> SheepInvoker for RuntimePortInvoker<P, C> {
    fn invoke(&self, request: &InvocationRequest) -> ServerResult<InvocationReceipt> {
        let persisted = self.coordinator.create_automation_run(request)?;
        match self.start(request, &persisted) {
            Ok(receipt) if receipt.started => Ok(receipt),
            Ok(receipt) => {
                // The runtime answered but did not start work: the persisted run
                // must not stay active, or it blocks the bot's next run.
                self.finish_unstarted(&persisted, "runtime_not_started");
                Ok(receipt)
            }
            Err(error) => {
                self.finish_unstarted(&persisted, error.code());
                Err(error)
            }
        }
    }

    fn reconcile(&self, now_ms: i64) -> ServerResult<u32> {
        self.coordinator.reconcile_runs(&self.port, now_ms)
    }
}

impl<P: RuntimePort, C: CoordinatorApi> RuntimePortInvoker<P, C> {
    fn finish_unstarted(&self, persisted: &PersistedRun, reason: &'static str) {
        if let Err(cleanup) = self.coordinator.fail_run(persisted.run_id, reason) {
            tracing::error!(
                code = cleanup.code(),
                "could not finish a run after a runtime failure"
            );
        }
    }

    fn start(
        &self,
        request: &InvocationRequest,
        persisted: &PersistedRun,
    ) -> ServerResult<InvocationReceipt> {
        let spawn = SpawnRequest::new(
            persisted.run_id,
            persisted.attempt_id,
            persisted.bot_id,
            request.sheep.argv.clone(),
            request.sheep.cwd.clone(),
            persisted.idempotency_key.clone(),
        )
        .map_err(|_| ServerError::Runtime("invalid spawn request"))?;
        let terminal: TerminalRef = self
            .port
            .spawn(spawn)
            .map_err(|_| ServerError::Runtime("runtime spawn failed"))?;
        match self.attach(request, persisted, &terminal) {
            Ok(receipt) => Ok(receipt),
            Err(error) => {
                // A live terminal without a committed start must not keep running.
                if self.port.stop(&terminal).is_err() {
                    tracing::error!("could not stop a terminal after a failed start");
                }
                Err(error)
            }
        }
    }

    fn attach(
        &self,
        request: &InvocationRequest,
        persisted: &PersistedRun,
        terminal: &TerminalRef,
    ) -> ServerResult<InvocationReceipt> {
        self.coordinator.confirm_start(persisted, terminal)?;
        self.port
            .send(terminal, &request.task)
            .map_err(|_| ServerError::Runtime("runtime send failed"))?;
        let observation = self
            .port
            .observe(terminal)
            .map_err(|_| ServerError::Runtime("runtime observe failed"))?;
        let (status, started) = match observation.status {
            RuntimeStatus::Working => ("working", true),
            RuntimeStatus::Done => ("done", true),
            RuntimeStatus::Idle => ("idle", false),
            RuntimeStatus::Exited { .. } => ("exited", false),
            RuntimeStatus::Blocked(_) => ("blocked", false),
            RuntimeStatus::Error => ("error", false),
            RuntimeStatus::Lost => ("lost", false),
        };
        Ok(InvocationReceipt {
            run_id: persisted.run_id.to_string(),
            terminal_id: terminal.terminal_id.clone(),
            status: status.to_owned(),
            started,
        })
    }
}

/// Invoker that refuses every sheep. It is the runtime of this crate until a
/// real `RuntimePort` is composed: `ready` fails, so the worker leaves the queue
/// untouched and creates no run, attempt or gate for work it cannot execute.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DisabledRuntime;

impl SheepInvoker for DisabledRuntime {
    fn ready(&self) -> ServerResult<()> {
        Err(ServerError::Runtime("runtime disabled"))
    }

    fn invoke(&self, _request: &InvocationRequest) -> ServerResult<InvocationReceipt> {
        Err(ServerError::Runtime("runtime disabled"))
    }
}

/// Observation-only invoker used by contract tests; it records requests and
/// echoes a coordinator-supplied persisted run.
#[doc(hidden)]
#[derive(Debug)]
pub struct RecordingInvoker {
    requests: Mutex<Vec<InvocationRequest>>,
    fail: bool,
    persisted: PersistedRun,
}

impl RecordingInvoker {
    /// Observation-only invoker that echoes a run already supplied by a
    /// coordinator. It does not create domain identities or a runtime terminal.
    pub fn new(persisted: PersistedRun) -> Self {
        Self {
            requests: Mutex::new(Vec::new()),
            fail: false,
            persisted,
        }
    }

    /// Invoker that refuses every invocation after a persisted run is supplied.
    pub fn failing(persisted: PersistedRun) -> Self {
        Self {
            requests: Mutex::new(Vec::new()),
            fail: true,
            persisted,
        }
    }

    /// Observed requests.
    pub fn requests(&self) -> Vec<InvocationRequest> {
        self.requests.lock().expect("lock").clone()
    }
}

impl SheepInvoker for RecordingInvoker {
    fn invoke(&self, request: &InvocationRequest) -> ServerResult<InvocationReceipt> {
        self.requests.lock().expect("lock").push(request.clone());
        if self.fail {
            return Err(ServerError::Runtime("simulated failure"));
        }
        Ok(InvocationReceipt {
            run_id: self.persisted.run_id.to_string(),
            terminal_id: "terminal_recording".to_owned(),
            status: "working".to_owned(),
            started: true,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use sheeps_core::model::IdempotencyKey;
    use sheeps_core::ports::{IdGenerator, UlidIdGenerator};

    struct FixedCoordinator {
        persisted: PersistedRun,
    }

    impl CoordinatorApi for FixedCoordinator {
        fn create_automation_run(
            &self,
            _request: &InvocationRequest,
        ) -> ServerResult<PersistedRun> {
            Ok(self.persisted.clone())
        }

        fn confirm_start(
            &self,
            _persisted: &PersistedRun,
            _terminal: &TerminalRef,
        ) -> ServerResult<()> {
            Ok(())
        }

        fn fail_run(&self, _run_id: RunId, _reason: &'static str) -> ServerResult<()> {
            Ok(())
        }
    }

    fn persisted_run() -> PersistedRun {
        let mut ids = UlidIdGenerator;
        PersistedRun {
            run_id: ids.run_id().unwrap(),
            attempt_id: ids.attempt_id().unwrap(),
            bot_id: ids.bot_id().unwrap(),
            idempotency_key: IdempotencyKey::new("auto:auto:wi_1").unwrap(),
        }
    }

    struct CountingRuntime {
        spawns: Arc<AtomicUsize>,
        argv: Arc<Mutex<Vec<Vec<String>>>>,
        run_ids: Arc<Mutex<Vec<RunId>>>,
        inputs: Arc<Mutex<Vec<String>>>,
        status: RuntimeStatus,
    }

    impl RuntimePort for CountingRuntime {
        fn spawn(&self, request: SpawnRequest) -> sheeps_core::DomainResult<TerminalRef> {
            self.spawns.fetch_add(1, Ordering::SeqCst);
            self.argv.lock().unwrap().push(request.argv);
            self.run_ids.lock().unwrap().push(request.run_id);
            TerminalRef::new("term-core-1", None)
        }

        fn send(&self, _terminal: &TerminalRef, input: &str) -> sheeps_core::DomainResult<()> {
            self.inputs.lock().unwrap().push(input.to_owned());
            Ok(())
        }

        fn observe(
            &self,
            _terminal: &TerminalRef,
        ) -> sheeps_core::DomainResult<sheeps_core::ports::RuntimeObservation> {
            Ok(sheeps_core::ports::RuntimeObservation::new(
                self.status.clone(),
            ))
        }

        fn stop(&self, _terminal: &TerminalRef) -> sheeps_core::DomainResult<()> {
            Ok(())
        }
    }

    fn sheep(argv: Vec<&str>) -> ServerResult<SheepSpec> {
        SheepSpec::new(
            "reviewer",
            "ws",
            argv.into_iter().map(str::to_owned).collect(),
            PathBuf::from("/pasture"),
            Fence::Read,
        )
    }

    #[test]
    fn shell_is_rejected_before_any_spawn() {
        for program in ["sh", "/bin/bash", "env", "pwsh"] {
            assert!(
                matches!(
                    sheep(vec![program, "-c", "echo hi"]),
                    Err(ServerError::ShellForbidden)
                ),
                "{program}"
            );
        }
    }

    #[test]
    fn invocation_uses_the_typed_runtime_port() {
        let spawns = Arc::new(AtomicUsize::new(0));
        let argv = Arc::new(Mutex::new(Vec::new()));
        let run_ids = Arc::new(Mutex::new(Vec::new()));
        let inputs = Arc::new(Mutex::new(Vec::new()));
        let runtime = CountingRuntime {
            spawns: Arc::clone(&spawns),
            argv: Arc::clone(&argv),
            run_ids: Arc::clone(&run_ids),
            inputs: Arc::clone(&inputs),
            status: RuntimeStatus::Working,
        };
        let persisted = persisted_run();
        let invoker = RuntimePortInvoker::new(
            runtime,
            FixedCoordinator {
                persisted: persisted.clone(),
            },
        );
        let request = InvocationRequest {
            workspace_id: "ws".into(),
            automation_id: "auto".into(),
            work_item_id: "wi_1".into(),
            sheep: sheep(vec!["provider", "--model", "small"]).unwrap(),
            task: "review the push".into(),
        };
        let receipt = invoker.invoke(&request).unwrap();
        assert!(receipt.started);
        assert_eq!(receipt.terminal_id, "term-core-1");
        assert_eq!(receipt.run_id, persisted.run_id.to_string());
        assert_eq!(spawns.load(Ordering::SeqCst), 1);
        assert_eq!(run_ids.lock().unwrap()[0], persisted.run_id);
        assert_eq!(
            argv.lock().unwrap()[0],
            vec!["provider", "--model", "small"]
        );
        assert_eq!(inputs.lock().unwrap()[0], "review the push");
    }

    #[test]
    fn digest_changes_when_argv_changes() {
        let first = sheep(vec!["provider", "--model", "small"]).unwrap();
        let second = sheep(vec!["provider", "--model", "large"]).unwrap();
        assert_ne!(
            first.action_digest("auto", "task"),
            second.action_digest("auto", "task")
        );
    }

    #[test]
    fn disabled_runtime_refuses_before_any_side_effect() {
        let request = InvocationRequest {
            workspace_id: "ws".into(),
            automation_id: "auto".into(),
            work_item_id: "wi_1".into(),
            sheep: sheep(vec!["provider"]).unwrap(),
            task: "review the push".into(),
        };
        assert!(DisabledRuntime.ready().is_err());
        assert!(DisabledRuntime.invoke(&request).is_err());
    }

    #[test]
    fn unknown_bot_fails_closed_on_the_canonical_store() {
        let store = crate::testing::open_store();
        assert!(matches!(
            lookup_bot(store.connection(), "reviewer"),
            Err(ServerError::NotFound("bot"))
        ));
    }
}
