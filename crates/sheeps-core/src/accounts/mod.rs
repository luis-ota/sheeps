//! Account pools, quota observations, deterministic routing, and durable waits.
//!
//! This module is persistence-free. Adapters normalize provider evidence into
//! [`QuotaWindow`] values and the coordinator persists decisions made here.

pub mod quota;
pub mod routing;
pub mod wait;

pub use quota::{NormalizedQuota, NormalizedWindow, QuotaParseIssue};
pub use routing::{AccountCandidate, RouteDecision, RouteRequest};
pub use wait::WaitState;

use serde::{Deserialize, Serialize};

pub const ENGINE_CODEX: &str = "codex";
pub const PROVIDER_OPENAI: &str = "openai";
pub const DEFAULT_ENDPOINT_SCOPE: &str = "https://chatgpt.com/backend-api/codex";
pub const UNKNOWN_RESET_CHECK_MS: i64 = 15 * 60 * 1_000;

/// Lifecycle of one local account enrollment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountState {
    PendingLogin,
    Ready,
    NeedsAuth,
    Disabled,
    Removed,
}

impl AccountState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PendingLogin => "pending_login",
            Self::Ready => "ready",
            Self::NeedsAuth => "needs_auth",
            Self::Disabled => "disabled",
            Self::Removed => "removed",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "pending_login" => Some(Self::PendingLogin),
            "ready" => Some(Self::Ready),
            "needs_auth" => Some(Self::NeedsAuth),
            "disabled" => Some(Self::Disabled),
            "removed" => Some(Self::Removed),
            _ => None,
        }
    }

    pub const fn accepts_new_work(self) -> bool {
        matches!(self, Self::Ready)
    }

    /// Applies the only lifecycle transitions the account adapters may produce.
    ///
    /// Returning `None` is a policy denial, not an invitation to coerce the
    /// target state. In particular, login and probes cannot revive `Disabled`,
    /// and only an explicit enable can move `Disabled` to `Ready`.
    pub const fn transition(self, transition: AccountTransition) -> Option<Self> {
        match (self, transition) {
            (
                Self::PendingLogin | Self::Ready | Self::NeedsAuth,
                AccountTransition::LoginStarted,
            ) => Some(Self::PendingLogin),
            (Self::PendingLogin, AccountTransition::LoginSucceeded) => Some(Self::Ready),
            (Self::PendingLogin, AccountTransition::LoginFailed) => Some(Self::NeedsAuth),
            (
                Self::PendingLogin | Self::Ready | Self::NeedsAuth,
                AccountTransition::AuthenticationLost,
            ) => Some(Self::NeedsAuth),
            (Self::Ready | Self::NeedsAuth, AccountTransition::ProbeAuthenticated) => {
                Some(Self::Ready)
            }
            (
                Self::PendingLogin | Self::Ready | Self::NeedsAuth | Self::Disabled,
                AccountTransition::Disabled,
            ) => Some(Self::Disabled),
            (Self::Disabled, AccountTransition::Enabled) => Some(Self::Ready),
            (
                Self::PendingLogin | Self::Ready | Self::NeedsAuth | Self::Disabled,
                AccountTransition::Removed,
            ) => Some(Self::Removed),
            _ => None,
        }
    }
}

/// Account lifecycle events with an explicit transition table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountTransition {
    LoginStarted,
    LoginSucceeded,
    LoginFailed,
    AuthenticationLost,
    ProbeAuthenticated,
    Disabled,
    Enabled,
    Removed,
}

impl AccountTransition {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LoginStarted => "login_started",
            Self::LoginSucceeded => "login_succeeded",
            Self::LoginFailed => "login_failed",
            Self::AuthenticationLost => "authentication_lost",
            Self::ProbeAuthenticated => "probe_authenticated",
            Self::Disabled => "disabled",
            Self::Enabled => "enabled",
            Self::Removed => "removed",
        }
    }
}

