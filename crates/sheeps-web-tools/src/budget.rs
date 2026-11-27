//! Cost reservation, settlement, and gateway-side quotas.
//!
//! These ledgers are local fixtures, not production accounting. The SQLite
//! snapshot prototype is compiled only for unit tests and is not safe for
//! concurrent writers. See [`crate::accounting_port`] for the required
//! canonical Store adapter. Production composition refuses construction.

use std::collections::{BTreeMap, VecDeque};
#[cfg(test)]
use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use sheeps_core::ids::{BotId, RunId};
use sheeps_core::time::Timestamp;

use crate::authorization::Principal;
use crate::error::{ToolError, ToolResult};
use crate::limit_store::LimitStore;

const BUDGET_STATE: &str = "budget";
const QUOTA_STATE: &str = "quota";

/// Cost scope. Deep search has a separate run budget and counter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum BudgetScope {
    /// `search.query`.
    Search,
    /// `search.deep`.
    SearchDeep,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
struct BudgetEntry {
    reserved: u64,
    spent: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
struct RunBudgetKey {
    workspace: String,
    bot: BotId,
    run: RunId,
    scope: BudgetScope,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
struct DayBudgetKey {
    workspace: String,
    bot: BotId,
    day: u64,
    scope: BudgetScope,
}

/// Persisted form of [`BudgetLedger`]: vectors of pairs, because JSON object
/// keys must be strings and these keys are structs.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct BudgetState {
    runs: Vec<(RunBudgetKey, BudgetEntry)>,
    days: Vec<(DayBudgetKey, BudgetEntry)>,
}

/// Reservations and committed spend per run and per day.
#[derive(Debug, Default)]
pub struct BudgetLedger {
    runs: BTreeMap<RunBudgetKey, BudgetEntry>,
    days: BTreeMap<DayBudgetKey, BudgetEntry>,
    store: Option<Arc<LimitStore>>,
}

impl BudgetLedger {
    /// Open or create the durable budget ledger at `path`, restoring every run
    /// and day already recorded there.
    #[cfg(test)]
    pub fn open(path: impl AsRef<Path>) -> ToolResult<Self> {
        let store = LimitStore::open(path.as_ref())?;
        let state = match store.load(BUDGET_STATE)? {
            Some(body) => serde_json::from_str::<BudgetState>(&body)
                .map_err(|_| ToolError::Budget("store"))?,
            None => BudgetState::default(),
        };
        Ok(Self {
            runs: state.runs.into_iter().collect(),
            days: state.days.into_iter().collect(),
            store: Some(Arc::new(store)),
        })
    }

    /// Whether every mutation is saved to durable storage.
    pub fn is_durable(&self) -> bool {
        self.store.is_some()
    }

    /// Atomically reserve an estimate before any provider request.
    pub fn reserve(
        &mut self,
        principal: &Principal,
        scope: BudgetScope,
        amount: u64,
        run_limit: u64,
        daily_limit: u64,
        now: Timestamp,
    ) -> ToolResult<()> {
        let before = self.state();
        self.reserve_in_memory(principal, scope, amount, run_limit, daily_limit, now)?;
        self.commit(before)
    }

