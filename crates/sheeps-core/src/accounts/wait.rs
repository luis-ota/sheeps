//! Durable wait-ticket helpers shared by the store and coordinator.

use super::WaitReason;
use crate::time::Timestamp;

pub const WAIT_STATE_WAITING: &str = "waiting";
pub const WAIT_STATE_PAUSED: &str = "paused";
pub const WAIT_STATE_CANCELLED: &str = "cancelled";
pub const WAIT_STATE_ADMITTED: &str = "admitted";
pub const WAIT_STATE_BLOCKED: &str = "blocked";

/// Monotonic sleep duration for a persisted UTC deadline.
///
/// The caller recomputes this after every wake, so clock jumps and suspend do
/// not turn a stale deadline into an admission decision.
pub fn sleep_until(deadline: Timestamp, now: Timestamp) -> std::time::Duration {
    let delta = deadline.as_millis().saturating_sub(now.as_millis());
    std::time::Duration::from_millis(delta)
}

/// A wait is due only while active and at/after its durable deadline.
pub fn is_due(state: &str, wake_at_ms: i64, now_ms: i64) -> bool {
    state == WAIT_STATE_WAITING && wake_at_ms <= now_ms
}

/// Pause/cancel always win over a wake that was already persisted.
pub fn may_admit_after_wake(state: &str, generation: u64, expected_generation: u64) -> bool {
    state == WAIT_STATE_WAITING && generation == expected_generation
}

/// Authentication and billing repair do not borrow quota timers.
pub fn timer_allowed(reason: WaitReason) -> bool {
    reason.uses_quota_timer()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_live_waiting_tickets_are_due() {
        assert!(is_due(WAIT_STATE_WAITING, 100, 100));
        assert!(!is_due(WAIT_STATE_WAITING, 101, 100));
        assert!(!is_due(WAIT_STATE_PAUSED, 100, 100));
        assert!(!is_due(WAIT_STATE_CANCELLED, 100, 100));
    }

    #[test]
    fn stale_generation_cannot_admit_after_pause_or_cancel() {
        assert!(may_admit_after_wake(WAIT_STATE_WAITING, 3, 3));
        assert!(!may_admit_after_wake(WAIT_STATE_PAUSED, 3, 3));
        assert!(!may_admit_after_wake(WAIT_STATE_WAITING, 4, 3));
    }

    #[test]
    fn auth_and_billing_do_not_use_quota_timers() {
        assert!(!timer_allowed(WaitReason::Authentication));
        assert!(!timer_allowed(WaitReason::Billing));
        assert!(timer_allowed(WaitReason::Capacity));
    }
}
