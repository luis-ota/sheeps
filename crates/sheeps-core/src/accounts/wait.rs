//! Canonical durable wait-ticket state machine shared by the store and coordinator.

use serde::{Deserialize, Serialize};

use super::WaitReason;
use crate::time::Timestamp;

/// The only persisted wait-ticket states.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitState {
    Waiting,
    Paused,
    Cancelled,
    Admitted,
    Blocked,
}

impl WaitState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Paused => "paused",
            Self::Cancelled => "cancelled",
            Self::Admitted => "admitted",
            Self::Blocked => "blocked",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "waiting" => Some(Self::Waiting),
            "paused" => Some(Self::Paused),
            "cancelled" => Some(Self::Cancelled),
            "admitted" => Some(Self::Admitted),
            "blocked" => Some(Self::Blocked),
            _ => None,
        }
    }

    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Cancelled | Self::Admitted | Self::Blocked)
    }

    /// User-driven pause/resume/cancel transitions. Admission and blocking are
    /// produced only by the transactional router.
    pub const fn can_change_to(self, target: Self) -> bool {
        matches!(
            (self, target),
            (Self::Waiting | Self::Paused, Self::Paused | Self::Cancelled)
                | (Self::Paused, Self::Waiting)
        )
    }
}

/// Monotonic sleep duration for a persisted UTC deadline.
///
/// The caller recomputes this after every wake, so clock jumps and suspend do
/// not turn a stale deadline into an admission decision.
pub fn sleep_until(deadline: Timestamp, now: Timestamp) -> std::time::Duration {
    let delta = deadline.as_millis().saturating_sub(now.as_millis());
    std::time::Duration::from_millis(delta)
}

/// A wait is due only while active and at/after its durable deadline.
pub fn is_due(state: WaitState, wake_at_ms: i64, now_ms: i64) -> bool {
    state == WaitState::Waiting && wake_at_ms <= now_ms
}

/// Pause/cancel always win over a wake that was already persisted.
pub fn may_admit_after_wake(state: WaitState, generation: u64, expected_generation: u64) -> bool {
    state == WaitState::Waiting && generation == expected_generation
}

/// Authentication repair does not borrow quota timers.
pub fn timer_allowed(reason: WaitReason) -> bool {
    reason.uses_quota_timer()
}

/// User decision when a rate or quota limit is hit while auto-continue is off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutoContinueChoice {
    /// Auto-continue this wait/session once without modifying `config.toml`.
    Once,
    /// Enable `[limits] auto_continue = true` in `config.toml` and arm continuation.
    Always,
    /// Keep manual resume (do not auto-continue).
    Manual,
}

impl AutoContinueChoice {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Once => "once",
            Self::Always => "always",
            Self::Manual => "manual",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "once" => Some(Self::Once),
            "always" => Some(Self::Always),
            "manual" => Some(Self::Manual),
            _ => None,
        }
    }
}

/// Whether a due wait ticket may be admitted automatically without explicit
/// human confirmation.
pub const fn should_auto_continue(config_enabled: bool, ticket_once: bool) -> bool {
    config_enabled || ticket_once
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_live_waiting_tickets_are_due() {
        assert!(is_due(WaitState::Waiting, 100, 100));
        assert!(!is_due(WaitState::Waiting, 101, 100));
        assert!(!is_due(WaitState::Paused, 100, 100));
        assert!(!is_due(WaitState::Cancelled, 100, 100));
    }

    #[test]
    fn stale_generation_cannot_admit_after_pause_or_cancel() {
        assert!(may_admit_after_wake(WaitState::Waiting, 3, 3));
        assert!(!may_admit_after_wake(WaitState::Paused, 3, 3));
        assert!(!may_admit_after_wake(WaitState::Waiting, 4, 3));
    }

    #[test]
    fn user_transitions_are_explicit_and_terminal_states_stay_terminal() {
        assert!(WaitState::Paused.can_change_to(WaitState::Waiting));
        assert!(WaitState::Waiting.can_change_to(WaitState::Cancelled));
        assert!(!WaitState::Waiting.can_change_to(WaitState::Admitted));
        assert!(!WaitState::Cancelled.can_change_to(WaitState::Waiting));
        assert!(!WaitState::Blocked.can_change_to(WaitState::Waiting));
    }

    #[test]
    fn auth_repair_does_not_use_quota_timers() {
        assert!(!timer_allowed(WaitReason::Authentication));
        assert!(timer_allowed(WaitReason::Capacity));
    }

    #[test]
    fn auto_continue_requires_global_setting_or_one_shot_ticket_opt_in() {
        assert!(!should_auto_continue(false, false));
        assert!(should_auto_continue(true, false));
        assert!(should_auto_continue(false, true));
        assert!(should_auto_continue(true, true));
    }

    #[test]
    fn auto_continue_choice_roundtrips_wire_strings() {
        for choice in [
            AutoContinueChoice::Once,
            AutoContinueChoice::Always,
            AutoContinueChoice::Manual,
        ] {
            assert_eq!(AutoContinueChoice::parse(choice.as_str()), Some(choice));
        }
        assert_eq!(AutoContinueChoice::parse("unknown"), None);
    }
}