    fn reserve_in_memory(
        &mut self,
        principal: &Principal,
        scope: BudgetScope,
        amount: u64,
        run_limit: u64,
        daily_limit: u64,
        now: Timestamp,
    ) -> ToolResult<()> {
        let run_key = RunBudgetKey {
            workspace: principal.workspace_id.clone(),
            bot: principal.bot_id,
            run: principal.run_id,
            scope,
        };
        let day_key = DayBudgetKey {
            workspace: principal.workspace_id.clone(),
            bot: principal.bot_id,
            day: now.as_millis() / 86_400_000,
            scope,
        };
        let run = self.runs.entry(run_key).or_default();
        let other_scope = match scope {
            BudgetScope::Search => BudgetScope::SearchDeep,
            BudgetScope::SearchDeep => BudgetScope::Search,
        };
        let other_day_key = DayBudgetKey {
            workspace: principal.workspace_id.clone(),
            bot: principal.bot_id,
            day: now.as_millis() / 86_400_000,
            scope: other_scope,
        };
        let other_day = self
            .days
            .get(&other_day_key)
            .map_or(0, |entry| entry.reserved.saturating_add(entry.spent));
        let day = self.days.entry(day_key).or_default();
        let run_committed = run.reserved.saturating_add(run.spent);
        let day_scope_committed = day.reserved.saturating_add(day.spent);
        let day_committed = day_scope_committed.saturating_add(other_day);
        if run_committed.saturating_add(amount) > run_limit {
            return Err(ToolError::Budget("run"));
        }
        if day_committed.saturating_add(amount) > daily_limit {
            return Err(ToolError::Budget("day"));
        }
        run.reserved = run_committed.saturating_add(amount) - run.spent;
        day.reserved = day_scope_committed.saturating_add(amount) - day.spent;
        Ok(())
    }

    /// Replace the reservation with the provider's actual cost.
    pub fn settle(
        &mut self,
        principal: &Principal,
        scope: BudgetScope,
        reservation: u64,
        actual: u64,
        now: Timestamp,
    ) -> ToolResult<()> {
        let before = self.state();
        self.settle_in_memory(principal, scope, reservation, actual, now);
        self.commit(before)
    }

    fn settle_in_memory(
        &mut self,
        principal: &Principal,
        scope: BudgetScope,
        reservation: u64,
        actual: u64,
        now: Timestamp,
    ) {
        let run_key = RunBudgetKey {
            workspace: principal.workspace_id.clone(),
            bot: principal.bot_id,
            run: principal.run_id,
            scope,
        };
        let day_key = DayBudgetKey {
            workspace: principal.workspace_id.clone(),
            bot: principal.bot_id,
            day: now.as_millis() / 86_400_000,
            scope,
        };
        if let Some(entry) = self.runs.get_mut(&run_key) {
            entry.reserved = entry.reserved.saturating_sub(reservation);
            entry.spent = entry.spent.saturating_add(actual);
        }
        if let Some(entry) = self.days.get_mut(&day_key) {
            entry.reserved = entry.reserved.saturating_sub(reservation);
            entry.spent = entry.spent.saturating_add(actual);
        }
    }

    /// Release a reservation after a failed provider call.
    pub fn release(
        &mut self,
        principal: &Principal,
        scope: BudgetScope,
        reservation: u64,
        now: Timestamp,
    ) -> ToolResult<()> {
        self.settle(principal, scope, reservation, 0, now)
    }

    /// Committed spend for one run and scope.
    pub fn run_spent(&self, principal: &Principal, scope: BudgetScope, _now: Timestamp) -> u64 {
        let run_key = RunBudgetKey {
            workspace: principal.workspace_id.clone(),
            bot: principal.bot_id,
            run: principal.run_id,
            scope,
        };
        self.runs
            .get(&run_key)
            .map_or(0, |entry| entry.reserved.saturating_add(entry.spent))
    }

    /// Total search spend for one bot today.
    pub fn daily_spent(&self, principal: &Principal, now: Timestamp) -> u64 {
        [BudgetScope::Search, BudgetScope::SearchDeep]
            .into_iter()
            .map(|scope| {
                let key = DayBudgetKey {
                    workspace: principal.workspace_id.clone(),
                    bot: principal.bot_id,
                    day: now.as_millis() / 86_400_000,
                    scope,
                };
                self.days
                    .get(&key)
                    .map_or(0, |entry| entry.reserved.saturating_add(entry.spent))
            })
            .sum()
    }

    fn state(&self) -> BudgetState {
        BudgetState {
            runs: pairs(&self.runs),
            days: pairs(&self.days),
        }
    }

    fn restore(&mut self, state: BudgetState) {
        self.runs = state.runs.into_iter().collect();
        self.days = state.days.into_iter().collect();
    }

