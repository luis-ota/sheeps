//! Stable, safe errors for the browser tool family.
//!
//! Errors never embed page text, credentials, cookies, file paths, or raw
//! adapter messages. The `code` is part of the public contract used by the
//! gateway, the audit trail, and the bot-facing bridge.

use thiserror::Error;

/// Result of a `browser.*` operation.
pub type BrowserResult<T> = Result<T, BrowserError>;

/// Failure of a `browser.*` operation.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum BrowserError {
    /// The tool is absent from the effective grant or does not exist.
    #[error("browser tool is not available")]
    UnknownTool,

    /// The tab handle belongs to another bot, run, or workspace.
    #[error("tab handle is outside the caller scope")]
    Scope,

    /// The Browse relay or its browser is unavailable.
    #[error("browser is offline")]
    BrowserOffline,

    /// The tab existed but is no longer available.
    #[error("browser tab is gone")]
    TabGone,

    /// The origin is outside the grant, allowlist, or network policy.
    #[error("origin denied: {0}")]
    DeniedOrigin(String),

    /// The URL is not a valid, canonically safe origin.
    #[error("invalid origin: {0}")]
    InvalidOrigin(&'static str),

    /// The supplied approval is no longer valid.
    #[error("approval expired")]
    ApprovalExpired,

    /// The approval does not match the exact operation.
    #[error("approval does not match the operation")]
    ApprovalMismatch,

    /// The page changed after the approval or before the action.
    #[error("operation conflicts with the current page state")]
    Conflict,

    /// The profile refuses write actions.
    #[error("read-only browser profile refuses this action")]
    ReadOnly,

    /// The profile is not bound to this bot and workspace.
    #[error("browser profile is not bound to this bot and workspace")]
    ProfileDenied,

    /// The profile data class exceeds the provider clearance.
    #[error("profile data class exceeds the provider clearance")]
    DataClearance,

    /// A credential or one-time code appeared in a typed payload.
    #[error("credential material is not accepted in a browser payload")]
    CredentialInPayload,

    /// A URL derived from an authenticated browser read cannot be reused as
    /// public egress inside the same run.
    #[error("a URL derived from an authenticated session is tainted")]
    TaintedUrl,

    /// No explicit, human-approved session grant covers this browser use.
    #[error("no explicit browser session grant is active for this call")]
    SessionGrantRequired,

    /// Text-entry primitives are reserved for the human handoff surface.
    #[error("text entry must be completed by a human in browser.handoff")]
    HumanInputRequired,

    /// A configured browser quota would be exceeded.
    #[error("browser quota exceeded: {0}")]
    Quota(&'static str),

    /// A per-minute rate limit would be exceeded.
    #[error("browser rate limit exceeded: {0}")]
    RateLimit(&'static str),

    /// Browse is older than the minimum tested version.
    #[error("browse version {found} is not supported (minimum {minimum})")]
    UnsupportedVersion {
        /// Version reported by Browse.
        found: String,
        /// Minimum supported version.
        minimum: String,
    },

    /// Browse reports a client generation the gateway cannot drive.
    #[error("browse reports a legacy client")]
    LegacyClient,

    /// An adapter capability is missing or disabled.
    #[error("browser capability unavailable: {0}")]
    Unavailable(&'static str),

    /// The adapter failed in a sanitized way.
    #[error("browser adapter failed during {operation}")]
    AdapterFailure {
        /// Stable operation name.
        operation: &'static str,
        /// Whether a read-only retry is safe.
        retryable: bool,
    },

    /// A mutating operation has an unknown outcome.
    #[error("ambiguous browser result for {0}; reconcile before retrying")]
    AmbiguousResult(&'static str),

    /// The human handoff did not complete in time.
    #[error("browser handoff timed out")]
    HandoffTimeout,

    /// The request shape is invalid for the tool.
    #[error("invalid browser request: {0}")]
    InvalidRequest(&'static str),

    /// The artifact is missing, too large, or outside the run.
    #[error("artifact denied: {0}")]
    ArtifactDenied(&'static str),

    /// The operation is recognized but not supported by this backend.
    #[error("browser operation unsupported: {0}")]
    Unsupported(&'static str),

    /// The tab state forbids this tool (`blocked_human` or `unknown`).
    #[error("session is {0}; this tool is blocked")]
    SessionBlocked(&'static str),

    /// The single Browse channel is held by another long call.
    #[error("browser channel is busy")]
    Busy,

    /// A transport or process deadline elapsed.
    #[error("browser deadline elapsed during {0}")]
    Timeout(&'static str),

    /// An internal invariant failed.
    #[error("internal browser invariant violated: {0}")]
    Internal(&'static str),
}

impl BrowserError {
    /// Stable code for `browser.*` responses and audit events.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::UnknownTool => "E_UNKNOWN_TOOL",
            Self::Scope => "E_SCOPE",
            Self::BrowserOffline => "E_BROWSER_OFFLINE",
            Self::TabGone => "E_TAB_GONE",
            Self::DeniedOrigin(_) => "E_ORIGIN_DENIED",
            Self::InvalidOrigin(_) => "E_INVALID_ORIGIN",
            Self::ApprovalExpired => "E_APPROVAL_EXPIRED",
            Self::ApprovalMismatch => "E_APPROVAL_MISMATCH",
            Self::Conflict => "E_CONFLICT",
            Self::ReadOnly => "E_READ_ONLY",
            Self::ProfileDenied => "E_PROFILE",
            Self::DataClearance => "E_DATA_CLASS",
            Self::CredentialInPayload => "E_CREDENTIAL_IN_PAYLOAD",
            Self::TaintedUrl => "E_TAINTED_URL",
            Self::SessionGrantRequired => "E_SESSION_GRANT",
            Self::HumanInputRequired => "E_HUMAN_INPUT_REQUIRED",
            Self::Quota(_) => "E_QUOTA",
            Self::RateLimit(_) => "E_RATE_LIMIT",
            Self::UnsupportedVersion { .. } => "E_UNSUPPORTED_VERSION",
            Self::LegacyClient => "E_LEGACY_CLIENT",
            Self::Unavailable(_) => "E_UNAVAILABLE",
            Self::AdapterFailure { .. } => "E_ADAPTER",
            Self::AmbiguousResult(_) => "E_UNKNOWN_RESULT",
            Self::HandoffTimeout => "E_HANDOFF_TIMEOUT",
            Self::InvalidRequest(_) => "E_INVALID_REQUEST",
            Self::ArtifactDenied(_) => "E_ARTIFACT",
            Self::Unsupported(_) => "E_UNSUPPORTED",
            Self::SessionBlocked(_) => "E_SESSION_BLOCKED",
            Self::Busy => "E_BUSY",
            Self::Timeout(_) => "E_TIMEOUT",
            Self::Internal(_) => "E_INTERNAL",
        }
    }

    /// Whether the caller may retry the exact operation without reconciling.
    pub const fn retryable(&self) -> bool {
        match self {
            Self::AdapterFailure { retryable, .. } => *retryable,
            Self::BrowserOffline | Self::RateLimit(_) | Self::Busy => true,
            _ => false,
        }
    }

    /// Whether a mutating operation must be reconciled before any retry.
    pub const fn requires_reconciliation(&self) -> bool {
        matches!(self, Self::AmbiguousResult(_) | Self::HandoffTimeout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_stable_and_prefix_free_of_secrets() {
        let error = BrowserError::DeniedOrigin("https://example.com".into());
        assert_eq!(error.code(), "E_ORIGIN_DENIED");
        assert!(!error.to_string().contains("token"));
    }

    #[test]
    fn only_read_safe_errors_are_retryable() {
        assert!(
            BrowserError::AdapterFailure {
                operation: "snapshot",
                retryable: true,
            }
            .retryable()
        );
        assert!(!BrowserError::Conflict.retryable());
        assert!(BrowserError::AmbiguousResult("act").requires_reconciliation());
    }
}
