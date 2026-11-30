use std::collections::BTreeSet;

use rusqlite::OptionalExtension;
use serde_json::json;
use sheeps_core::accounts::{AccountState, WaitState, quota, routing};

use super::{
    insert_routing_event, load_account, load_wait_ticket, refresh_pool_wait_state, sql_u64,
};
use crate::account_model::{
    ChangeWaitState, ClaimTicketProbes, ProbeClaim, RescheduleWaitAfterProbeFailure,
    SetWaitAutoContinue, WaitTicketRecord,
};
use crate::error::StoreError;
use crate::validation::{validate_text, validate_timestamp};
use crate::writer::Store;

impl Store {
    pub fn wait_ticket(&self, ticket_id: &str) -> Result<WaitTicketRecord, StoreError> {
        load_wait_ticket(self.connection(), ticket_id)
    }

    pub fn due_wait_tickets(
        &self,
        now_ms: i64,
        limit: u32,
    ) -> Result<Vec<WaitTicketRecord>, StoreError> {
        if limit == 0 || limit > 500 {
            return Err(StoreError::InvalidValue(
                "limit must be between 1 and 500".to_owned(),
            ));
        }
        let mut statement = self.connection().prepare(
            "SELECT ticket_id, run_id, step_id, pool_id, reason, state,
                candidate_accounts_json, request_json, wake_at_ms, queue_priority,
                queued_at_ms, updated_at_ms, generation, probe_count, admitted_route_id,
                auto_continue_once
             FROM wait_ticket
             WHERE state = 'waiting' AND wake_at_ms IS NOT NULL AND wake_at_ms <= ?1
             ORDER BY queue_priority DESC, queued_at_ms ASC, ticket_id ASC LIMIT ?2",
        )?;
        statement
            .query_map(rusqlite::params![now_ms, limit], super::map_wait_ticket)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(StoreError::from_sqlite)
    }

    pub fn set_wait_auto_continue(
        &mut self,
        command: SetWaitAutoContinue,
    ) -> Result<WaitTicketRecord, StoreError> {
        validate_text(&command.actor, "actor", 256)?;
        validate_timestamp(command.now_ms, "now_ms")?;
        let transaction = self.transaction()?;
        let ticket = load_wait_ticket(&transaction, &command.ticket_id)?;
        if ticket.generation != command.expected_generation {
            return Err(StoreError::Conflict("wait generation changed".to_owned()));
        }
        if ticket.state.is_terminal() {
            return Err(StoreError::Conflict(
                "cannot change auto-continue on a terminal wait ticket".to_owned(),
            ));
        }
        let flag = i64::from(command.auto_continue_once);
        let changed = transaction.execute(
            "UPDATE wait_ticket
             SET auto_continue_once = ?2,
                 generation = generation + 1,
                 updated_at_ms = ?3
             WHERE ticket_id = ?1 AND generation = ?4",
            rusqlite::params![
                command.ticket_id,
                flag,
                command.now_ms,
                sql_u64(ticket.generation)?
            ],
        )?;
        if changed != 1 {
            return Err(StoreError::Conflict(
                "wait ticket changed during auto-continue update".to_owned(),
            ));
        }
        insert_routing_event(
            &transaction,
            "wait_auto_continue_changed",
            None,
            Some(&ticket.pool_id),
            Some(&ticket.run_id),
            Some(&ticket.ticket_id),
            json!({
                "ticket_id": ticket.ticket_id,
                "auto_continue_once": command.auto_continue_once,
                "actor": command.actor
            }),
            command.now_ms,
        )?;
        transaction.commit()?;
        load_wait_ticket(self.connection(), &command.ticket_id)
    }

