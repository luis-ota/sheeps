//! Durable accounting on the coordinator's existing single Store owner.
//!
//! This adapter never opens a connection or installs schema. Migration 0013 is
//! registered in `migrations.rs`; the adapter only checks for it and refuses
//! to run when it is missing.

use std::sync::{Arc, Mutex};

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use sheeps_core::accounting::*;

use crate::Store;

#[derive(Debug, Clone)]
pub struct StoreAccounting {
    store: Arc<Mutex<Store>>,
}

impl StoreAccounting {
    /// Shares the canonical writer; does not acquire another writer lock.
    pub fn new(store: Arc<Mutex<Store>>) -> AccountingResult<Self> {
        {
            let owner = store.lock().map_err(|_| AccountingError::Unavailable)?;
            check_schema(owner.connection())?;
        }
        Ok(Self { store })
    }

    fn transaction<T>(
        &self,
        operation: impl FnOnce(&Transaction<'_>) -> AccountingResult<T>,
    ) -> AccountingResult<T> {
        let mut owner = self
            .store
            .lock()
            .map_err(|_| AccountingError::Unavailable)?;
        check_schema(owner.connection())?;
        let tx = owner
            .transaction()
            .map_err(|_| AccountingError::Unavailable)?;
        let result = operation(&tx)?;
        tx.commit().map_err(storage)?;
        Ok(result)
    }

    fn finish(
        &self,
        identity: &AccountingIdentity,
        operation_id: &str,
        actual: Option<u64>,
    ) -> AccountingResult<()> {
        validate_identity(identity, operation_id)?;
        let actual = actual.map(integer).transpose()?;
        self.transaction(|tx| {
            let row = reservation(tx, identity, operation_id)?.ok_or(AccountingError::NotFound)?;
            row.check_owner(identity)?;
            match (row.status()?, actual) {
                (ReservationStatus::Settled { actual_micros }, Some(value))
                    if actual_micros == value as u64 =>
                {
                    return Ok(());
                }
                (ReservationStatus::Released, None) => return Ok(()),
                (ReservationStatus::Reserved, _) => {}
                _ => return Err(AccountingError::Conflict),
            }
            tx.execute(
                "UPDATE web_accounting_reservations SET state = ?3, actual_micros = ?4
                 WHERE workspace_id = ?1 AND operation_id = ?2",
                params![
                    identity.workspace_id,
                    operation_id,
                    if actual.is_some() {
                        "settled"
                    } else {
                        "released"
                    },
                    actual
                ],
            )
            .map_err(storage)?;
            Ok(())
        })
    }
}

fn storage(_: rusqlite::Error) -> AccountingError {
    AccountingError::Unavailable
}

fn check_schema(connection: &Connection) -> AccountingResult<()> {
    // Preparing every required column rejects missing/old partial schemas.
    // There is deliberately no CREATE TABLE or migration fallback here.
    for sql in [
        "SELECT workspace_id, operation_id, bot_id, run_id, scope, utc_day,
         reserved_micros, run_limit_micros, daily_limit_micros, request_json,
         state, actual_micros FROM web_accounting_reservations WHERE 0",
        "SELECT workspace_id, operation_id, bot_id, run_id, request_json
         FROM web_accounting_quota_operations WHERE 0",
        "SELECT workspace_id, operation_id, dimension, bucket_key, occurred_at_ms,
         amount FROM web_accounting_quota_debits WHERE 0",
    ] {
        connection
            .prepare(sql)
            .map_err(|_| AccountingError::SchemaUnavailable)?;
    }
    Ok(())
}

fn integer(value: u64) -> AccountingResult<i64> {
    i64::try_from(value).map_err(|_| AccountingError::InvalidRequest)
}

fn read_unsigned(row: &rusqlite::Row<'_>, index: usize) -> rusqlite::Result<u64> {
    let value: i64 = row.get(index)?;
    u64::try_from(value).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            index,
            rusqlite::types::Type::Integer,
            Box::new(error),
        )
    })
}

