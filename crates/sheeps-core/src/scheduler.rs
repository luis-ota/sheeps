//! Scheduler placeholder — cron, durable queue and routines without overlap
//! arrive together with the store (docs/architecture/target.md §7).

/// Coordinator concurrency limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SchedulerLimits {
    /// Maximum concurrent bots (foundation doc default: 8).
    pub max_concurrent_bots: usize,
}

impl Default for SchedulerLimits {
    fn default() -> Self {
        Self {
            max_concurrent_bots: 8,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_limit_is_eight_bots() {
        assert_eq!(SchedulerLimits::default().max_concurrent_bots, 8);
    }
}
