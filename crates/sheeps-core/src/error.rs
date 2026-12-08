//! Typed domain errors, stable and safe for logs.

use std::fmt;

use thiserror::Error;

use crate::ids::ApprovalId;
use crate::policy::{Action, PolicyVersion};

/// Domain error. No variant embeds prompts, payloads, secrets or
/// raw messages from adapters.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DomainError {
    /// Value received outside the contract; only the field name is recorded.
    #[error("invalid value for field {field}")]
    InvalidValue { field: &'static str },

    /// Forbidden transition in the state machine.
    #[error("invalid transition for {entity}: {from} -> {to}")]
    InvalidTransition {
        entity: &'static str,
        from: String,
        to: String,
    },

    /// Persisted entity not found.
    #[error("{entity} not found: {id}")]
    NotFound { entity: &'static str, id: String },

    /// Concurrency or idempotency conflict.
    #[error("domain conflict: {0}")]
    Conflict(ConflictCode),

    /// The policy denies the action.
    #[error("policy {policy_version} denies the action {action}")]
    PolicyDenied {
        action: Action,
        policy_version: PolicyVersion,
    },

    /// The action can only happen with human approval.
    #[error("human approval required for {action}")]
    ApprovalRequired { action: Action },

    /// The approval is no longer within its deadline.
    #[error("approval expired: {approval_id}")]
    ApprovalExpired { approval_id: ApprovalId },

    /// The payload hash does not match the approved one.
    #[error("payload differs from the approval: {approval_id}")]
    ApprovalPayloadMismatch { approval_id: ApprovalId },

    /// A bot can never decide an approval.
    #[error("only a human can decide approvals")]
    NotHumanApprover,

    /// Sanitized runtime failure.
    #[error("runtime failure in operation {operation}")]
    RuntimeFailure {
        operation: &'static str,
        retryable: bool,
    },

    /// Sanitized persistence failure.
    #[error("store failure in operation {operation}")]
    StoreFailure {
        operation: &'static str,
        retryable: bool,
    },

    /// The ID generator could not produce an identity.
    #[error("ID generation failed")]
    IdGenerationFailed,

    /// Violated internal invariant; the message is always static and safe.
    #[error("invariant violated: {0}")]
    InvariantViolated(&'static str),
}

/// Stable conflict codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum ConflictCode {
    /// The bot already has an active run.
    #[error("bot busy")]
    BotBusy,
    /// The bot has been archived and cannot accept new runs.
    #[error("bot archived")]
    BotArchived,
    /// The same idempotency key was used with a different spec.
    #[error("idempotency key with a different spec")]
    IdempotencyMismatch,
    /// A schedule occurrence would overlap another one.
    #[error("schedule overlap")]
    ScheduleOverlap,
    /// The approval has already received a decision.
    #[error("approval already decided")]
    ApprovalAlreadyDecided,
}

/// Standard domain result.
pub type DomainResult<T> = Result<T, DomainError>;

impl DomainError {
    /// Creates an invalid-value error without including the received value.
    pub const fn invalid_value(field: &'static str) -> Self {
        Self::InvalidValue { field }
    }

    /// Creates an invalid-transition error.
    pub fn invalid_transition(
        entity: &'static str,
        from: impl fmt::Debug,
        to: impl fmt::Debug,
    ) -> Self {
        Self::InvalidTransition {
            entity,
            from: format!("{from:?}"),
            to: format!("{to:?}"),
        }
    }

    /// Creates a not-found entity error.
    pub fn not_found(entity: &'static str, id: impl fmt::Display) -> Self {
        Self::NotFound {
            entity,
            id: id.to_string(),
        }
    }

    /// Creates an invariant error with a safe static explanation.
    pub const fn invariant(message: &'static str) -> Self {
        Self::InvariantViolated(message)
    }

    /// Stable code for integration and telemetry.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::InvalidValue { .. } => "invalid_value",
            Self::InvalidTransition { .. } => "invalid_transition",
            Self::NotFound { .. } => "not_found",
            Self::Conflict(_) => "conflict",
            Self::PolicyDenied { .. } => "policy_denied",
            Self::ApprovalRequired { .. } => "approval_required",
            Self::ApprovalExpired { .. } => "approval_expired",
            Self::ApprovalPayloadMismatch { .. } => "approval_payload_mismatch",
            Self::NotHumanApprover => "not_human_approver",
            Self::RuntimeFailure { .. } => "runtime_failure",
            Self::StoreFailure { .. } => "store_failure",
            Self::IdGenerationFailed => "id_generation_failed",
            Self::InvariantViolated(_) => "invariant_violated",
        }
    }

    /// Whether retrying the same operation is safe.
    pub const fn retryable(&self) -> bool {
        match self {
            Self::RuntimeFailure { retryable, .. } | Self::StoreFailure { retryable, .. } => {
                *retryable
            }
            Self::Conflict(ConflictCode::BotBusy | ConflictCode::ScheduleOverlap) => true,
            _ => false,
        }
    }

    /// Short, safe guidance for operators/CLI.
    pub const fn hint(&self) -> &'static str {
        match self {
            Self::InvalidValue { .. } => "fix the indicated field",
            Self::InvalidTransition { .. } => "reload the aggregate before continuing",
            Self::NotFound { .. } => "check the identifier provided",
            Self::Conflict(ConflictCode::BotBusy) => "wait for the active run to finish",
            Self::Conflict(ConflictCode::BotArchived) => "archived bots cannot start new runs",
            Self::Conflict(ConflictCode::IdempotencyMismatch) => "use another key for another spec",
            Self::Conflict(ConflictCode::ScheduleOverlap) => "wait for the previous occurrence",
            Self::Conflict(ConflictCode::ApprovalAlreadyDecided) => "check the recorded decision",
            Self::PolicyDenied { .. } => "do not try to bypass the policy",
            Self::ApprovalRequired { .. } => "request human approval",
            Self::ApprovalExpired { .. } => "create a new approval",
            Self::ApprovalPayloadMismatch { .. } => "create an approval for the new payload",
            Self::NotHumanApprover => "authenticate a human approver",
            Self::RuntimeFailure { retryable, .. } => {
                if *retryable {
                    "reconcile before retrying"
                } else {
                    "check the runtime adapter"
                }
            }
            Self::StoreFailure { retryable, .. } => {
                if *retryable {
                    "retry the transaction after reconciling"
                } else {
                    "check the store's integrity"
                }
            }
            Self::IdGenerationFailed => "check the ID generator",
            Self::InvariantViolated(_) => "record the incident without exposing run data",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::BotId;
    use crate::policy::Fence;

    #[test]
    fn errors_do_not_include_received_value() {
        let error = DomainError::invalid_value("task");
        let rendered = format!("{error:?} {error}");
        assert!(!rendered.contains("sensitive-prompt"));
        assert_eq!(error.code(), "invalid_value");
    }

    #[test]
    fn encoding_and_orientation_are_stable() {
        let error = DomainError::PolicyDenied {
            action: Action::Deploy,
            policy_version: PolicyVersion::new(3),
        };
        assert_eq!(error.code(), "policy_denied");
        assert!(!error.retryable());
        assert_eq!(error.hint(), "do not try to bypass the policy");
        assert!(!format!("{error}").contains("Deploy {"));
    }

    #[test]
    fn conflicts_know_when_they_can_be_retried() {
        assert!(DomainError::Conflict(ConflictCode::BotBusy).retryable());
        assert!(!DomainError::Conflict(ConflictCode::BotArchived).retryable());
        assert!(!DomainError::Conflict(ConflictCode::IdempotencyMismatch).retryable());
        assert_eq!(
            DomainError::Conflict(ConflictCode::BotArchived).to_string(),
            "domain conflict: bot archived"
        );
        assert_eq!(
            DomainError::Conflict(ConflictCode::BotArchived).hint(),
            "archived bots cannot start new runs"
        );
        assert!(
            DomainError::StoreFailure {
                operation: "commit",
                retryable: true,
            }
            .retryable()
        );
    }

    #[test]
    fn fence_is_compilable_in_the_import_test() {
        assert_eq!(Fence::Read.as_str(), "read");
        assert_ne!(
            BotId::from_ulid(ulid::Ulid::nil()),
            BotId::from_ulid(ulid::Ulid::from_parts(0, 1))
        );
    }
}