fn validate_identity(identity: &AccountingIdentity, operation_id: &str) -> AccountingResult<()> {
    if identity.workspace_id.is_empty() || operation_id.is_empty() {
        return Err(AccountingError::InvalidRequest);
    }
    Ok(())
}

fn json(value: &impl serde::Serialize) -> AccountingResult<String> {
    serde_json::to_string(value).map_err(|_| AccountingError::InvalidRequest)
}

fn scope_name(scope: BudgetScope) -> &'static str {
    match scope {
        BudgetScope::Search => "search",
        BudgetScope::SearchDeep => "search_deep",
    }
}

struct ReservationRow {
    bot: String,
    run: String,
    request: String,
    state: String,
    actual: Option<i64>,
}

impl ReservationRow {
    fn check_owner(&self, identity: &AccountingIdentity) -> AccountingResult<()> {
        if self.bot != identity.bot_id.to_string() || self.run != identity.run_id.to_string() {
            return Err(AccountingError::Conflict);
        }
        Ok(())
    }

    fn status(&self) -> AccountingResult<ReservationStatus> {
        match (self.state.as_str(), self.actual) {
            ("reserved", None) => Ok(ReservationStatus::Reserved),
            ("released", None) => Ok(ReservationStatus::Released),
            ("settled", Some(actual)) => Ok(ReservationStatus::Settled {
                actual_micros: u64::try_from(actual).map_err(|_| AccountingError::Unavailable)?,
            }),
            _ => Err(AccountingError::Unavailable),
        }
    }
}

fn reservation(
    tx: &Transaction<'_>,
    identity: &AccountingIdentity,
    operation_id: &str,
) -> AccountingResult<Option<ReservationRow>> {
    tx.query_row(
        "SELECT bot_id, run_id, request_json, state, actual_micros
         FROM web_accounting_reservations WHERE workspace_id = ?1 AND operation_id = ?2",
        params![identity.workspace_id, operation_id],
        |row| {
            Ok(ReservationRow {
                bot: row.get(0)?,
                run: row.get(1)?,
                request: row.get(2)?,
                state: row.get(3)?,
                actual: row.get(4)?,
            })
        },
    )
    .optional()
    .map_err(storage)
}

fn usage(
    tx: &Transaction<'_>,
    identity: &AccountingIdentity,
    day: i64,
    scope: Option<BudgetScope>,
) -> AccountingResult<BudgetUsage> {
    tx.query_row(
        "SELECT COALESCE(SUM(CASE WHEN state = 'reserved' THEN reserved_micros ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN state = 'settled' THEN actual_micros ELSE 0 END), 0)
         FROM web_accounting_reservations
         WHERE workspace_id = ?1 AND bot_id = ?2
         AND ((?3 IS NULL AND utc_day = ?4) OR (run_id = ?5 AND scope = ?3))",
        params![
            identity.workspace_id,
            identity.bot_id.to_string(),
            scope.map(scope_name),
            day,
            identity.run_id.to_string()
        ],
        |row| {
            Ok(BudgetUsage {
                reserved_micros: read_unsigned(row, 0)?,
                spent_micros: read_unsigned(row, 1)?,
            })
        },
    )
    .map_err(storage)
}

fn within(usage: BudgetUsage, amount: u64, limit: u64) -> bool {
    usage
        .reserved_micros
        .checked_add(usage.spent_micros)
        .and_then(|total| total.checked_add(amount))
        .is_some_and(|total| total <= limit)
}

impl AccountingStore for StoreAccounting {
    fn status(
        &self,
        identity: &AccountingIdentity,
        utc_day: u64,
    ) -> AccountingResult<SearchStatus> {
        validate_identity(identity, "status")?;
        let day = integer(utc_day)?;
        self.transaction(|tx| {
            Ok(SearchStatus {
                query_calls: quota_calls(tx, identity, SEARCH_QUERY_CALLS)?,
                deep_calls: quota_calls(tx, identity, SEARCH_DEEP_CALLS)?,
                search: usage(tx, identity, day, Some(BudgetScope::Search))?,
                search_deep: usage(tx, identity, day, Some(BudgetScope::SearchDeep))?,
                daily: usage(tx, identity, day, None)?,
            })
        })
    }

