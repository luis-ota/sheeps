use std::collections::BTreeSet;

use serde_json::json;
use sheeps_core::accounts::{AccountState, AccountTransition};

use super::{
    insert_routing_event, load_account, refresh_pool_wait_state, sql_u64, touch_pool,
    wake_waiting_tickets,
};
use crate::account_model::{NewQuotaWindow, RecordQuotaObservation};
use crate::error::StoreError;
use crate::repositories::validate_optional_text;
use crate::validation::{validate_text, validate_timestamp};
use crate::writer::Store;

impl Store {
    /// Atomically persists one structured quota observation with revision CAS.
    ///
    /// A complete authenticated observation is a snapshot: windows absent from
    /// it are removed. Incomplete evidence never erases an authoritative reset.
    pub fn record_quota_observation(
        &mut self,
        command: RecordQuotaObservation,
    ) -> Result<bool, StoreError> {
        validate_timestamp(command.observed_at_ms, "observed_at_ms")?;
        validate_text(&command.runtime_generation, "runtime_generation", 128)?;
        validate_text(&command.evidence_hash, "evidence_hash", 128)?;
        let transaction = self.transaction()?;
        let account = load_account(&transaction, &command.account_id)?;
        let binding = account
            .binding
            .clone()
            .ok_or(StoreError::NotFound("engine binding"))?;
        let transition = if command.authenticated {
            AccountTransition::ProbeAuthenticated
        } else {
            AccountTransition::AuthenticationLost
        };
        let has_newer_window = account
            .quota_windows
            .iter()
            .any(|window| window.observed_at_ms > command.observed_at_ms);
        if account.generation != command.expected_generation
            || binding.credential_generation != command.expected_credential_generation
            || matches!(
                account.state,
                AccountState::Removed | AccountState::Disabled | AccountState::PendingLogin
            )
            || (command.authenticated && binding.models.is_empty())
            || account.state.transition(transition).is_none()
            || has_newer_window
        {
            insert_routing_event(
                &transaction,
                "stale_quota_observation_ignored",
                Some(&command.account_id),
                Some(&account.pool_id),
                None,
                None,
                json!({
                    "expected_generation": command.expected_generation,
                    "actual_generation": account.generation,
                    "runtime_generation": command.runtime_generation
                }),
                command.observed_at_ms,
            )?;
            transaction.commit()?;
            return Ok(false);
        }

        if command.authenticated && command.snapshot_complete {
            let mut identities = BTreeSet::new();
            let mut window_ids = BTreeSet::new();
            for window in &command.windows {
                validate_text(&window.window_key, "window_key", 128)?;
                validate_text(&window.scope_key, "scope_key", 512)?;
                validate_text(&window.limit_id, "limit_id", 256)?;
                validate_text(&window.dimension, "dimension", 128)?;
                validate_text(&window.source, "source", 128)?;
                validate_text(&window.confidence, "confidence", 64)?;
                validate_optional_text(window.model_family.as_deref(), "model_family", 256)?;
                if !window_ids.insert(window.window_key.clone())
                    || !identities.insert((
                        window.scope_key.clone(),
                        window.limit_id.clone(),
                        window.dimension.clone(),
                    ))
                {
                    return Err(StoreError::InvalidValue(
                        "quota snapshot contains duplicate window identities".to_owned(),
                    ));
                }
            }
        }

        let state = account
            .state
            .transition(transition)
            .ok_or(StoreError::InvariantViolation(
                "validated account transition disappeared".to_owned(),
            ))?;
        let changed = transaction.execute(
            "UPDATE account_identity SET state = ?2, generation = generation + 1, updated_at_ms = ?3
             WHERE account_id = ?1 AND generation = ?4 AND state = ?5",
            rusqlite::params![
                command.account_id,
                state.as_str(),
                command.observed_at_ms,
                sql_u64(account.generation)?,
                account.state.as_str()
            ],
        )?;
        if changed != 1 {
            return Err(StoreError::Conflict(
                "account changed while quota observation was recorded".to_owned(),
            ));
        }

        if command.authenticated && command.snapshot_complete {
            transaction.execute(
                "DELETE FROM quota_window WHERE account_id = ?1",
                [&command.account_id],
            )?;
            for window in command.windows {
                insert_quota_window(&transaction, &command.account_id, window)?;
            }
        }
        let window_count = if command.snapshot_complete {
            transaction.query_row(
                "SELECT count(*) FROM quota_window WHERE account_id = ?1",
                [&command.account_id],
                |row| row.get::<_, u32>(0),
            )?
        } else {
            account.quota_windows.len() as u32
        };
        touch_pool(&transaction, &account.pool_id, command.observed_at_ms)?;
        if command.authenticated {
            wake_waiting_tickets(&transaction, &account.pool_id, command.observed_at_ms)?;
        }
        refresh_pool_wait_state(
            &transaction,
            &account.pool_id,
            "codex/openai/default",
            command.observed_at_ms,
        )?;
        insert_routing_event(
            &transaction,
            "quota_observation_recorded",
            Some(&command.account_id),
            Some(&account.pool_id),
            None,
            None,
            json!({
                "account_id": command.account_id,
                "runtime_generation": command.runtime_generation,
                "authenticated": command.authenticated,
                "snapshot_complete": command.snapshot_complete,
                "window_count": window_count,
                "evidence_hash": command.evidence_hash,
                "issues": command.issue_codes
            }),
            command.observed_at_ms,
        )?;
        transaction.commit()?;
        Ok(true)
    }
}

fn insert_quota_window(
    transaction: &rusqlite::Transaction<'_>,
    account_id: &str,
    window: NewQuotaWindow,
) -> Result<(), StoreError> {
    transaction.execute(
        "INSERT INTO quota_window(window_id, account_id, scope_key, limit_id, dimension,
            model_family, used_percent, reset_at_ms, not_before_ms, source, confidence,
            blocking, observed_at_ms, expires_at_ms, revision)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, 1)",
        rusqlite::params![
            window.window_key,
            account_id,
            window.scope_key,
            window.limit_id,
            window.dimension,
            window.model_family,
            window.used_percent,
            window.reset_at_ms,
            window.not_before_ms,
            window.source,
            window.confidence,
            i64::from(window.blocking),
            window.observed_at_ms,
            window.expires_at_ms
        ],
    )?;
    Ok(())
}
