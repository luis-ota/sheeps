//! Durable accounting contract, independent of providers and storage engines.
//!
//! Identities, IDs, limits and UTC timestamps come from the trusted coordinator,
//! never model arguments. The coordinator persists an operation ID before dispatch.
//! Replaying a reservation does not authorize a second provider dispatch.

use serde::{Deserialize, Serialize};

use crate::ids::{BotId, RunId};

/// Run-lifetime quota dimensions consumed by the gateway and read by status.
pub const SEARCH_QUERY_CALLS: &str = "search_query_calls";
pub const SEARCH_DEEP_CALLS: &str = "search_deep_calls";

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

/// Snapshot for `search.status`, read atomically without creating any rows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SearchStatus {
    pub query_calls: u64,
    pub deep_calls: u64,
    pub search: BudgetUsage,
    pub search_deep: BudgetUsage,
    /// Combined bot usage on the requested UTC day, across all runs/scopes.
    pub daily: BudgetUsage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum QuotaScope {
    Run,
    Bot,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuotaDimension {
    /// Stable trusted counter name, for example `search_requests`.
    pub counter: String,
    pub scope: QuotaScope,
    /// Inclusive window start; zero can represent a lifetime counter.
    pub window_start_ms: u64,
    pub amount: u64,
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
    #[error("quota exceeded")]
    QuotaLimit,
}

pub type AccountingResult<T> = Result<T, AccountingError>;

/// Linearizable through the canonical Store owner and its transactions.
/// No protection against a hostile process running as the same OS user is
/// claimed. Storage/schema errors must prevent provider dispatch.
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
    fn debit(&self, request: &QuotaDebit) -> AccountingResult<()>;
}