    fn reserve(&self, request: &BudgetReservation) -> AccountingResult<ReservationStatus> {
        validate_identity(&request.identity, &request.operation_id)?;
        let day = integer(request.utc_day)?;
        let amount = integer(request.amount_micros)?;
        let run_limit = integer(request.run_limit_micros)?;
        let daily_limit = integer(request.daily_limit_micros)?;
        let payload = json(request)?;
        self.transaction(|tx| {
            if let Some(row) = reservation(tx, &request.identity, &request.operation_id)? {
                row.check_owner(&request.identity)?;
                if row.request != payload {
                    return Err(AccountingError::Conflict);
                }
                return row.status();
            }
            if !within(
                usage(tx, &request.identity, day, Some(request.scope))?,
                request.amount_micros,
                request.run_limit_micros,
            ) {
                return Err(AccountingError::RunLimit);
            }
            if !within(
                usage(tx, &request.identity, day, None)?,
                request.amount_micros,
                request.daily_limit_micros,
            ) {
                return Err(AccountingError::DailyLimit);
            }
            tx.execute(
                "INSERT INTO web_accounting_reservations
                 (workspace_id, operation_id, bot_id, run_id, scope, utc_day, reserved_micros,
                  run_limit_micros, daily_limit_micros, request_json, state)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'reserved')",
                params![
                    request.identity.workspace_id,
                    request.operation_id,
                    request.identity.bot_id.to_string(),
                    request.identity.run_id.to_string(),
                    scope_name(request.scope),
                    day,
                    amount,
                    run_limit,
                    daily_limit,
                    payload
                ],
            )
            .map_err(storage)?;
            Ok(ReservationStatus::Reserved)
        })
    }

    fn settle(
        &self,
        identity: &AccountingIdentity,
        operation_id: &str,
        actual_micros: u64,
    ) -> AccountingResult<()> {
        self.finish(identity, operation_id, Some(actual_micros))
    }

    fn release(&self, identity: &AccountingIdentity, operation_id: &str) -> AccountingResult<()> {
        self.finish(identity, operation_id, None)
    }

    fn debit(&self, request: &QuotaDebit) -> AccountingResult<()> {
        validate_identity(&request.identity, &request.operation_id)?;
        let timestamp = integer(request.occurred_at_ms)?;
        let mut request = request.clone();
        request
            .dimensions
            .sort_by(|a, b| (&a.counter, a.scope).cmp(&(&b.counter, b.scope)));
        if request.dimensions.is_empty()
            || request.dimensions.windows(2).any(|pair| {
                (pair[0].counter.as_str(), pair[0].scope)
                    == (pair[1].counter.as_str(), pair[1].scope)
            })
        {
            return Err(AccountingError::InvalidRequest);
        }
        for dimension in &request.dimensions {
            if dimension.counter.is_empty() || dimension.window_start_ms > request.occurred_at_ms {
                return Err(AccountingError::InvalidRequest);
            }
            integer(dimension.amount)?;
            integer(dimension.limit)?;
        }
        let payload = json(&request)?;
        self.transaction(|tx| {
            let prior: Option<String> = tx.query_row(
                "SELECT request_json FROM web_accounting_quota_operations
                 WHERE workspace_id = ?1 AND operation_id = ?2",
                params![request.identity.workspace_id, request.operation_id], |row| row.get(0),
            ).optional().map_err(storage)?;
            if let Some(prior) = prior {
                if prior != payload { return Err(AccountingError::Conflict); }
                return verify_quota_replay(tx, &request);
            }
            tx.execute(
                "INSERT INTO web_accounting_quota_operations
                 (workspace_id, operation_id, bot_id, run_id, request_json) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![request.identity.workspace_id, request.operation_id,
                    request.identity.bot_id.to_string(), request.identity.run_id.to_string(), payload],
            ).map_err(storage)?;
            for dimension in &request.dimensions {
                let bucket = bucket(&request.identity, dimension.scope)?;
                let total = window_total(tx, &request.identity, dimension, &bucket)?;
                if !total
                    .checked_add(dimension.amount)
                    .is_some_and(|value| value <= dimension.limit)
                {
                    return Err(AccountingError::QuotaLimit(dimension.counter.clone()));
                }
                tx.execute(
                    "INSERT INTO web_accounting_quota_debits
                     (workspace_id, operation_id, dimension, bucket_key, occurred_at_ms, amount)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![request.identity.workspace_id, request.operation_id, dimension.counter,
                        bucket, timestamp, integer(dimension.amount)?],
                ).map_err(storage)?;
            }
            Ok(())
        })
    }
}

