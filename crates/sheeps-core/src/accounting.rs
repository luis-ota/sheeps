//! Durable accounting contract, independent of providers and storage engines.
//!
//! Identities, IDs, limits and UTC timestamps come from the trusted coordinator,
//! never model arguments. The coordinator persists an operation ID before dispatch.
//! Replaying a reservation does not authorize a second provider dispatch.

use serde::{Deserialize, Serialize};

use crate::ids::{BotId, RunId};

/// Run-lifetime count of `search.query` provider calls.
pub const SEARCH_QUERY_CALLS: &str = "search_query_calls";
/// Run-lifetime count of `search.deep` provider calls.
pub const SEARCH_DEEP_CALLS: &str = "search_deep_calls";
/// Per-bot sliding window of search calls, one minute.
pub const SEARCH_MINUTE_CALLS: &str = "search_minute_calls";
/// Store-wide provider limit shared by every bot, one second.
pub const PROVIDER_SECOND_CALLS: &str = "provider_second_calls";
/// Run-lifetime count of fetched or batched pages.
pub const WEB_PAGES: &str = "web_pages";
/// Run-lifetime count of crawl jobs.
pub const WEB_CRAWL_JOBS: &str = "web_crawl_jobs";
/// Per-bot sliding window of web requests, one minute.
pub const WEB_MINUTE_REQUESTS: &str = "web_minute_requests";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountingIdentity {
    pub workspace_id: String,
    pub bot_id: BotId,
    pub run_id: RunId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BudgetScope {
    Search,
    SearchDeep,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BudgetReservation {
    pub identity: AccountingIdentity,
    /// Unique within the workspace, immutable across retries.
    pub operation_id: String,
    pub scope: BudgetScope,
    /// Original reservation day, in UTC days since Unix epoch.
    pub utc_day: u64,
    pub amount_micros: u64,
    pub run_limit_micros: u64,
    /// Combined search and deep-search cap for this bot/day.
    pub daily_limit_micros: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReservationStatus {
    Reserved,
    Settled { actual_micros: u64 },
    Released,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BudgetUsage {
    pub reserved_micros: u64,
    pub spent_micros: u64,
}

impl BudgetUsage {
    /// Reserved plus settled cost, saturating.
    pub const fn committed_micros(self) -> u64 {
        self.reserved_micros.saturating_add(self.spent_micros)
    }
}

/// Snapshot for `search.status`, read atomically without creating any rows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SearchStatus {
    /// Run-lifetime query calls.
    pub query_calls: u64,
    /// Run-lifetime deep calls.
    pub deep_calls: u64,
    pub search: BudgetUsage,
    pub search_deep: BudgetUsage,
    /// Combined bot usage on the requested UTC day, across all runs/scopes.
    pub daily: BudgetUsage,
}

/// Where a quota counter is aggregated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum QuotaScope {
    /// One run of one bot.
    Run,
    /// Every run of one bot.
    Bot,
    /// Every bot and workspace in this store.
    Global,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuotaDimension {
    /// Stable trusted counter name, one of the `*_CALLS`/`WEB_*` constants.
    pub counter: String,
    pub scope: QuotaScope,
    /// Inclusive window start in milliseconds; zero means run lifetime.
    pub window_start_ms: u64,
    pub amount: u64,
    /// Maximum total in this counter, scope and window, including this debit.
    pub limit: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuotaDebit {
    pub identity: AccountingIdentity,
    pub operation_id: String,
    /// Debit timestamp from a trusted clock. Windows count all rows at or
    /// after their start, including future rows if the clock moves backwards.
    pub occurred_at_ms: u64,
    /// All dimensions are checked and consumed in one transaction. Order does
    /// not matter; duplicate (counter, scope) entries are invalid.
    pub dimensions: Vec<QuotaDimension>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AccountingError {
    #[error("accounting schema is not installed")]
    SchemaUnavailable,
    #[error("accounting storage is unavailable")]
    Unavailable,
    #[error("invalid accounting request")]
    InvalidRequest,
    #[error("accounting operation payload or terminal state conflicts")]
    Conflict,
    #[error("accounting operation was not found")]
    NotFound,
    #[error("run budget exceeded")]
    RunLimit,
    #[error("bot daily budget exceeded")]
    DailyLimit,
    /// Names the quota counter that refused the debit.
    #[error("quota exceeded")]
    QuotaLimit(String),
}

pub type AccountingResult<T> = Result<T, AccountingError>;

/// Linearizable through the canonical Store owner and its transactions.
/// No protection against a hostile process running as the same OS user is
/// claimed. Storage/schema errors must prevent provider dispatch.
///
/// Provider outcomes: an operation whose charge is known to be absent may be
/// released. An unknown outcome (timeout, 5xx, transport error after send,
/// unreadable success) must keep its reservation; the reserved estimate then
/// stays on the books.
pub trait AccountingStore: Send + Sync {
    fn status(&self, identity: &AccountingIdentity, utc_day: u64)
    -> AccountingResult<SearchStatus>;

    /// Identical replay returns the durable current state, never a new debit.
    fn reserve(&self, request: &BudgetReservation) -> AccountingResult<ReservationStatus>;

    /// Records known actual cost, even above the estimate/caps. Such overspend
    /// blocks subsequent reservations; it must not erase a real provider bill.
    /// Settlement always charges the original day, not the settlement day.
    fn settle(
        &self,
        identity: &AccountingIdentity,
        operation_id: &str,
        actual_micros: u64,
    ) -> AccountingResult<()>;

    /// Only for coordinator-confirmed no-charge outcomes. Ambiguous provider
    /// failures MUST retain the reservation. Release and settle are mutually
    /// exclusive terminal transitions; identical repeats are idempotent.
    fn release(&self, identity: &AccountingIdentity, operation_id: &str) -> AccountingResult<()>;

    /// Checks every dimension against its window and commits all of them, or
    /// none. Identical replay verifies the persisted rows and debits nothing.
    fn debit(&self, request: &QuotaDebit) -> AccountingResult<()>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use ulid::Ulid;

    fn sample_identity() -> AccountingIdentity {
        AccountingIdentity {
            workspace_id: "ws-1".to_owned(),
            bot_id: BotId::from_ulid(Ulid::from_parts(1, 2)),
            run_id: RunId::from_ulid(Ulid::from_parts(3, 4)),
        }
    }

    #[test]
    fn budget_usage_committed_micros_adds_and_saturates() {
        let normal = BudgetUsage {
            reserved_micros: 150,
            spent_micros: 250,
        };
        assert_eq!(normal.committed_micros(), 400);

        let saturated = BudgetUsage {
            reserved_micros: u64::MAX - 5,
            spent_micros: 10,
        };
        assert_eq!(saturated.committed_micros(), u64::MAX);
    }

    #[test]
    fn budget_reservation_serde_roundtrip() {
        let reservation = BudgetReservation {
            identity: sample_identity(),
            operation_id: "op-search-1".to_owned(),
            scope: BudgetScope::SearchDeep,
            utc_day: 20_500,
            amount_micros: 1_250,
            run_limit_micros: 5_000,
            daily_limit_micros: 25_000,
        };
        let encoded = serde_json::to_string(&reservation).expect("serialize BudgetReservation");
        let decoded: BudgetReservation =
            serde_json::from_str(&encoded).expect("deserialize BudgetReservation");
        assert_eq!(decoded, reservation);
    }

    #[test]
    fn quota_debit_serde_roundtrip() {
        let debit = QuotaDebit {
            identity: sample_identity(),
            operation_id: "op-web-1".to_owned(),
            occurred_at_ms: 1_700_000_000_000,
            dimensions: vec![
                QuotaDimension {
                    counter: WEB_PAGES.to_owned(),
                    scope: QuotaScope::Run,
                    window_start_ms: 0,
                    amount: 2,
                    limit: 50,
                },
                QuotaDimension {
                    counter: WEB_MINUTE_REQUESTS.to_owned(),
                    scope: QuotaScope::Bot,
                    window_start_ms: 1_699_999_940_000,
                    amount: 1,
                    limit: 10,
                },
            ],
        };
        let encoded = serde_json::to_string(&debit).expect("serialize QuotaDebit");
        let decoded: QuotaDebit = serde_json::from_str(&encoded).expect("deserialize QuotaDebit");
        assert_eq!(decoded, debit);
    }
}
