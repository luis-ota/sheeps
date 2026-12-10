//! Stable server-edge errors.
//!
//! The public code (`E_*`) is the contract; the message is short and never
//! contains a secret, payload body, internal path or database detail. The same
//! list feeds HTTP, logs and audit (docs/architecture/automation-server.md
//! §15.2).

use thiserror::Error;

/// Edge, queue or autonomy runtime error.
#[derive(Debug, Error)]
pub enum ServerError {
    /// Malformed request or request outside the contract.
    #[error("invalid request")]
    BadRequest(&'static str),

    /// HMAC signature missing, invalid or outside the window.
    #[error("invalid signature")]
    Signature(&'static str),

    /// Token missing, unknown, expired or revoked.
    #[error("invalid token")]
    TokenInvalid,

    /// Token without the required scope.
    #[error("scope not granted")]
    ScopeDenied,

    /// Body/route workspace is not the token's workspace.
    #[error("workspace mismatch")]
    WorkspaceMismatch,

    /// Unknown resource; no existence oracle.
    #[error("resource not found")]
    NotFound(&'static str),

    /// Hook paused, archived or event not allowed.
    #[error("hook disabled")]
    HookDisabled,

    /// Body above the contract limit.
    #[error("payload too large")]
    PayloadTooLarge,

    /// Media other than `application/json`.
    #[error("unsupported media type")]
    UnsupportedMediaType,

    /// Same idempotency key with a different body.
    #[error("idempotency conflict")]
    IdempotencyConflict,

    /// Same key still committing.
    #[error("request in flight")]
    InFlight,

    /// Gate pending or expired.
    #[error("approval required")]
    ApprovalRequired,

    /// Gate already decided; the first decision wins.
    #[error("approval already decided")]
    ApprovalDecided,

    /// Gate expired; replay does not resurrect it.
    #[error("approval expired")]
    ApprovalExpired,

    /// An earlier pending/denied decision blocks this one.
    #[error("approval order blocked")]
    ApprovalOrderBlocked,

    /// Only the local human surface decides a gate.
    #[error("approval is human-only")]
    ApprovalHumanOnly,

    /// Work item already belongs to another lease.
    #[error("work item already claimed")]
    Claimed,

    /// Fencing token or epoch does not match.
    #[error("fence denied")]
    FenceDenied,

    /// Queue, run or gate deadline expired.
    #[error("deadline expired")]
    Deadline,

    /// Store, scheduler or runtime unavailable.
    #[error("dependency unavailable")]
    Unavailable,

    /// Runtime refused the invocation.
    #[error("runtime refused the invocation")]
    Runtime(&'static str),

    /// Shell execution is forbidden; the server only speaks typed argv.
    #[error("shell forbidden")]
    ShellForbidden,

    /// Operation forbidden by policy (no autonomy to approve).
    #[error("operation denied by policy")]
    PolicyDenied,

    /// State conflict (invalid transition, terminal item).
    #[error("state conflict")]
    Conflict(&'static str),

    /// Method not allowed on the route.
    #[error("method not allowed")]
    MethodNotAllowed,

    /// SSE or event cursor is behind retention.
    #[error("cursor expired")]
    CursorExpired,

    /// Internal failure with no public detail.
    #[error("internal error")]
    Internal,

    /// SQLite failure during the operation.
    #[error("persistence error")]
    Store(#[from] rusqlite::Error),

    /// Invalid JSON or depth limit exceeded.
    #[error("invalid json")]
    Json(#[from] serde_json::Error),

    /// I/O failure on the connection.
    #[error("I/O error")]
    Io(#[from] std::io::Error),
}

impl ServerError {
    /// Stable public code (product and audit).
    pub fn code(&self) -> &'static str {
        match self {
            Self::BadRequest(_) | Self::Json(_) => "E_BAD_REQUEST",
            Self::Signature(_) => "E_SIGNATURE",
            Self::TokenInvalid => "E_TOKEN_INVALID",
            Self::ScopeDenied | Self::PolicyDenied => "E_SCOPE",
            Self::WorkspaceMismatch => "E_WORKSPACE",
            Self::NotFound(_) => "E_NOT_FOUND",
            Self::HookDisabled => "E_HOOK_DISABLED",
            Self::PayloadTooLarge => "E_PAYLOAD_TOO_LARGE",
            Self::UnsupportedMediaType => "E_UNSUPPORTED_MEDIA_TYPE",
            Self::IdempotencyConflict => "E_IDEMPOTENCY_CONFLICT",
            Self::InFlight => "E_IN_FLIGHT",
            Self::ApprovalRequired => "E_APPROVAL_REQUIRED",
            Self::ApprovalDecided => "E_APPROVAL_DECIDED",
            Self::ApprovalExpired => "E_APPROVAL_EXPIRED",
            Self::ApprovalOrderBlocked => "E_APPROVAL_ORDER_BLOCKED",
            Self::ApprovalHumanOnly => "E_APPROVAL_HUMAN_ONLY",
            Self::Claimed => "E_CLAIMED",
            Self::FenceDenied => "E_FENCE",
            Self::Deadline => "E_DEADLINE",
            Self::Unavailable | Self::Runtime(_) => "E_UNAVAILABLE",
            Self::ShellForbidden => "E_SHELL_FORBIDDEN",
            Self::Conflict(_) => "E_CONFLICT",
            Self::CursorExpired => "E_CURSOR_EXPIRED",
            Self::MethodNotAllowed => "E_BAD_REQUEST",
            Self::Internal | Self::Store(_) | Self::Io(_) => "E_INTERNAL",
        }
    }

    /// Corresponding HTTP status.
    pub fn http_status(&self) -> u16 {
        match self {
            Self::BadRequest(_) | Self::Json(_) => 400,
            Self::Signature(_) | Self::TokenInvalid => 401,
            Self::ScopeDenied
            | Self::PolicyDenied
            | Self::WorkspaceMismatch
            | Self::HookDisabled
            | Self::ApprovalHumanOnly => 403,
            Self::NotFound(_) => 404,
            Self::PayloadTooLarge => 413,
            Self::UnsupportedMediaType => 415,
            Self::IdempotencyConflict
            | Self::InFlight
            | Self::ApprovalDecided
            | Self::ApprovalExpired
            | Self::ApprovalOrderBlocked
            | Self::Claimed
            | Self::FenceDenied
            | Self::Deadline
            | Self::Conflict(_) => 409,
            Self::CursorExpired => 410,
            Self::MethodNotAllowed => 405,
            Self::ApprovalRequired => 202,
            Self::Unavailable | Self::Runtime(_) => 503,
            Self::ShellForbidden => 403,
            Self::Internal | Self::Store(_) | Self::Io(_) => 500,
        }
    }

    /// Whether the client may repeat the request with the same payload.
    pub fn retryable(&self) -> bool {
        matches!(
            self,
            Self::InFlight
                | Self::Claimed
                | Self::ApprovalOrderBlocked
                | Self::Deadline
                | Self::Unavailable
                | Self::Runtime(_)
        )
    }

    /// The public message never includes the internal security reason.
    pub fn public_message(&self) -> &'static str {
        match self {
            Self::Signature(_) => "signature rejected",
            Self::BadRequest(reason) => reason,
            Self::IdempotencyConflict => "same key, different request",
            Self::Claimed => "work item is owned by another lease",
            Self::FenceDenied => "stale lease cannot commit",
            Self::ApprovalHumanOnly => "approval requires a local human session",
            Self::ShellForbidden => "shell execution is not available",
            Self::NotFound(_) => "not found",
            Self::CursorExpired => "cursor expired",
            _ => self.code(),
        }
    }

    /// Builds a payload error with a short, stable reason.
    pub const fn bad(reason: &'static str) -> Self {
        Self::BadRequest(reason)
    }
}

/// Standard edge result.
pub type ServerResult<T> = Result<T, ServerError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_map_to_stable_codes_and_statuses() {
        assert_eq!(ServerError::Signature("stale").code(), "E_SIGNATURE");
        assert_eq!(ServerError::Signature("stale").http_status(), 401);
        assert_eq!(
            ServerError::ApprovalRequired.http_status(),
            202,
            "an open gate is not a denial"
        );
        assert_eq!(ServerError::Claimed.http_status(), 409);
        assert_eq!(ServerError::ShellForbidden.http_status(), 403);
    }

    #[test]
    fn public_message_does_not_leak_signature_reason() {
        let error = ServerError::Signature("key_unknown");
        assert!(!error.public_message().contains("key_unknown"));
        assert!(!error.to_string().contains("key_unknown"));
    }
}