fn bucket(identity: &AccountingIdentity, scope: QuotaScope) -> AccountingResult<String> {
    match scope {
        QuotaScope::Run => json(&(scope, identity.bot_id, identity.run_id)),
        QuotaScope::Bot => json(&(scope, identity.bot_id)),
        QuotaScope::Global => json(&(scope,)),
    }
}

/// Sum of debits in the dimension's bucket from its window start on. Counts
/// future rows too, so a backwards clock step cannot reopen a window. A global
/// dimension counts every workspace in this store; the others only their own.
fn window_total(
    tx: &Transaction<'_>,
    identity: &AccountingIdentity,
    dimension: &QuotaDimension,
    bucket: &str,
) -> AccountingResult<u64> {
    let start = integer(dimension.window_start_ms)?;
    let total = if dimension.scope == QuotaScope::Global {
        tx.query_row(
            "SELECT COALESCE(SUM(amount), 0) FROM web_accounting_quota_debits
             WHERE dimension = ?1 AND bucket_key = ?2 AND occurred_at_ms >= ?3",
            params![dimension.counter, bucket, start],
            |row| read_unsigned(row, 0),
        )
    } else {
        tx.query_row(
            "SELECT COALESCE(SUM(amount), 0) FROM web_accounting_quota_debits
             WHERE workspace_id = ?1 AND dimension = ?2 AND bucket_key = ?3
             AND occurred_at_ms >= ?4",
            params![identity.workspace_id, dimension.counter, bucket, start],
            |row| read_unsigned(row, 0),
        )
    };
    total.map_err(storage)
}

fn quota_calls(
    tx: &Transaction<'_>,
    identity: &AccountingIdentity,
    counter: &str,
) -> AccountingResult<u64> {
    tx.query_row(
        "SELECT COALESCE(SUM(amount), 0) FROM web_accounting_quota_debits
         WHERE workspace_id = ?1 AND dimension = ?2 AND bucket_key = ?3",
        params![
            identity.workspace_id,
            counter,
            bucket(identity, QuotaScope::Run)?
        ],
        |row| read_unsigned(row, 0),
    )
    .map_err(storage)
}

fn verify_quota_replay(tx: &Transaction<'_>, request: &QuotaDebit) -> AccountingResult<()> {
    let count: i64 = tx.query_row(
        "SELECT COUNT(*) FROM web_accounting_quota_debits WHERE workspace_id = ?1 AND operation_id = ?2",
        params![request.identity.workspace_id, request.operation_id], |row| row.get(0),
    ).map_err(storage)?;
    if usize::try_from(count).ok() != Some(request.dimensions.len()) {
        return Err(AccountingError::Unavailable);
    }
    for dimension in &request.dimensions {
        let matches: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM web_accounting_quota_debits
             WHERE workspace_id = ?1 AND operation_id = ?2 AND dimension = ?3 AND bucket_key = ?4
             AND occurred_at_ms = ?5 AND amount = ?6)",
                params![
                    request.identity.workspace_id,
                    request.operation_id,
                    dimension.counter,
                    bucket(&request.identity, dimension.scope)?,
                    integer(request.occurred_at_ms)?,
                    integer(dimension.amount)?
                ],
                |row| row.get(0),
            )
            .map_err(storage)?;
        if !matches {
            return Err(AccountingError::Unavailable);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