    /// Save the mutated state. On failure, restore `before` so memory matches
    /// the last committed state.
    fn commit(&mut self, before: BudgetState) -> ToolResult<()> {
        let Some(store) = self.store.clone() else {
            return Ok(());
        };
        let saved = serde_json::to_string(&self.state())
            .map_err(|_| ToolError::Budget("store"))
            .and_then(|body| {
                store
                    .save(BUDGET_STATE, &body)
                    .map_err(|_| ToolError::Budget("store"))
            });
        if saved.is_err() {
            self.restore(before);
        }
        saved
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
struct RunKey {
    workspace: String,
    bot: BotId,
    run: RunId,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
struct BotKey {
    workspace: String,
    bot: BotId,
}

/// Persisted form of [`QuotaLedger`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct QuotaState {
    query_calls: Vec<(RunKey, u32)>,
    deep_calls: Vec<(RunKey, u32)>,
    pages: Vec<(RunKey, u32)>,
    jobs: Vec<(RunKey, u32)>,
    search_minute: Vec<(BotKey, VecDeque<Timestamp>)>,
    web_minute: Vec<(BotKey, VecDeque<Timestamp>)>,
    provider_second: VecDeque<Timestamp>,
}

/// Counters and sliding-window rate limits enforced outside provider cells.
#[derive(Debug, Default)]
pub struct QuotaLedger {
    query_calls: BTreeMap<RunKey, u32>,
    deep_calls: BTreeMap<RunKey, u32>,
    pages: BTreeMap<RunKey, u32>,
    jobs: BTreeMap<RunKey, u32>,
    search_minute: BTreeMap<BotKey, VecDeque<Timestamp>>,
    web_minute: BTreeMap<BotKey, VecDeque<Timestamp>>,
    provider_second: VecDeque<Timestamp>,
    store: Option<Arc<LimitStore>>,
}

impl QuotaLedger {
    /// Open or create the durable quota ledger at `path`, restoring every
    /// counter and rate-limit window already recorded there.
    #[cfg(test)]
    pub fn open(path: impl AsRef<Path>) -> ToolResult<Self> {
        let store = LimitStore::open(path.as_ref())?;
        let state = match store.load(QUOTA_STATE)? {
            Some(body) => {
                serde_json::from_str::<QuotaState>(&body).map_err(|_| ToolError::Quota("store"))?
            }
            None => QuotaState::default(),
        };
        let mut ledger = Self {
            store: Some(Arc::new(store)),
            ..Self::default()
        };
        ledger.restore(state);
        Ok(ledger)
    }

    /// Whether every mutation is saved to durable storage.
    pub fn is_durable(&self) -> bool {
        self.store.is_some()
    }

    /// Record one logical provider-backed search call.
    pub fn record_search(
        &mut self,
        principal: &Principal,
        deep: bool,
        max_queries: u32,
        max_deep: u32,
        per_minute: u32,
        now: Timestamp,
    ) -> ToolResult<()> {
        let before = self.state();
        self.record_search_in_memory(principal, deep, max_queries, max_deep, per_minute, now)?;
        self.commit(before)
    }

    fn record_search_in_memory(
        &mut self,
        principal: &Principal,
        deep: bool,
        max_queries: u32,
        max_deep: u32,
        per_minute: u32,
        now: Timestamp,
    ) -> ToolResult<()> {
        let run = RunKey {
            workspace: principal.workspace_id.clone(),
            bot: principal.bot_id,
            run: principal.run_id,
        };
        let counter = if deep {
            &mut self.deep_calls
        } else {
            &mut self.query_calls
        };
        let current = counter.get(&run).copied().unwrap_or(0);
        let cap = if deep { max_deep } else { max_queries };
        if current >= cap {
            return Err(ToolError::Quota(if deep {
                "deep_calls"
            } else {
                "query_calls"
            }));
        }
        let bot = BotKey {
            workspace: principal.workspace_id.clone(),
            bot: principal.bot_id,
        };
        let minute = self.search_minute.entry(bot).or_default();
        prune_minute(minute, now);
        if minute.len() as u32 >= per_minute {
            return Err(ToolError::RateLimit("sheep_search_minute"));
        }
        prune_second(&mut self.provider_second, now);
        if self.provider_second.len() >= 25 {
            return Err(ToolError::RateLimit("exa_team_second"));
        }
        counter.insert(run, current + 1);
        minute.push_back(now);
        self.provider_second.push_back(now);
        Ok(())
    }

    /// Reserve pages for a web operation before dispatch.
    pub fn reserve_pages(
        &mut self,
        principal: &Principal,
        pages: u32,
        max_pages: u32,
        now: Timestamp,
    ) -> ToolResult<()> {
        let before = self.state();
        self.reserve_pages_in_memory(principal, pages, max_pages, now)?;
        self.commit(before)
    }

    fn reserve_pages_in_memory(
        &mut self,
        principal: &Principal,
        pages: u32,
        max_pages: u32,
        _now: Timestamp,
    ) -> ToolResult<()> {
        let run = RunKey {
            workspace: principal.workspace_id.clone(),
            bot: principal.bot_id,
            run: principal.run_id,
        };
        let current = self.pages.get(&run).copied().unwrap_or(0);
        if current.saturating_add(pages) > max_pages {
            return Err(ToolError::Quota("web_pages"));
        }
        self.pages.insert(run, current.saturating_add(pages));
        Ok(())
    }

    /// Reserve one crawl job for this run.
    pub fn reserve_job(
        &mut self,
        principal: &Principal,
        max_jobs: u32,
        _now: Timestamp,
    ) -> ToolResult<()> {
        let before = self.state();
        self.reserve_job_in_memory(principal, max_jobs)?;
        self.commit(before)
    }

    fn reserve_job_in_memory(&mut self, principal: &Principal, max_jobs: u32) -> ToolResult<()> {
        let run = RunKey {
            workspace: principal.workspace_id.clone(),
            bot: principal.bot_id,
            run: principal.run_id,
        };
        let current = self.jobs.get(&run).copied().unwrap_or(0);
        if current >= max_jobs {
            return Err(ToolError::Quota("crawl_jobs"));
        }
        self.jobs.insert(run, current + 1);
        Ok(())
    }

    /// Record a web status/cancel request without consuming pages.
    pub fn record_web_request(
        &mut self,
        principal: &Principal,
        per_minute: u32,
        now: Timestamp,
    ) -> ToolResult<()> {
        let before = self.state();
        self.record_web_request_in_memory(principal, per_minute, now)?;
        self.commit(before)
    }

    fn record_web_request_in_memory(
        &mut self,
        principal: &Principal,
        per_minute: u32,
        now: Timestamp,
    ) -> ToolResult<()> {
        let bot = BotKey {
            workspace: principal.workspace_id.clone(),
            bot: principal.bot_id,
        };
        let minute = self.web_minute.entry(bot).or_default();
        prune_minute(minute, now);
        if minute.len() as u32 >= per_minute {
            return Err(ToolError::RateLimit("sheep_web_minute"));
        }
        minute.push_back(now);
        Ok(())
    }

    /// Query calls in this run.
    pub fn query_calls(&self, principal: &Principal) -> u32 {
        self.query_calls
            .get(&RunKey {
                workspace: principal.workspace_id.clone(),
                bot: principal.bot_id,
                run: principal.run_id,
            })
            .copied()
            .unwrap_or(0)
    }

    /// Deep calls in this run.
    pub fn deep_calls(&self, principal: &Principal) -> u32 {
        self.deep_calls
            .get(&RunKey {
                workspace: principal.workspace_id.clone(),
                bot: principal.bot_id,
                run: principal.run_id,
            })
            .copied()
            .unwrap_or(0)
    }

    fn state(&self) -> QuotaState {
        QuotaState {
            query_calls: pairs(&self.query_calls),
            deep_calls: pairs(&self.deep_calls),
            pages: pairs(&self.pages),
            jobs: pairs(&self.jobs),
            search_minute: pairs(&self.search_minute),
            web_minute: pairs(&self.web_minute),
            provider_second: self.provider_second.clone(),
        }
    }

    fn restore(&mut self, state: QuotaState) {
        self.query_calls = state.query_calls.into_iter().collect();
        self.deep_calls = state.deep_calls.into_iter().collect();
        self.pages = state.pages.into_iter().collect();
        self.jobs = state.jobs.into_iter().collect();
        self.search_minute = state.search_minute.into_iter().collect();
        self.web_minute = state.web_minute.into_iter().collect();
        self.provider_second = state.provider_second;
    }

    /// Save the mutated state. On failure, restore `before` so memory matches
    /// the last committed state.
    fn commit(&mut self, before: QuotaState) -> ToolResult<()> {
        let Some(store) = self.store.clone() else {
            return Ok(());
        };
        let saved = serde_json::to_string(&self.state())
            .map_err(|_| ToolError::Quota("store"))
            .and_then(|body| {
                store
                    .save(QUOTA_STATE, &body)
                    .map_err(|_| ToolError::Quota("store"))
            });
        if saved.is_err() {
            self.restore(before);
        }
        saved
    }
}

fn pairs<K: Clone, V: Clone>(map: &BTreeMap<K, V>) -> Vec<(K, V)> {
    map.iter()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

fn prune_minute(queue: &mut VecDeque<Timestamp>, now: Timestamp) {
    let cutoff = now.as_millis().saturating_sub(60_000);
    while queue
        .front()
        .is_some_and(|value| value.as_millis() < cutoff)
    {
        queue.pop_front();
    }
}

fn prune_second(queue: &mut VecDeque<Timestamp>, now: Timestamp) {
    let cutoff = now.as_millis().saturating_sub(1_000);
    while queue
        .front()
        .is_some_and(|value| value.as_millis() < cutoff)
    {
        queue.pop_front();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ulid::Ulid;

    fn private_tempdir() -> tempfile::TempDir {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().unwrap();
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        directory
    }

    fn principal() -> Principal {
        Principal::new(
            BotId::from_ulid(Ulid::new()),
            RunId::from_ulid(Ulid::new()),
            "workspace",
        )
        .unwrap()
    }

    #[test]
    fn reservations_are_settled_and_released() {
        let principal = principal();
        let now = Timestamp::from_millis(86_400_000);
        let mut ledger = BudgetLedger::default();
        ledger
            .reserve(&principal, BudgetScope::Search, 7_000, 10_000, 20_000, now)
            .unwrap();
        assert_eq!(
            ledger.run_spent(&principal, BudgetScope::Search, now),
            7_000
        );
        ledger
            .settle(&principal, BudgetScope::Search, 7_000, 6_000, now)
            .unwrap();
        assert_eq!(
            ledger.run_spent(&principal, BudgetScope::Search, now),
            6_000
        );
        ledger
            .reserve(&principal, BudgetScope::Search, 4_000, 10_000, 20_000, now)
            .unwrap();
        ledger
            .release(&principal, BudgetScope::Search, 4_000, now)
            .unwrap();
        assert_eq!(
            ledger.run_spent(&principal, BudgetScope::Search, now),
            6_000
        );
        assert!(
            ledger
                .reserve(&principal, BudgetScope::Search, 5_000, 10_000, 20_000, now)
                .is_err()
        );
    }

    #[test]
    fn daily_budget_is_shared_across_query_and_deep_scopes() {
        let principal = principal();
        let now = Timestamp::from_millis(86_400_000);
        let mut ledger = BudgetLedger::default();
        ledger
            .reserve(&principal, BudgetScope::Search, 6_000, 50_000, 10_000, now)
            .unwrap();
        assert_eq!(
            ledger
                .reserve(
                    &principal,
                    BudgetScope::SearchDeep,
                    5_000,
                    50_000,
                    10_000,
                    now
                )
                .unwrap_err()
                .code(),
            "E_BUDGET"
        );
        assert_eq!(ledger.daily_spent(&principal, now), 6_000);
    }

    #[test]
    fn rate_limits_close_without_storms() {
        let principal = principal();
        let now = Timestamp::from_millis(1_000);
        let mut ledger = QuotaLedger::default();
        ledger
            .record_search(&principal, false, 8, 1, 1, now)
            .unwrap();
        assert_eq!(
            ledger
                .record_search(&principal, false, 8, 1, 1, now)
                .unwrap_err()
                .code(),
            "E_RATE_LIMIT"
        );
        ledger
            .record_search(&principal, false, 8, 1, 1, Timestamp::from_millis(62_000))
            .unwrap();
    }

    #[test]
    fn durable_budget_survives_reopen() {
        let directory = private_tempdir();
        let path = directory.path().join("budget.sqlite3");
        let principal = principal();
        let now = Timestamp::from_millis(86_400_000);
        {
            let mut ledger = BudgetLedger::open(&path).unwrap();
            assert!(ledger.is_durable());
            ledger
                .reserve(&principal, BudgetScope::Search, 7_000, 10_000, 20_000, now)
                .unwrap();
            ledger
                .settle(&principal, BudgetScope::Search, 7_000, 6_000, now)
                .unwrap();
            ledger
                .reserve(&principal, BudgetScope::Search, 4_000, 10_000, 20_000, now)
                .unwrap();
        }
        let mut ledger = BudgetLedger::open(&path).unwrap();
        assert_eq!(
            ledger.run_spent(&principal, BudgetScope::Search, now),
            10_000
        );
        assert_eq!(ledger.daily_spent(&principal, now), 10_000);
        // The reservation restored from disk still counts against the run limit.
        assert_eq!(
            ledger
                .reserve(&principal, BudgetScope::Search, 1, 10_000, 20_000, now)
                .unwrap_err(),
            ToolError::Budget("run")
        );
    }

    #[test]
    fn failed_save_rolls_back_the_reservation() {
        let directory = private_tempdir();
        let path = directory.path().join("budget.sqlite3");
        let principal = principal();
        let now = Timestamp::from_millis(86_400_000);
        let mut ledger = BudgetLedger::open(&path).unwrap();
        // Remove the state table through a second connection so the next save fails.
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch("DROP TABLE limit_state;")
            .unwrap();
        assert_eq!(
            ledger
                .reserve(&principal, BudgetScope::Search, 7_000, 10_000, 20_000, now)
                .unwrap_err(),
            ToolError::Budget("store")
        );
        assert_eq!(ledger.run_spent(&principal, BudgetScope::Search, now), 0);
        assert_eq!(ledger.daily_spent(&principal, now), 0);
    }

    #[test]
    fn durable_quota_counters_survive_reopen() {
        let directory = private_tempdir();
        let path = directory.path().join("quota.sqlite3");
        let principal = principal();
        let now = Timestamp::from_millis(1_000);
        {
            let mut ledger = QuotaLedger::open(&path).unwrap();
            assert!(ledger.is_durable());
            ledger
                .record_search(&principal, false, 1, 1, 8, now)
                .unwrap();
            ledger.reserve_job(&principal, 1, now).unwrap();
            ledger.reserve_pages(&principal, 3, 5, now).unwrap();
        }
        let mut ledger = QuotaLedger::open(&path).unwrap();
        assert_eq!(ledger.query_calls(&principal), 1);
        assert_eq!(
            ledger
                .record_search(&principal, false, 1, 1, 8, now)
                .unwrap_err(),
            ToolError::Quota("query_calls")
        );
        assert_eq!(
            ledger.reserve_job(&principal, 1, now).unwrap_err(),
            ToolError::Quota("crawl_jobs")
        );
        assert_eq!(
            ledger.reserve_pages(&principal, 3, 5, now).unwrap_err(),
            ToolError::Quota("web_pages")
        );
    }
}
