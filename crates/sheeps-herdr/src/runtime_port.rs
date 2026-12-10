//! Synchronous `sheeps_core::ports::RuntimePort` implementation over `HerdrPort`.

use std::future::Future;
use std::sync::{Arc, RwLock};

use sheeps_core::error::{DomainError, DomainResult};
use sheeps_core::ports::{
    BlockedReason, RuntimeObservation, RuntimePort, RuntimeStatus,
    SpawnRequest as CoreSpawnRequest, TerminalRef as CoreTerminalRef,
};

use crate::error::HerdrError;
use crate::model::{
    BlockedKind, CancelPolicy, RunOwnership, SendRequest, SpawnRequest, TerminalRecord,
    TerminalRef, TerminalState, TerminalStatus,
};
use crate::{HerdrClient, HerdrConfig, HerdrPort};

/// Production `sheeps_core::ports::RuntimePort` backed by `herdr-core` (`HerdrClient`).
pub struct HerdrCoreRuntimePort {
    port: Arc<dyn HerdrPort>,
    runtime: tokio::runtime::Runtime,
    herd_id: String,
    core_id: RwLock<Option<String>>,
}

impl std::fmt::Debug for HerdrCoreRuntimePort {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("HerdrCoreRuntimePort")
            .field("herd_id", &self.herd_id)
            .finish_non_exhaustive()
    }
}

impl HerdrCoreRuntimePort {
    /// Creates a runtime port backed by an arbitrary `HerdrPort` (such as `HerdrClient`).
    pub fn new(port: Arc<dyn HerdrPort>) -> DomainResult<Self> {
        Self::with_herd_id(port, "default")
    }

    /// Creates a runtime port with an explicit herd identifier for run ownership labels.
    pub fn with_herd_id(
        port: Arc<dyn HerdrPort>,
        herd_id: impl Into<String>,
    ) -> DomainResult<Self> {
        let herd_id = herd_id.into();
        if herd_id.trim().is_empty() || herd_id.len() > 128 {
            return Err(DomainError::invalid_value("herd_id"));
        }
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| DomainError::RuntimeFailure {
                operation: "runtime_init",
                retryable: false,
            })?;
        Ok(Self {
            port,
            runtime,
            herd_id,
            core_id: RwLock::new(None),
        })
    }

    /// Creates a production runtime port from a `HerdrConfig` using `HerdrClient`.
    pub fn from_config(config: HerdrConfig) -> DomainResult<Self> {
        let client: Arc<dyn HerdrPort> = Arc::new(HerdrClient::new(config));
        Self::new(client)
    }

    /// Returns the cached Core identity, if connected.
    pub fn core_id(&self) -> Option<String> {
        self.core_id.read().expect("core_id lock").clone()
    }

    fn block_on<F>(&self, future: F) -> F::Output
    where
        F: Future + Send,
        F::Output: Send,
    {
        if tokio::runtime::Handle::try_current().is_ok() {
            std::thread::scope(|scope| {
                scope
                    .spawn(|| self.runtime.block_on(future))
                    .join()
                    .expect("runtime worker thread panicked")
            })
        } else {
            self.runtime.block_on(future)
        }
    }

    fn ensure_core_id(&self, operation: &'static str) -> DomainResult<String> {
        if let Some(id) = self.core_id.read().expect("core_id lock").clone() {
            return Ok(id);
        }
        let capabilities = self
            .block_on(self.port.connect())
            .map_err(|err| map_herdr_error(operation, &err))?;
        let id = capabilities.core_id().to_owned();
        *self.core_id.write().expect("core_id lock") = Some(id.clone());
        Ok(id)
    }

    fn to_herdr_terminal(
        &self,
        operation: &'static str,
        terminal: &CoreTerminalRef,
    ) -> DomainResult<TerminalRef> {
        let core_id = self.ensure_core_id(operation)?;
        Ok(TerminalRef {
            core_id,
            machine_id: terminal.machine_id.clone(),
            terminal_id: terminal.terminal_id.clone(),
        })
    }
}

