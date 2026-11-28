//! Synchronous port for running terminals.
//!
//! Subscriptions, cursors, snapshots and reconnection belong to the adapter. The core
//! receives only typed observations and never interprets the terminal screen.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::error::{DomainError, DomainResult};
use crate::ids::{AttemptId, BotId, RunId};
use crate::model::{IdempotencyKey, approval::ActionPayload};

/// Opaque reference to a terminal created by the runtime.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TerminalRef {
    /// ID returned by the runtime; Sheeps never invents it.
    pub terminal_id: String,
    /// Optional machine for remote runtimes.
    pub machine_id: Option<String>,
}

impl TerminalRef {
    /// Validates and creates a terminal reference.
    pub fn new(terminal_id: impl Into<String>, machine_id: Option<String>) -> DomainResult<Self> {
        let terminal_id = terminal_id.into();
        validate_runtime_id("terminal_id", &terminal_id)?;
        if let Some(machine) = &machine_id {
            validate_runtime_id("machine_id", machine)?;
        }
        Ok(Self {
            terminal_id,
            machine_id,
        })
    }
}

/// Fixed traceability labels; there is no free-form label map.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeLabels {
    /// Fixed marker that identifies Sheeps terminals.
    pub sheeps: bool,
    /// Owning bot of the run.
    pub bot_id: BotId,
    /// Run in execution.
    pub run_id: RunId,
    /// Attempt number (always 1 in the MVP).
    pub attempt: u8,
}

/// Terminal creation request, without secrets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpawnRequest {
    /// Run that owns the terminal.
    pub run_id: RunId,
    /// Owning attempt of the terminal.
    pub attempt_id: AttemptId,
    /// Owning bot of the run.
    pub bot_id: BotId,
    /// Provider command and arguments.
    pub argv: Vec<String>,
    /// Working directory already resolved by the coordinator.
    pub cwd: PathBuf,
    /// Run idempotency key.
    pub idempotency_key: IdempotencyKey,
    /// Fixed traceability labels.
    pub labels: RuntimeLabels,
}

impl SpawnRequest {
    /// Validates and creates a spawn request.
    pub fn new(
        run_id: RunId,
        attempt_id: AttemptId,
        bot_id: BotId,
        argv: Vec<String>,
        cwd: PathBuf,
        idempotency_key: IdempotencyKey,
    ) -> DomainResult<Self> {
        if argv.is_empty() || argv.first().is_some_and(String::is_empty) {
            return Err(DomainError::invalid_value("argv"));
        }
        if argv.iter().any(|arg| arg.contains('\0')) {
            return Err(DomainError::invalid_value("argv"));
        }
        if cwd.as_os_str().is_empty() {
            return Err(DomainError::invalid_value("cwd"));
        }
        Ok(Self {
            run_id,
            attempt_id,
            bot_id,
            argv,
            cwd,
            labels: RuntimeLabels {
                sheeps: true,
                bot_id,
                run_id,
                attempt: 1,
            },
            idempotency_key,
        })
    }
}

/// Structured classification of a runtime block.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "data")]
pub enum BlockedReason {
    /// Action emitted by a structured Sheeps tool.
    StructuredAction(ActionPayload),
    /// Question that requires a human answer.
    Question,
    /// Provider authentication or permission.
    Auth,
    /// Block that could not be classified.
    Unknown,
}

/// State observed in the runtime. `Done`, `Idle` and exit zero are not success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "status", content = "data")]
pub enum RuntimeStatus {
    /// Provider working.
    Working,
    /// Result ready for inspection.
    Done,
    /// Idle terminal; does not imply completion.
    Idle,
    /// Process ended with the reported code.
    Exited { code: i32 },
    /// Provider blocked; the classification determines the handling.
    Blocked(BlockedReason),
    /// Structured runtime/provider error.
    Error,
    /// Runtime or observation disappeared.
    Lost,
}

/// Point-in-time typed observation of a terminal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeObservation {
    /// Observed status.
    pub status: RuntimeStatus,
}

impl RuntimeObservation {
    /// Creates an observation.
    pub const fn new(status: RuntimeStatus) -> Self {
        Self { status }
    }
}

/// Runs terminals and returns sanitized observations.
pub trait RuntimePort {
    /// Creates a terminal.
    fn spawn(&self, request: SpawnRequest) -> DomainResult<TerminalRef>;
    /// Sends input to the terminal. The content must never become a core event/log.
    fn send(&self, terminal: &TerminalRef, input: &str) -> DomainResult<()>;
    /// Reads the terminal's current state.
    fn observe(&self, terminal: &TerminalRef) -> DomainResult<RuntimeObservation>;
    /// Requests a stop of the terminal tree.
    fn stop(&self, terminal: &TerminalRef) -> DomainResult<()>;
}

fn validate_runtime_id(field: &'static str, value: &str) -> DomainResult<()> {
    if value.is_empty() || value.len() > 256 || value.chars().any(char::is_control) {
        return Err(DomainError::invalid_value(field));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::BotId;
    use crate::model::IdempotencyKey;
    use ulid::Ulid;

    #[test]
    fn spawn_uses_fixed_labels_and_rejects_empty_command() {
        let run = RunId::from_ulid(Ulid::from_parts(1, 1));
        let bot = BotId::from_ulid(Ulid::from_parts(1, 2));
        let attempt = AttemptId::from_ulid(Ulid::from_parts(1, 3));
        let request = SpawnRequest::new(
            run,
            attempt,
            bot,
            vec!["provider".into(), "--model".into(), "small".into()],
            PathBuf::from("/workspace"),
            IdempotencyKey::new("run-1").unwrap(),
        )
        .unwrap();
        assert!(request.labels.sheeps);
        assert_eq!(request.labels.run_id, run);
        assert_eq!(request.labels.attempt, 1);
        assert!(
            SpawnRequest::new(
                run,
                attempt,
                bot,
                vec![],
                PathBuf::from("/workspace"),
                IdempotencyKey::new("run-1").unwrap(),
            )
            .is_err()
        );
    }

    #[test]
    fn terminal_rejects_empty_id() {
        assert!(TerminalRef::new("", None).is_err());
        assert!(TerminalRef::new("term\n1", None).is_err());
    }
}
