//! Cost reservation, settlement, and gateway-side quotas.

use std::collections::{BTreeMap, VecDeque};

use sheeps_core::ids::{BotId, RunId};
use sheeps_core::time::Timestamp;

use crate::authorization::Principal;
use crate::error::{ToolError, ToolResult};

/// Cost scope. Deep search has a separate run budget and counter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BudgetScope {
    /// `search.query`.
    Search,
    /// `search.deep`.
    SearchDeep,
}

#[derive(Debug, Clone, Copy, Default)]
struct BudgetEntry {
    reserved: u64,
    spent: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct RunBudgetKey {
    workspace: String,
    bot: BotId,
    run: RunId,
    scope: BudgetScope,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct DayBudgetKey {
    workspace: String,
    bot: BotId,
    day: u64,
    scope: BudgetScope,
}

/// In-memory ledger. The coordinator can persist it with the run record.
#[derive(Debug, Default)]
pub struct BudgetLedger {
    runs: BTreeMap<RunBudgetKey, BudgetEntry>,
    days: BTreeMap<DayBudgetKey, BudgetEntry>,
}

impl BudgetLedger {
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
    ) {
        self.settle(principal, scope, reservation, 0, now);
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
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct RunKey {
    workspace: String,
    bot: BotId,
    run: RunId,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct BotKey {
    workspace: String,
    bot: BotId,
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
}

impl QuotaLedger {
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
        ledger.settle(&principal, BudgetScope::Search, 7_000, 6_000, now);
        assert_eq!(
            ledger.run_spent(&principal, BudgetScope::Search, now),
            6_000
        );
        ledger
            .reserve(&principal, BudgetScope::Search, 4_000, 10_000, 20_000, now)
            .unwrap();
        ledger.release(&principal, BudgetScope::Search, 4_000, now);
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
}
