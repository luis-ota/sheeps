//! Browser quotas and per-run limits.
//!
//! These values are the browser slice of the Sheeps budget. They are checked
//! before dispatch and fail closed with explicit backpressure.

use std::collections::BTreeMap;

use sheeps_core::ids::BotId;
use sheeps_core::time::Timestamp;

use crate::error::{BrowserError, BrowserResult};

const RATE_WINDOW_MS: u64 = 60_000;

/// Configurable browser limits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserLimits {
    /// Tabs a bot may keep open.
    pub max_tabs_per_bot: usize,
    /// Top-level navigations per bot per minute.
    pub max_navigations_per_minute: u32,
    /// Input actions per bot per minute.
    pub max_actions_per_minute: u32,
    /// Page text reads per bot per minute.
    pub max_reads_per_minute: u32,
    /// Hidden text returned by `browser.read`.
    pub max_read_bytes: usize,
    /// Snapshot outline returned by `browser.find`.
    pub max_snapshot_bytes: usize,
    /// Screenshot artifact size.
    pub max_screenshot_bytes: u64,
    /// Upload artifact size.
    pub max_upload_bytes: u64,
    /// Network capture payload.
    pub max_capture_bytes: u64,
    /// Console capture payload.
    pub max_console_bytes: u64,
    /// Approval lifetime.
    pub approval_ttl_ms: u64,
    /// Idle tab lifetime before the gateway retires it.
    pub idle_tab_ms: u64,
}

impl Default for BrowserLimits {
    fn default() -> Self {
        Self {
            max_tabs_per_bot: 2,
            max_navigations_per_minute: 10,
            max_actions_per_minute: 60,
            max_reads_per_minute: 30,
            max_read_bytes: 64 * 1024,
            max_snapshot_bytes: 64 * 1024,
            max_screenshot_bytes: 5 * 1024 * 1024,
            max_upload_bytes: 50 * 1024 * 1024,
            max_capture_bytes: 25 * 1024 * 1024,
            max_console_bytes: 64 * 1024,
            approval_ttl_ms: 5 * 60 * 1000,
            idle_tab_ms: 10 * 60 * 1000,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BotUsage {
    window_start: Timestamp,
    navigations: u32,
    actions: u32,
    reads: u32,
}

impl BotUsage {
    fn new(now: Timestamp) -> Self {
        Self {
            window_start: now,
            navigations: 0,
            actions: 0,
            reads: 0,
        }
    }

    fn roll(&mut self, now: Timestamp) {
        if now
            .duration_since(self.window_start)
            .is_none_or(|elapsed| elapsed >= RATE_WINDOW_MS)
        {
            *self = Self::new(now);
        }
    }
}

/// Per-bot rate accounting.
#[derive(Debug, Default)]
pub struct QuotaLedger {
    usage: BTreeMap<BotId, BotUsage>,
}

impl QuotaLedger {
    /// Check and charge one navigation.
    pub fn charge_navigation(
        &mut self,
        bot: BotId,
        now: Timestamp,
        limit: u32,
    ) -> BrowserResult<()> {
        let usage = self.usage.entry(bot).or_insert_with(|| BotUsage::new(now));
        usage.roll(now);
        if usage.navigations >= limit {
            return Err(BrowserError::RateLimit("navigation"));
        }
        usage.navigations += 1;
        Ok(())
    }

    /// Check and charge one input action.
    pub fn charge_action(&mut self, bot: BotId, now: Timestamp, limit: u32) -> BrowserResult<()> {
        let usage = self.usage.entry(bot).or_insert_with(|| BotUsage::new(now));
        usage.roll(now);
        if usage.actions >= limit {
            return Err(BrowserError::RateLimit("action"));
        }
        usage.actions += 1;
        Ok(())
    }

    /// Check and charge one page-text read.
    pub fn charge_read(&mut self, bot: BotId, now: Timestamp, limit: u32) -> BrowserResult<()> {
        let usage = self.usage.entry(bot).or_insert_with(|| BotUsage::new(now));
        usage.roll(now);
        if usage.reads >= limit {
            return Err(BrowserError::RateLimit("read"));
        }
        usage.reads += 1;
        Ok(())
    }

    /// Check the open-tab quota.
    pub fn check_tabs(&self, open: usize, limit: usize) -> BrowserResult<()> {
        if open >= limit {
            return Err(BrowserError::Quota("tabs"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ulid::Ulid;

    #[test]
    fn navigation_rate_resets_after_a_minute() {
        let bot = BotId::from_ulid(Ulid::new());
        let mut ledger = QuotaLedger::default();
        let start = Timestamp::from_millis(0);
        for _ in 0..2 {
            ledger.charge_navigation(bot, start, 2).unwrap();
        }
        assert_eq!(
            ledger.charge_navigation(bot, start, 2),
            Err(BrowserError::RateLimit("navigation"))
        );
        assert!(
            ledger
                .charge_navigation(bot, Timestamp::from_millis(RATE_WINDOW_MS), 2)
                .is_ok()
        );
    }

    #[test]
    fn action_rate_is_independent_from_navigation() {
        let bot = BotId::from_ulid(Ulid::new());
        let mut ledger = QuotaLedger::default();
        let now = Timestamp::from_millis(0);
        ledger.charge_navigation(bot, now, 1).unwrap();
        assert!(ledger.charge_action(bot, now, 1).is_ok());
        assert_eq!(
            ledger.charge_action(bot, now, 1),
            Err(BrowserError::RateLimit("action"))
        );
    }

    #[test]
    fn tab_quota_is_exclusive() {
        let ledger = QuotaLedger::default();
        assert!(ledger.check_tabs(1, 2).is_ok());
        assert_eq!(ledger.check_tabs(2, 2), Err(BrowserError::Quota("tabs")));
    }

    #[test]
    fn defaults_match_the_architecture_table() {
        let limits = BrowserLimits::default();
        assert_eq!(limits.max_tabs_per_bot, 2);
        assert_eq!(limits.max_read_bytes, 64 * 1024);
        assert_eq!(limits.max_reads_per_minute, 30);
        assert_eq!(limits.max_screenshot_bytes, 5 * 1024 * 1024);
        assert_eq!(limits.max_upload_bytes, 50 * 1024 * 1024);
    }
}
