//! Typed errors of the Herdr adapter.
//!
//! Classification uses `data.kind` from JSON-RPC, never the text of `message`.
//! Terminal content, argv and environment are not included in errors.

use thiserror::Error;

/// Errors of the `herdr-core` adapter.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum HerdrError {
    /// The runtime or an optional capability is not available.
    #[error("herdr-core unavailable: {0}")]
    Unavailable(String),

    /// Transport failure, EOF or the `hc connect` subprocess.
    #[error("herdr-core transport failure: {0}")]
    Transport(String),

    /// Local timeout. The Core may have executed the operation.
    #[error("timeout in {method} (request {request_id}); result is ambiguous")]
    Timeout {
        /// JSON-RPC method.
        method: String,
        /// JSON-RPC request ID.
        request_id: u64,
    },

    /// A non-idempotent operation had an uncertain result.
    #[error("ambiguous result in {method} (request {request_id}); reconcile before retrying")]
    AmbiguousOperation {
        /// JSON-RPC method.
        method: String,
        /// JSON-RPC request ID.
        request_id: u64,
    },

    /// The connection needs a new authoritative read before operating.
    #[error("reconciliation required: {0}")]
    ReconcileRequired(String),

    /// Incompatible protocol generation.
    #[error("protocol generation {found} not supported; expected {expected}")]
    UnsupportedProtocolGeneration {
        /// Generation advertised by the Core.
        found: u32,
        /// Generation supported by the client.
        expected: u32,
    },

    /// Core version below the minimum supported.
    #[error("core version {found} not supported; minimum {minimum}")]
    UnsupportedCoreVersion {
        /// Version advertised by the Core.
        found: String,
        /// Minimum supported version.
        minimum: String,
    },

    /// Version above the tested matrix in strict mode.
    #[error("core version {found} not tested yet (tested: {tested})")]
    UntestedCoreVersion {
        /// Version advertised by the Core.
        found: String,
        /// Highest validated version.
        tested: String,
    },

    /// Required method missing from `hello`.
    #[error("required capability missing: {0}")]
    MissingCapability(String),

    /// JSON-RPC error preserving stable metadata.
    #[error("JSON-RPC error {kind} (code {code}, request {request_id}): {message}")]
    Rpc {
        /// JSON-RPC code.
        code: i64,
        /// Stable `data.kind`, when present.
        kind: String,
        /// Core message; does not contain terminal output.
        message: String,
        /// Core hint, when present.
        hint: Option<String>,
        /// Request ID.
        request_id: u64,
    },

    /// Terminal not found.
    #[error("unknown terminal: {0}")]
    UnknownTerminal(crate::model::TerminalRef),

    /// Permanent machine unknown or without a current alias.
    #[error("unknown machine: {0}")]
    MachineUnknown(String),

    /// Invalid local parameters.
    #[error("invalid parameters: {0}")]
    InvalidParams(String),

    /// Conflict of labels, turn or identity.
    #[error("conflito: {0}")]
    Conflict(String),

    /// The terminal is blocked by the program.
    #[error("terminal blocked: {0}")]
    Blocked(String),

    /// The observed state does not match the expected one.
    #[error("status does not match the expected one: {0}")]
    StatusMismatch(String),

    /// Duplicate terminal name in the Core.
    #[error("terminal name is already in use")]
    NameTaken,

    /// The spawn could not start the program.
    #[error("spawn failed: {0}")]
    SpawnFailed(String),

    /// The initial spawn is pending and must not be repeated.
    #[error("spawn pending; reconcile or cancel explicitly")]
    SpawnPending(crate::model::TerminalRef),

    /// The terminal has already ended.
    #[error("terminal has already ended")]
    Finished,

    /// Operation requires framed mode, outside the MVP plain client.
    #[error("operation requires framed mode: {0}")]
    NeedsFramed(String),

    /// Interactive attach requires a TTY.
    #[error("interactive attach requires a TTY")]
    RequiresTty,

    /// Cancellation did not observe the end of the whole tree.
    #[error("incomplete cancellation: {0}")]
    CleanupIncomplete(String),

    /// Internal adapter error.
    #[error("internal adapter error: {0}")]
    Internal(String),
}

impl HerdrError {
    /// Stable identifier for logs and CLI.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Unavailable(_) => "unavailable",
            Self::Transport(_) => "transport",
            Self::Timeout { .. } => "timeout",
            Self::AmbiguousOperation { .. } => "ambiguous",
            Self::ReconcileRequired(_) => "reconcile_required",
            Self::UnsupportedProtocolGeneration { .. } => "unsupported_generation",
            Self::UnsupportedCoreVersion { .. } => "unsupported_version",
            Self::UntestedCoreVersion { .. } => "untested_version",
            Self::MissingCapability(_) => "missing_capability",
            Self::Rpc { .. } => "rpc_error",
            Self::UnknownTerminal(_) => "not_found",
            Self::MachineUnknown(_) => "machine_unknown",
            Self::InvalidParams(_) => "invalid_params",
            Self::Conflict(_) => "conflict",
            Self::Blocked(_) => "blocked",
            Self::StatusMismatch(_) => "status_mismatch",
            Self::NameTaken => "name_taken",
            Self::SpawnFailed(_) => "spawn_failed",
            Self::SpawnPending(_) => "spawn_pending",
            Self::Finished => "finished",
            Self::NeedsFramed(_) => "needs_framed",
            Self::RequiresTty => "requires_tty",
            Self::CleanupIncomplete(_) => "cleanup_incomplete",
            Self::Internal(_) => "internal",
        }
    }

    /// JSON-RPC ID, when available.
    pub fn request_id(&self) -> Option<u64> {
        match self {
            Self::Timeout { request_id, .. }
            | Self::AmbiguousOperation { request_id, .. }
            | Self::Rpc { request_id, .. } => Some(*request_id),
            _ => None,
        }
    }

    /// Whether the operation must be reconciled before any retry.
    pub fn requires_reconciliation(&self) -> bool {
        matches!(
            self,
            Self::Timeout { .. }
                | Self::AmbiguousOperation { .. }
                | Self::ReconcileRequired(_)
                | Self::SpawnPending(_)
        )
    }

    /// Whether the error represents a missing terminal after a binding already confirmed.
    pub fn is_not_found(&self) -> bool {
        matches!(self, Self::UnknownTerminal(_)) || self.rpc_kind() == Some("not_found")
    }

    pub(crate) fn rpc_kind(&self) -> Option<&str> {
        match self {
            Self::Rpc { kind, .. } => Some(kind),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_timeout_as_ambiguous() {
        let err = HerdrError::Timeout {
            method: "terminal.send".into(),
            request_id: 9,
        };
        assert!(err.requires_reconciliation());
        assert_eq!(err.request_id(), Some(9));
        assert_eq!(err.kind(), "timeout");
    }

    #[test]
    fn does_not_confuse_message_with_kind() {
        let err = HerdrError::Rpc {
            code: -32000,
            kind: "not_found".into(),
            message: "texto livre".into(),
            hint: None,
            request_id: 2,
        };
        assert!(err.is_not_found());
    }
}