/// Confidence that two local enrollments represent distinct upstream subjects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DistinctSubjectStatus {
    Confirmed,
    SuspectedDuplicate,
    Unknown,
}

impl DistinctSubjectStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Confirmed => "confirmed",
            Self::SuspectedDuplicate => "suspected_duplicate",
            Self::Unknown => "unknown",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "confirmed" => Some(Self::Confirmed),
            "suspected_duplicate" => Some(Self::SuspectedDuplicate),
            "unknown" => Some(Self::Unknown),
            _ => None,
        }
    }
}

/// Continuity guarantee qualified for an adapter/version pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContinuityMode {
    /// No proven cross-account handoff. An in-progress turn stays on its account.
    OpaqueCli,
    /// The caller explicitly starts a new logical native thread.
    NewThread,
}

impl ContinuityMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OpaqueCli => "opaque_cli",
            Self::NewThread => "new_thread",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "opaque_cli" => Some(Self::OpaqueCli),
            "new_thread" => Some(Self::NewThread),
            _ => None,
        }
    }

    pub const fn permits_account_change(self) -> bool {
        matches!(self, Self::NewThread)
    }
}

/// Nonsecret runtime binding. Authentication material remains engine-owned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineBinding {
    pub account_id: String,
    pub cli_version: String,
    pub protocol_version: String,
    pub credential_ref: String,
    pub engine_home: String,
    pub endpoint_scope: String,
    pub credential_generation: u64,
    pub models: Vec<String>,
    pub continuity_mode: ContinuityMode,
}

/// Account view used by the pure router.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountView {
    pub account_id: String,
    pub engine: String,
    pub provider: String,
    pub state: AccountState,
    pub priority: i32,
    pub max_concurrency: u32,
    pub workspace_scopes: Vec<String>,
    pub quota_scopes: Vec<String>,
    pub distinct_subject_status: DistinctSubjectStatus,
    pub binding: Option<EngineBinding>,
}

/// One provider quota window. A passed reset permits a probe, not admission.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuotaWindow {
    pub window_id: String,
    pub account_id: String,
    pub scope_key: String,
    pub limit_id: String,
    pub dimension: String,
    pub model_family: Option<String>,
    pub used_percent: Option<f64>,
    pub reset_at_ms: Option<i64>,
    pub not_before_ms: Option<i64>,
    pub source: String,
    pub confidence: String,
    pub blocking: bool,
    pub observed_at_ms: i64,
    pub expires_at_ms: Option<i64>,
    pub revision: u64,
}

impl QuotaWindow {
    /// Whether this window currently prevents admission.
    pub fn blocks_at(&self, now_ms: i64) -> bool {
        self.blocking
            && (self.reset_at_ms.is_none_or(|reset| reset > now_ms)
                || self
                    .not_before_ms
                    .is_some_and(|not_before| not_before > now_ms))
    }

    /// A blocking window whose reset passed must be probed again.
    pub fn requires_probe_at(&self, now_ms: i64) -> bool {
        self.blocking
            && self.reset_at_ms.is_some_and(|reset| reset <= now_ms)
            && self
                .not_before_ms
                .is_none_or(|not_before| not_before <= now_ms)
    }
}

/// Current reservations used for deterministic least-loaded selection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReservationView {
    pub account_id: String,
    pub active_concurrency: u32,
    pub reserved_tokens: u64,
}

/// Durable reconciliation state for a route and its reservation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReconciliationState {
    Active,
    Reconciled,
}

impl ReconciliationState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Reconciled => "reconciled",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "active" => Some(Self::Active),
            "reconciled" => Some(Self::Reconciled),
            _ => None,
        }
    }
}

/// Observed lease lifecycle. Expiry is not proof that an executor stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeaseStatus {
    Active,
    Expired,
    Released,
    Reconciled,
}

