//! Search reservation: run and bot/day budget plus quota counters, committed
//! before any provider request. A refused debit releases its reservation, since
//! nothing was dispatched.

use sheeps_core::accounting::{
    BudgetReservation, PROVIDER_SECOND_CALLS, QuotaScope, ReservationStatus, SEARCH_DEEP_CALLS,
    SEARCH_MINUTE_CALLS, SEARCH_QUERY_CALLS,
};
use sheeps_core::time::Timestamp;

use super::PreparedSearch;
use crate::authorization::Principal;
use crate::error::{ToolError, ToolResult};
use crate::gateway::{
    PROVIDER_SECOND_LIMIT, SEARCH_MINUTE_LIMIT, WebToolsGateway, accounting_error,
    accounting_identity, minute_window, new_operation_id, quota_dimension, second_window, utc_day,
};

/// Identity and operation of a committed search reservation.
pub(super) struct SearchReservation {
    pub(super) identity: sheeps_core::accounting::AccountingIdentity,
    pub(super) operation_id: String,
}

impl WebToolsGateway {
    /// Commit the reservation and its quota debit. Returns only when both are
    /// durable, so the caller may dispatch.
    pub(super) fn reserve_search(
        &self,
        principal: &Principal,
        prepared: &PreparedSearch,
        now: Timestamp,
    ) -> ToolResult<SearchReservation> {
        let run_limit = if prepared.deep {
            principal.search.deep_run_budget_micros
        } else {
            principal.search.run_budget_micros
        };
        let identity = accounting_identity(principal);
        let operation_id = new_operation_id();
        let day = utc_day(now);
        // The reservation is committed before anything can reach the provider.
        match self
            .accounting
            .reserve(&BudgetReservation {
                identity: identity.clone(),
                operation_id: operation_id.clone(),
                scope: prepared.scope,
                utc_day: day,
                amount_micros: prepared.estimate,
                run_limit_micros: run_limit,
                daily_limit_micros: principal.search.daily_budget_micros,
            })
            .map_err(accounting_error)?
        {
            ReservationStatus::Reserved => {}
            // Operation IDs are minted per call, so a terminal replay is a collision.
            ReservationStatus::Settled { .. } | ReservationStatus::Released => {
                return Err(ToolError::Internal("accounting_replay"));
            }
        }
        let max_queries = principal
            .search
            .max_queries_per_run
            .min(self.limits.max_queries_per_run);
        let max_deep = principal
            .search
            .max_deep_calls_per_run
            .min(self.limits.max_deep_calls_per_run);
        let run_dimension = if prepared.deep {
            quota_dimension(
                SEARCH_DEEP_CALLS,
                QuotaScope::Run,
                0,
                1,
                u64::from(max_deep),
            )
        } else {
            quota_dimension(
                SEARCH_QUERY_CALLS,
                QuotaScope::Run,
                0,
                1,
                u64::from(max_queries),
            )
        };
        let dimensions = vec![
            run_dimension,
            quota_dimension(
                SEARCH_MINUTE_CALLS,
                QuotaScope::Bot,
                minute_window(now),
                1,
                SEARCH_MINUTE_LIMIT,
            ),
            quota_dimension(
                PROVIDER_SECOND_CALLS,
                QuotaScope::Global,
                second_window(now),
                1,
                PROVIDER_SECOND_LIMIT,
            ),
        ];
        if let Err(error) = self.debit_quota(principal, &operation_id, now, dimensions) {
            // Nothing was dispatched, so this refusal releases the reservation.
            self.release_if_uncharged(&identity, &operation_id, false);
            return Err(error);
        }
        Ok(SearchReservation {
            identity,
            operation_id,
        })
    }
}