impl RuntimePort for HerdrCoreRuntimePort {
    fn spawn(&self, request: CoreSpawnRequest) -> DomainResult<CoreTerminalRef> {
        let ownership = RunOwnership {
            herd_id: self.herd_id.clone(),
            bot_id: request.labels.bot_id.to_string(),
            run_id: request.labels.run_id.to_string(),
            attempt: u32::from(request.labels.attempt),
            spawn_id: request.attempt_id.to_string(),
        };
        let labels = ownership
            .labels()
            .map_err(|err| map_herdr_error("spawn", &err))?;
        let mut spawn = SpawnRequest::root(request.argv, labels);
        spawn.cwd = Some(request.cwd);
        spawn.keep = false;

        let terminal = self
            .block_on(self.port.spawn(spawn))
            .map_err(|err| map_herdr_error("spawn", &err))?;
        *self.core_id.write().expect("core_id lock") = Some(terminal.core_id.clone());
        CoreTerminalRef::new(terminal.terminal_id, terminal.machine_id)
    }

    fn send(&self, terminal: &CoreTerminalRef, input: &str) -> DomainResult<()> {
        let herdr_terminal = self.to_herdr_terminal("send", terminal)?;
        let request = SendRequest {
            terminal: herdr_terminal,
            text: input.to_owned(),
            caller: Some("sheeps-core".into()),
            if_status: None,
        };
        self.block_on(self.port.send(request))
            .map(|_| ())
            .map_err(|err| map_herdr_error("send", &err))
    }

    fn observe(&self, terminal: &CoreTerminalRef) -> DomainResult<RuntimeObservation> {
        let herdr_terminal = self.to_herdr_terminal("observe", terminal)?;
        match self.block_on(self.port.get(&herdr_terminal)) {
            Ok(record) => Ok(observation_from_record(&record)),
            Err(err) if err.is_not_found() => Ok(RuntimeObservation::new(RuntimeStatus::Lost)),
            Err(err) => Err(map_herdr_error("observe", &err)),
        }
    }

    fn stop(&self, terminal: &CoreTerminalRef) -> DomainResult<()> {
        let herdr_terminal = self.to_herdr_terminal("stop", terminal)?;
        match self.block_on(
            self.port
                .cancel_tree(&herdr_terminal, CancelPolicy::default()),
        ) {
            Ok(_) => Ok(()),
            Err(err) if err.is_not_found() || matches!(err, HerdrError::Finished) => Ok(()),
            Err(err) => Err(map_herdr_error("stop", &err)),
        }
    }
}

fn observation_from_record(record: &TerminalRecord) -> RuntimeObservation {
    if record.state == TerminalState::Finished {
        return match record.exit_code {
            Some(code) => RuntimeObservation::new(RuntimeStatus::Exited { code }),
            None => RuntimeObservation::new(RuntimeStatus::Lost),
        };
    }
    if record.state != TerminalState::Live {
        return RuntimeObservation::new(RuntimeStatus::Lost);
    }
    let status = match record.status.as_ref() {
        Some(program_status) => match program_status.state {
            TerminalStatus::Working => RuntimeStatus::Working,
            TerminalStatus::Done => RuntimeStatus::Done,
            TerminalStatus::Idle | TerminalStatus::Unknown => RuntimeStatus::Idle,
            TerminalStatus::Error => RuntimeStatus::Error,
            TerminalStatus::Blocked => {
                let reason = match program_status.kind {
                    Some(BlockedKind::Question) => BlockedReason::Question,
                    Some(BlockedKind::Auth | BlockedKind::Permission) => BlockedReason::Auth,
                    Some(BlockedKind::Unknown) | None => BlockedReason::Unknown,
                };
                RuntimeStatus::Blocked(reason)
            }
        },
        None => RuntimeStatus::Idle,
    };
    RuntimeObservation::new(status)
}

fn map_herdr_error(operation: &'static str, error: &HerdrError) -> DomainError {
    match error {
        HerdrError::InvalidParams(_) => DomainError::invalid_value(operation),
        HerdrError::UnknownTerminal(terminal) => DomainError::NotFound {
            entity: "terminal",
            id: terminal.terminal_id.clone(),
        },
        HerdrError::Transport(_)
        | HerdrError::Unavailable(_)
        | HerdrError::Timeout { .. }
        | HerdrError::AmbiguousOperation { .. }
        | HerdrError::ReconcileRequired(_) => DomainError::RuntimeFailure {
            operation,
            retryable: true,
        },
        _ => DomainError::RuntimeFailure {
            operation,
            retryable: false,
        },
    }
}