impl LeaseStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Expired => "expired",
            Self::Released => "released",
            Self::Reconciled => "reconciled",
        }
    }
}

/// Explicit operator/coordinator decision after a lease can no longer be trusted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeaseReconciliationAction {
    Release,
    Abandon,
}

impl LeaseReconciliationAction {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Release => "release",
            Self::Abandon => "abandon",
        }
    }
}

/// Why admission could not happen immediately.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitReason {
    Capacity,
    Authentication,
    BlockedResume,
    RequiredAccount,
    Configuration,
}

impl WaitReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Capacity => "capacity",
            Self::Authentication => "authentication",
            Self::BlockedResume => "blocked_resume",
            Self::RequiredAccount => "required_account",
            Self::Configuration => "configuration",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "capacity" => Some(Self::Capacity),
            "authentication" => Some(Self::Authentication),
            "blocked_resume" => Some(Self::BlockedResume),
            "required_account" => Some(Self::RequiredAccount),
            "configuration" => Some(Self::Configuration),
            _ => None,
        }
    }

    pub const fn uses_quota_timer(self) -> bool {
        matches!(self, Self::Capacity | Self::RequiredAccount)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_transition_table_denies_login_and_probe_resurrection() {
        use AccountTransition::*;

        assert_eq!(
            AccountState::Disabled.transition(LoginStarted),
            None,
            "disabled accounts cannot be logged back in implicitly"
        );
        assert_eq!(
            AccountState::PendingLogin.transition(ProbeAuthenticated),
            None,
            "a probe cannot complete a pending login"
        );
        assert_eq!(
            AccountState::PendingLogin.transition(LoginSucceeded),
            Some(AccountState::Ready)
        );
        assert_eq!(
            AccountState::Disabled.transition(Enabled),
            Some(AccountState::Ready)
        );
        assert_eq!(AccountState::NeedsAuth.transition(Enabled), None);
        assert_eq!(AccountState::Ready.transition(Enabled), None);
        assert_eq!(AccountState::Removed.transition(LoginStarted), None);
    }

    #[test]
    fn not_before_can_delay_a_passed_reset_probe() {
        let mut window = super::QuotaWindow {
            window_id: "w".into(),
            account_id: "a".into(),
            scope_key: "account:a".into(),
            limit_id: "codex".into(),
            dimension: "primary".into(),
            model_family: None,
            used_percent: Some(100.0),
            reset_at_ms: Some(50),
            not_before_ms: Some(200),
            source: "provider".into(),
            confidence: "provider_reported".into(),
            blocking: true,
            observed_at_ms: 1,
            expires_at_ms: None,
            revision: 1,
        };
        assert!(window.blocks_at(100));
        assert!(!window.requires_probe_at(100));
        assert_eq!(
            super::quota::account_ready_at(std::slice::from_ref(&window), 100),
            Some(200)
        );
        window.not_before_ms = None;
        assert!(window.requires_probe_at(100));
    }

    #[test]
    fn opaque_continuity_never_claims_cross_account_resume() {
        assert!(!ContinuityMode::OpaqueCli.permits_account_change());
        assert!(ContinuityMode::NewThread.permits_account_change());
    }

    #[test]
    fn passed_reset_is_probe_due_not_restored_capacity() {
        let mut window = super::QuotaWindow {
            window_id: "w".into(),
            account_id: "a".into(),
            scope_key: "account:a".into(),
            limit_id: "codex".into(),
            dimension: "primary".into(),
            model_family: None,
            used_percent: Some(100.0),
            reset_at_ms: Some(100),
            not_before_ms: None,
            source: "provider".into(),
            confidence: "provider_reported".into(),
            blocking: true,
            observed_at_ms: 1,
            expires_at_ms: None,
            revision: 1,
        };
        assert!(!window.blocks_at(101));
        assert!(window.requires_probe_at(101));
        window.blocking = false;
        assert!(!window.requires_probe_at(101));
    }
}