    pub fn change_wait_state(
        &mut self,
        command: ChangeWaitState,
    ) -> Result<WaitTicketRecord, StoreError> {
        validate_text(&command.actor, "actor", 256)?;
        validate_timestamp(command.now_ms, "now_ms")?;
        if !matches!(
            command.state,
            WaitState::Waiting | WaitState::Paused | WaitState::Cancelled
        ) {
            return Err(StoreError::InvalidValue("invalid wait state".to_owned()));
        }
        let transaction = self.transaction()?;
        let ticket = load_wait_ticket(&transaction, &command.ticket_id)?;
        if ticket.generation != command.expected_generation {
            return Err(StoreError::Conflict("wait generation changed".to_owned()));
        }
        if !ticket.state.can_change_to(command.state) {
            return Err(StoreError::Conflict(
                "wait state transition is not allowed".to_owned(),
            ));
        }
        let changed = transaction.execute(
            "UPDATE wait_ticket
             SET state = ?2,
                 wake_at_ms = CASE WHEN ?2 = 'waiting' THEN ?3 ELSE wake_at_ms END,
                 generation = generation + 1,
                 updated_at_ms = ?3
             WHERE ticket_id = ?1 AND generation = ?4 AND state = ?5",
            rusqlite::params![
                command.ticket_id,
                command.state.as_str(),
                command.now_ms,
                sql_u64(ticket.generation)?,
                ticket.state.as_str()
            ],
        )?;
        if changed != 1 {
            return Err(StoreError::Conflict(
                "wait ticket changed during state transition".to_owned(),
            ));
        }
        insert_routing_event(
            &transaction,
            "wait_state_changed",
            None,
            Some(&ticket.pool_id),
            Some(&ticket.run_id),
            Some(&ticket.ticket_id),
            json!({
                "ticket_id": ticket.ticket_id,
                "from": ticket.state.as_str(),
                "to": command.state.as_str(),
                "actor": command.actor
            }),
            command.now_ms,
        )?;
        refresh_pool_wait_state(
            &transaction,
            &ticket.pool_id,
            "codex/openai/default",
            command.now_ms,
        )?;
        transaction.commit()?;
        load_wait_ticket(self.connection(), &command.ticket_id)
    }

    /// Claims one canonical account-runtime probe per due candidate account.
    pub fn claim_ticket_probes(
        &mut self,
        command: ClaimTicketProbes,
    ) -> Result<Vec<ProbeClaim>, StoreError> {
        validate_text(&command.owner, "owner", 256)?;
        if command.lease_ttl_ms <= 0 {
            return Err(StoreError::InvalidValue(
                "lease ttl must be positive".to_owned(),
            ));
        }
        let transaction = self.transaction()?;
        let ticket = load_wait_ticket(&transaction, &command.ticket_id)?;
        if ticket.state != WaitState::Waiting
            || ticket.generation != command.expected_generation
            || ticket.wake_at_ms.is_none_or(|wake| wake > command.now_ms)
        {
            transaction.commit()?;
            return Ok(Vec::new());
        }
        let mut claims = Vec::new();
        let mut seen = BTreeSet::new();
        for account_id in ticket.candidate_accounts {
            if !seen.insert(account_id.clone()) {
                continue;
            }
            let Ok(account) = load_account(&transaction, &account_id) else {
                continue;
            };
            if account.state != AccountState::Ready {
                continue;
            }
            let probe_due = account.quota_windows.iter().any(|window| {
                window.blocking
                    && (window.reset_at_ms.is_none()
                        || window
                            .reset_at_ms
                            .is_some_and(|reset| reset <= command.now_ms))
                    && window
                        .not_before_ms
                        .is_none_or(|not_before| not_before <= command.now_ms)
            });
            if !probe_due {
                continue;
            }
            if let Some(claim) = insert_probe_claim(
                &transaction,
                &account_id,
                &command.owner,
                command.now_ms,
                command.lease_ttl_ms,
            )? {
                claims.push(claim);
            }
        }
        if !claims.is_empty() {
            insert_routing_event(
                &transaction,
                "coordinated_probe_claimed",
                None,
                Some(&ticket.pool_id),
                Some(&ticket.run_id),
                Some(&ticket.ticket_id),
                json!({"probe_count": claims.len(), "owner": command.owner}),
                command.now_ms,
            )?;
        }
        transaction.commit()?;
        Ok(claims)
    }

    pub fn claim_account_probe(
        &mut self,
        account_id: &str,
        owner: &str,
        now_ms: i64,
        lease_ttl_ms: i64,
    ) -> Result<Option<ProbeClaim>, StoreError> {
        validate_text(owner, "owner", 256)?;
        validate_timestamp(now_ms, "now_ms")?;
        if lease_ttl_ms <= 0 {
            return Err(StoreError::InvalidValue(
                "lease ttl must be positive".to_owned(),
            ));
        }
        let transaction = self.transaction()?;
        let account = load_account(&transaction, account_id)?;
        if !matches!(account.state, AccountState::Ready | AccountState::NeedsAuth) {
            transaction.commit()?;
            return Ok(None);
        }
        let claim = insert_probe_claim(&transaction, account_id, owner, now_ms, lease_ttl_ms)?;
        transaction.commit()?;
        Ok(claim)
    }

    pub fn probe_claim_is_valid(
        &self,
        claim: &ProbeClaim,
        now_ms: i64,
    ) -> Result<bool, StoreError> {
        let valid: Option<i64> = self
            .connection()
            .query_row(
                "SELECT 1 FROM routing_probe_lease
                 WHERE scope_key = ?1 AND owner = ?2 AND generation = ?3
                   AND acquired_at_ms = ?4 AND expires_at_ms > ?5",
                rusqlite::params![
                    claim.scope_key,
                    claim.owner,
                    sql_u64(claim.generation)?,
                    claim.acquired_at_ms,
                    now_ms
                ],
                |row| row.get(0),
            )
            .optional()?;
        Ok(valid.is_some())
    }

