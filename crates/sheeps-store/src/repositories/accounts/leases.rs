use rusqlite::OptionalExtension;
use serde_json::json;
use sheeps_core::accounts::{LeaseReconciliationAction, LeaseStatus, ReconciliationState};

use super::{insert_routing_event, load_account, sql_u64, wake_waiting_tickets};
use crate::account_model::{
    AccountLeaseRecord, HeartbeatAccountLease, ReconcileAccountLease, ReleaseAccountLease,
};
use crate::error::StoreError;
use crate::validation::{validate_text, validate_timestamp};
use crate::writer::Store;

impl Store {
    pub fn release_account_lease(
        &mut self,
        command: ReleaseAccountLease,
    ) -> Result<(), StoreError> {
        validate_text(&command.owner, "owner", 256)?;
        validate_timestamp(command.released_at_ms, "released_at_ms")?;
        let transaction = self.transaction()?;
        let lease = load_fenced_lease(
            &transaction,
            &command.lease_id,
            &command.owner,
            command.expected_fencing_token,
            command.released_at_ms,
        )?;
        if lease.status == LeaseStatus::Expired {
            return Err(StoreError::Conflict(
                "expired lease requires explicit reconciliation".to_owned(),
            ));
        }
        ensure_not_terminal(&lease)?;
        let changed = transaction.execute(
            "UPDATE account_lease SET released_at_ms = ?3
             WHERE lease_id = ?1 AND owner = ?2 AND fencing_token = ?4
               AND released_at_ms IS NULL AND reconciliation_state = 'active'
               AND expires_at_ms > ?3",
            rusqlite::params![
                command.lease_id,
                command.owner,
                command.released_at_ms,
                sql_u64(command.expected_fencing_token)?
            ],
        )?;
        ensure_one_row(changed, "lease ownership changed")?;
        let pool_id: String = transaction.query_row(
            "SELECT pool_id FROM pool_membership WHERE account_id = ?1",
            [&lease.account_id],
            |row| row.get(0),
        )?;
        wake_waiting_tickets(&transaction, &pool_id, command.released_at_ms)?;
        insert_routing_event(
            &transaction,
            "account_lease_released",
            Some(&lease.account_id),
            Some(&pool_id),
            None,
            None,
            json!({"lease_id": command.lease_id, "fencing_token": command.expected_fencing_token}),
            command.released_at_ms,
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub fn account_lease(
        &self,
        lease_id: &str,
        now_ms: i64,
    ) -> Result<AccountLeaseRecord, StoreError> {
        load_account_lease(self.connection(), lease_id, now_ms)
    }

    /// Extends a live lease without allowing an expired executor to reacquire it.
    pub fn heartbeat_account_lease(
        &mut self,
        command: HeartbeatAccountLease,
    ) -> Result<AccountLeaseRecord, StoreError> {
        validate_text(&command.owner, "owner", 256)?;
        validate_timestamp(command.now_ms, "now_ms")?;
        if command.lease_ttl_ms <= 0 {
            return Err(StoreError::InvalidValue(
                "lease ttl must be positive".to_owned(),
            ));
        }
        let transaction = self.transaction()?;
        let lease = load_account_lease(&transaction, &command.lease_id, command.now_ms)?;
        if lease.status != LeaseStatus::Active
            || lease.owner != command.owner
            || lease.fencing_token != command.expected_fencing_token
        {
            return Err(StoreError::Conflict(
                "only the live fenced lease owner can heartbeat".to_owned(),
            ));
        }
        let expires_at_ms = command.now_ms.saturating_add(command.lease_ttl_ms);
        let changed = transaction.execute(
            "UPDATE account_lease SET expires_at_ms = ?2, heartbeat_at_ms = ?3
             WHERE lease_id = ?1 AND owner = ?4 AND fencing_token = ?5
               AND released_at_ms IS NULL AND reconciliation_state = 'active'
               AND expires_at_ms > ?3",
            rusqlite::params![
                command.lease_id,
                expires_at_ms,
                command.now_ms,
                command.owner,
                sql_u64(command.expected_fencing_token)?
            ],
        )?;
        ensure_one_row(changed, "lease changed during heartbeat")?;
        insert_routing_event(
            &transaction,
            "account_lease_heartbeat",
            Some(&lease.account_id),
            None,
            Some(&lease.run_id),
            None,
            json!({
                "lease_id": command.lease_id,
                "fencing_token": command.expected_fencing_token,
                "expires_at_ms": expires_at_ms
            }),
            command.now_ms,
        )?;
        transaction.commit()?;
        load_account_lease(self.connection(), &command.lease_id, command.now_ms)
    }

    /// Explicitly releases or abandons a lease and reconciles its route atomically.
    pub fn reconcile_account_lease(
        &mut self,
        command: ReconcileAccountLease,
    ) -> Result<AccountLeaseRecord, StoreError> {
        validate_text(&command.owner, "owner", 256)?;
        validate_text(&command.reason, "reason", 256)?;
        validate_timestamp(command.now_ms, "now_ms")?;
        let transaction = self.transaction()?;
        let lease = load_fenced_lease(
            &transaction,
            &command.lease_id,
            &command.owner,
            command.expected_fencing_token,
            command.now_ms,
        )?;
        ensure_not_terminal(&lease)?;
        if command.action == LeaseReconciliationAction::Abandon
            && lease.status != LeaseStatus::Expired
        {
            return Err(StoreError::Conflict(
                "only an expired lease can be abandoned".to_owned(),
            ));
        }
        let changed = transaction.execute(
            "UPDATE account_lease
             SET released_at_ms = ?2, reconciliation_state = 'reconciled',
                 reconciled_at_ms = ?2, reconciliation_reason = ?3
             WHERE lease_id = ?1 AND owner = ?4 AND fencing_token = ?5
               AND released_at_ms IS NULL AND reconciliation_state = 'active'",
            rusqlite::params![
                command.lease_id,
                command.now_ms,
                command.reason,
                command.owner,
                sql_u64(command.expected_fencing_token)?
            ],
        )?;
        ensure_one_row(changed, "lease changed during reconciliation")?;
        transaction.execute(
            "UPDATE route_selection
             SET reconciliation_state = 'reconciled', reconciled_at_ms = ?2,
                 reconciliation_reason = ?3
             WHERE lease_id = ?1 AND reconciliation_state = 'active'",
            rusqlite::params![command.lease_id, command.now_ms, command.reason],
        )?;
        let account = load_account(&transaction, &lease.account_id)?;
        wake_waiting_tickets(&transaction, &account.pool_id, command.now_ms)?;
        insert_routing_event(
            &transaction,
            "account_lease_reconciled",
            Some(&lease.account_id),
            Some(&account.pool_id),
            Some(&lease.run_id),
            None,
            json!({
                "lease_id": command.lease_id,
                "fencing_token": command.expected_fencing_token,
                "action": command.action.as_str(),
                "reason": command.reason
            }),
            command.now_ms,
        )?;
        transaction.commit()?;
        load_account_lease(self.connection(), &command.lease_id, command.now_ms)
    }
}

/// Loads a lease and proves the caller still holds its owner and fencing token.
fn load_fenced_lease(
    connection: &rusqlite::Connection,
    lease_id: &str,
    owner: &str,
    fencing_token: u64,
    now_ms: i64,
) -> Result<AccountLeaseRecord, StoreError> {
    let lease = load_account_lease(connection, lease_id, now_ms)?;
    if lease.owner != owner || lease.fencing_token != fencing_token {
        return Err(StoreError::Conflict("lease ownership changed".to_owned()));
    }
    Ok(lease)
}

fn ensure_not_terminal(lease: &AccountLeaseRecord) -> Result<(), StoreError> {
    if matches!(
        lease.status,
        LeaseStatus::Released | LeaseStatus::Reconciled
    ) {
        return Err(StoreError::Conflict("lease is already terminal".to_owned()));
    }
    Ok(())
}

/// A fenced mutation must touch exactly the row it proved ownership of.
fn ensure_one_row(changed: usize, message: &str) -> Result<(), StoreError> {
    if changed != 1 {
        return Err(StoreError::Conflict(message.to_owned()));
    }
    Ok(())
}

fn load_account_lease(
    connection: &rusqlite::Connection,
    lease_id: &str,
    now_ms: i64,
) -> Result<AccountLeaseRecord, StoreError> {
    let row = connection
        .query_row(
            "SELECT lease_id, account_id, run_id, attempt_id, owner, fencing_token,
                reserved_concurrency, reserved_tokens, reserved_spend_micros,
                acquired_at_ms, expires_at_ms, heartbeat_at_ms, released_at_ms,
                reconciliation_state, reconciled_at_ms, reconciliation_reason
             FROM account_lease WHERE lease_id = ?1",
            [lease_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, i64>(6)?,
                    row.get::<_, i64>(7)?,
                    row.get::<_, i64>(8)?,
                    row.get::<_, i64>(9)?,
                    row.get::<_, i64>(10)?,
                    row.get::<_, i64>(11)?,
                    row.get::<_, Option<i64>>(12)?,
                    row.get::<_, String>(13)?,
                    row.get::<_, Option<i64>>(14)?,
                    row.get::<_, Option<String>>(15)?,
                ))
            },
        )
        .optional()?
        .ok_or(StoreError::NotFound("account lease"))?;
    let reconciliation_state = ReconciliationState::parse(&row.13).ok_or(StoreError::Corrupt)?;
    let status = if reconciliation_state == ReconciliationState::Reconciled {
        LeaseStatus::Reconciled
    } else if row.12.is_some() {
        LeaseStatus::Released
    } else if row.10 <= now_ms {
        LeaseStatus::Expired
    } else {
        LeaseStatus::Active
    };
    Ok(AccountLeaseRecord {
        lease_id: row.0,
        account_id: row.1,
        run_id: row.2,
        attempt_id: row.3,
        owner: row.4,
        fencing_token: row.5 as u64,
        reserved_concurrency: row.6 as u32,
        reserved_tokens: row.7 as u64,
        reserved_spend_micros: row.8 as u64,
        acquired_at_ms: row.9,
        expires_at_ms: row.10,
        heartbeat_at_ms: row.11,
        released_at_ms: row.12,
        status,
        reconciliation_state,
        reconciled_at_ms: row.14,
        reconciliation_reason: row.15,
    })
}