    pub fn release_probe(&mut self, claim: &ProbeClaim, now_ms: i64) -> Result<(), StoreError> {
        validate_timestamp(now_ms, "now_ms")?;
        let transaction = self.transaction()?;
        transaction.execute(
            "DELETE FROM routing_probe_lease
             WHERE scope_key = ?1 AND owner = ?2 AND generation = ?3 AND acquired_at_ms = ?4",
            rusqlite::params![
                claim.scope_key,
                claim.owner,
                sql_u64(claim.generation)?,
                claim.acquired_at_ms
            ],
        )?;
        insert_routing_event(
            &transaction,
            "coordinated_probe_released",
            Some(&claim.account_id),
            None,
            None,
            None,
            json!({"scope_key": claim.scope_key, "released_at_ms": now_ms}),
            now_ms,
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// Persists sparse backoff after a failed probe instead of aborting the tick.
    pub fn reschedule_wait_after_probe_failure(
        &mut self,
        command: RescheduleWaitAfterProbeFailure,
    ) -> Result<bool, StoreError> {
        validate_text(&command.error_code, "error_code", 128)?;
        validate_timestamp(command.now_ms, "now_ms")?;
        let transaction = self.transaction()?;
        let ticket = load_wait_ticket(&transaction, &command.ticket_id)?;
        if ticket.state != WaitState::Waiting || ticket.generation != command.expected_generation {
            transaction.commit()?;
            return Ok(false);
        }
        let probe_count = ticket.probe_count.saturating_add(1);
        let wake_at_ms = routing::WakePlan::next_check(command.now_ms, probe_count).wake_at_ms();
        let changed = transaction.execute(
            "UPDATE wait_ticket
             SET wake_at_ms = ?2, probe_count = ?3, generation = generation + 1,
                 updated_at_ms = ?4
             WHERE ticket_id = ?1 AND generation = ?5 AND state = 'waiting'",
            rusqlite::params![
                command.ticket_id,
                wake_at_ms,
                probe_count,
                command.now_ms,
                sql_u64(ticket.generation)?
            ],
        )?;
        if changed != 1 {
            transaction.commit()?;
            return Ok(false);
        }
        insert_routing_event(
            &transaction,
            "probe_failed_backoff",
            None,
            Some(&ticket.pool_id),
            Some(&ticket.run_id),
            Some(&ticket.ticket_id),
            json!({
                "ticket_id": ticket.ticket_id,
                "error_code": command.error_code,
                "probe_count": probe_count,
                "wake_at_ms": wake_at_ms
            }),
            command.now_ms,
        )?;
        refresh_pool_wait_state(
            &transaction,
            &ticket.pool_id,
            "codex/openai/default",
            command.now_ms,
        )?;
        transaction.commit()?;
        Ok(true)
    }
}

fn insert_probe_claim(
    transaction: &rusqlite::Transaction<'_>,
    account_id: &str,
    owner: &str,
    now_ms: i64,
    lease_ttl_ms: i64,
) -> Result<Option<ProbeClaim>, StoreError> {
    let scope_key = quota::probe_scope_key(account_id);
    transaction.execute(
        "DELETE FROM routing_probe_lease WHERE scope_key = ?1 AND expires_at_ms <= ?2",
        rusqlite::params![scope_key, now_ms],
    )?;
    transaction.execute(
        "INSERT INTO routing_probe_fence(scope_key, generation) VALUES (?1, 1)
         ON CONFLICT(scope_key) DO UPDATE SET generation = routing_probe_fence.generation + 1",
        [&scope_key],
    )?;
    let generation: u64 = transaction.query_row(
        "SELECT generation FROM routing_probe_fence WHERE scope_key = ?1",
        [&scope_key],
        |row| row.get::<_, i64>(0).map(|value| value as u64),
    )?;
    let inserted = transaction.execute(
        "INSERT OR IGNORE INTO routing_probe_lease(scope_key, owner, generation,
            acquired_at_ms, expires_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        rusqlite::params![
            scope_key,
            owner,
            sql_u64(generation)?,
            now_ms,
            now_ms.saturating_add(lease_ttl_ms)
        ],
    )?;
    Ok((inserted == 1).then_some(ProbeClaim {
        account_id: account_id.to_owned(),
        scope_key,
        owner: owner.to_owned(),
        generation,
        acquired_at_ms: now_ms,
    }))
}
