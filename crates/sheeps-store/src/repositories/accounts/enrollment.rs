use rusqlite::OptionalExtension;
use serde_json::json;
use sheeps_core::accounts::{
    AccountState, AccountTransition, ContinuityMode, DistinctSubjectStatus, quota,
};

use super::{insert_routing_event, load_account, sql_u64, touch_pool, wake_waiting_tickets};
use crate::account_model::{AccountRecord, CompleteEnrollment, EnrollmentResult, SetAccountState};
use crate::error::StoreError;
use crate::repositories::validate_optional_text;
use crate::validation::{json_text, validate_text, validate_timestamp};
use crate::writer::Store;

impl Store {
    /// Moves an enrollment into a non-selectable login state and fences probes.
    pub fn begin_login(
        &mut self,
        account_id: &str,
        actor: &str,
        now_ms: i64,
    ) -> Result<EnrollmentResult, StoreError> {
        validate_text(actor, "actor", 256)?;
        validate_timestamp(now_ms, "now_ms")?;
        let transaction = self.transaction()?;
        let account = load_account(&transaction, account_id)?;
        if account
            .state
            .transition(AccountTransition::LoginStarted)
            .is_none()
        {
            return Err(StoreError::Conflict(
                "disabled or removed accounts cannot log in".to_owned(),
            ));
        }
        let binding = account
            .binding
            .clone()
            .ok_or(StoreError::NotFound("engine binding"))?;
        let generation = account.generation.saturating_add(1);
        let changed = transaction.execute(
            "UPDATE account_identity SET state = 'pending_login', generation = ?2, updated_at_ms = ?3
             WHERE account_id = ?1 AND generation = ?4 AND state = ?5",
            rusqlite::params![
                account_id,
                sql_u64(generation)?,
                now_ms,
                sql_u64(account.generation)?,
                account.state.as_str()
            ],
        )?;
        if changed != 1 {
            return Err(StoreError::Conflict(
                "account changed while login was starting".to_owned(),
            ));
        }
        let credential_generation = binding.credential_generation.saturating_add(1);
        transaction.execute(
            "UPDATE engine_binding
             SET credential_generation = ?2, updated_at_ms = ?3
             WHERE account_id = ?1 AND credential_generation = ?4",
            rusqlite::params![
                account_id,
                sql_u64(credential_generation)?,
                now_ms,
                sql_u64(binding.credential_generation)?
            ],
        )?;
        transaction.execute(
            "DELETE FROM routing_probe_lease WHERE scope_key = ?1",
            [quota::probe_scope_key(account_id)],
        )?;
        touch_pool(&transaction, &account.pool_id, now_ms)?;
        insert_routing_event(
            &transaction,
            "account_login_started",
            Some(account_id),
            Some(&account.pool_id),
            None,
            None,
            json!({"account_id": account_id, "actor": actor, "generation": generation}),
            now_ms,
        )?;
        transaction.commit()?;
        Ok(EnrollmentResult {
            account_id: account_id.to_owned(),
            expected_generation: generation,
            pool_id: account.pool_id,
            engine_home: binding.engine_home,
        })
    }

    /// Records a failed/cancelled login without making the account selectable.
    pub fn fail_login(
        &mut self,
        account_id: &str,
        expected_generation: u64,
        actor: &str,
        now_ms: i64,
    ) -> Result<bool, StoreError> {
        validate_text(actor, "actor", 256)?;
        validate_timestamp(now_ms, "now_ms")?;
        let transaction = self.transaction()?;
        let account = load_account(&transaction, account_id)?;
        if account.generation != expected_generation
            || account
                .state
                .transition(AccountTransition::LoginFailed)
                .is_none()
        {
            insert_routing_event(
                &transaction,
                "stale_login_result_ignored",
                Some(account_id),
                Some(&account.pool_id),
                None,
                None,
                json!({"expected_generation": expected_generation, "actual_generation": account.generation}),
                now_ms,
            )?;
            transaction.commit()?;
            return Ok(false);
        }
        let changed = transaction.execute(
            "UPDATE account_identity SET state = 'needs_auth', generation = generation + 1,
                updated_at_ms = ?2
             WHERE account_id = ?1 AND generation = ?3 AND state = 'pending_login'",
            rusqlite::params![account_id, now_ms, sql_u64(expected_generation)?],
        )?;
        if changed != 1 {
            return Err(StoreError::Conflict(
                "account changed while login failure was recorded".to_owned(),
            ));
        }
        insert_routing_event(
            &transaction,
            "account_login_failed",
            Some(account_id),
            Some(&account.pool_id),
            None,
            None,
            json!({"account_id": account_id, "actor": actor, "reason": "login_incomplete"}),
            now_ms,
        )?;
        transaction.commit()?;
        Ok(true)
    }

    /// Completes enrollment only if generation, credential and subject CAS all match.
    pub fn complete_enrollment(&mut self, command: CompleteEnrollment) -> Result<bool, StoreError> {
        validate_timestamp(command.updated_at_ms, "updated_at_ms")?;
        validate_text(&command.runtime_generation, "runtime_generation", 128)?;
        validate_text(&command.cli_version, "cli_version", 128)?;
        validate_text(&command.protocol_version, "protocol_version", 128)?;
        validate_optional_text(command.subject_hmac.as_deref(), "subject_hmac", 256)?;
        if command.credential_generation == 0 {
            return Err(StoreError::InvalidValue(
                "credential generation must be positive".to_owned(),
            ));
        }
        if command.continuity_mode != ContinuityMode::OpaqueCli {
            return Err(StoreError::InvalidValue(
                "only opaque_cli continuity is qualified for enrollment".to_owned(),
            ));
        }
        let transaction = self.transaction()?;
        let account = load_account(&transaction, &command.account_id)?;
        let binding = account
            .binding
            .clone()
            .ok_or(StoreError::NotFound("engine binding"))?;
        let transition = if command.authenticated {
            AccountTransition::LoginSucceeded
        } else {
            AccountTransition::LoginFailed
        };
        if account.generation != command.expected_generation
            || binding.credential_generation != command.expected_credential_generation
            || account.subject_hmac != command.expected_subject_hmac
            || account.state.transition(transition).is_none()
        {
            insert_routing_event(
                &transaction,
                "stale_enrollment_ignored",
                Some(&command.account_id),
                Some(&account.pool_id),
                None,
                None,
                json!({
                    "expected_generation": command.expected_generation,
                    "actual_generation": account.generation,
                    "expected_credential_generation": command.expected_credential_generation,
                    "runtime_generation": command.runtime_generation
                }),
                command.updated_at_ms,
            )?;
            transaction.commit()?;
            return Ok(false);
        }

        let distinct_subject_status = if let Some(subject_hmac) = command.subject_hmac.as_deref() {
            let duplicate: Option<String> = transaction
                .query_row(
                    "SELECT account_id FROM account_identity
                     WHERE engine = ?1 AND provider = ?2 AND subject_hmac = ?3
                       AND account_id <> ?4 AND removed_at_ms IS NULL LIMIT 1",
                    rusqlite::params![
                        account.engine,
                        account.provider,
                        subject_hmac,
                        command.account_id
                    ],
                    |row| row.get(0),
                )
                .optional()?;
            if duplicate.is_some() {
                DistinctSubjectStatus::SuspectedDuplicate
            } else if command.distinct_subject_status == DistinctSubjectStatus::Confirmed {
                DistinctSubjectStatus::Confirmed
            } else {
                DistinctSubjectStatus::Unknown
            }
        } else {
            DistinctSubjectStatus::Unknown
        };
        let state = account
            .state
            .transition(transition)
            .ok_or(StoreError::InvariantViolation(
                "validated account transition disappeared".to_owned(),
            ))?;
        let changed = transaction.execute(
            "UPDATE account_identity SET state = ?2, generation = generation + 1,
                distinct_subject_status = ?3, subject_hmac = ?4, updated_at_ms = ?5
             WHERE account_id = ?1 AND generation = ?6 AND state = 'pending_login'
               AND subject_hmac IS ?7",
            rusqlite::params![
                command.account_id,
                state.as_str(),
                distinct_subject_status.as_str(),
                command.subject_hmac,
                command.updated_at_ms,
                sql_u64(command.expected_generation)?,
                command.expected_subject_hmac
            ],
        )?;
        if changed != 1 {
            return Err(StoreError::Conflict(
                "account subject or generation changed during enrollment".to_owned(),
            ));
        }
        let binding_changed = transaction.execute(
            "UPDATE engine_binding SET cli_version = ?2, protocol_version = ?3,
                credential_generation = ?4, capabilities_json = ?5, continuity_mode = ?6,
                updated_at_ms = ?7
             WHERE account_id = ?1 AND credential_generation = ?8",
            rusqlite::params![
                command.account_id,
                command.cli_version,
                command.protocol_version,
                sql_u64(command.credential_generation)?,
                json_text(&json!({"models": command.models}))?,
                command.continuity_mode.as_str(),
                command.updated_at_ms,
                sql_u64(command.expected_credential_generation)?
            ],
        )?;
        if binding_changed != 1 {
            return Err(StoreError::Conflict(
                "credential generation changed during enrollment".to_owned(),
            ));
        }
        touch_pool(&transaction, &account.pool_id, command.updated_at_ms)?;
        if command.authenticated {
            wake_waiting_tickets(&transaction, &account.pool_id, command.updated_at_ms)?;
        }
        insert_routing_event(
            &transaction,
            "account_enrollment_completed",
            Some(&command.account_id),
            Some(&account.pool_id),
            None,
            None,
            json!({
                "account_id": command.account_id,
                "runtime_generation": command.runtime_generation,
                "credential_generation": command.credential_generation,
                "authenticated": command.authenticated,
                "distinct_subject_status": distinct_subject_status.as_str(),
                "model_count": command.models.len(),
                "continuity_mode": command.continuity_mode.as_str()
            }),
            command.updated_at_ms,
        )?;
        transaction.commit()?;
        Ok(true)
    }

    pub fn set_account_state(
        &mut self,
        command: SetAccountState,
    ) -> Result<AccountRecord, StoreError> {
        validate_text(&command.actor, "actor", 256)?;
        validate_timestamp(command.updated_at_ms, "updated_at_ms")?;
        if !matches!(
            command.transition,
            AccountTransition::Disabled | AccountTransition::Enabled
        ) {
            return Err(StoreError::InvalidValue(
                "only disable and enable account transitions are allowed".to_owned(),
            ));
        }
        let transaction = self.transaction()?;
        let account = load_account(&transaction, &command.account_id)?;
        if account.generation != command.expected_generation {
            return Err(StoreError::Conflict(
                "account generation changed".to_owned(),
            ));
        }
        if command.transition == AccountTransition::Enabled
            && account
                .binding
                .as_ref()
                .is_none_or(|binding| binding.models.is_empty())
        {
            return Err(StoreError::Conflict(
                "disabled account has no qualified binding to enable".to_owned(),
            ));
        }
        let state = account
            .state
            .transition(command.transition)
            .ok_or_else(|| {
                StoreError::Conflict(format!(
                    "account transition {} is not allowed from {}",
                    command.transition.as_str(),
                    account.state.as_str()
                ))
            })?;
        let changed = transaction.execute(
            "UPDATE account_identity SET state = ?2, generation = generation + 1, updated_at_ms = ?3
             WHERE account_id = ?1 AND generation = ?4 AND state = ?5",
            rusqlite::params![
                command.account_id,
                state.as_str(),
                command.updated_at_ms,
                sql_u64(account.generation)?,
                account.state.as_str()
            ],
        )?;
        if changed != 1 {
            return Err(StoreError::Conflict(
                "account changed during state transition".to_owned(),
            ));
        }
        touch_pool(&transaction, &account.pool_id, command.updated_at_ms)?;
        wake_waiting_tickets(&transaction, &account.pool_id, command.updated_at_ms)?;
        insert_routing_event(
            &transaction,
            "account_state_changed",
            Some(&command.account_id),
            Some(&account.pool_id),
            None,
            None,
            json!({
                "account_id": command.account_id,
                "from": account.state.as_str(),
                "to": state.as_str(),
                "actor": command.actor
            }),
            command.updated_at_ms,
        )?;
        transaction.commit()?;
        load_account(self.connection(), &command.account_id)
    }

    pub fn remove_account(
        &mut self,
        account_id: &str,
        expected_generation: u64,
        actor: &str,
        now_ms: i64,
    ) -> Result<AccountRecord, StoreError> {
        validate_text(actor, "actor", 256)?;
        validate_timestamp(now_ms, "now_ms")?;
        let transaction = self.transaction()?;
        let account = load_account(&transaction, account_id)?;
        if account.generation != expected_generation {
            return Err(StoreError::Conflict(
                "account generation changed".to_owned(),
            ));
        }
        if account.state != AccountState::Removed {
            if account
                .state
                .transition(AccountTransition::Removed)
                .is_none()
            {
                return Err(StoreError::Conflict(
                    "account removal transition is not allowed".to_owned(),
                ));
            }
            let changed = transaction.execute(
                "UPDATE account_identity SET state = 'removed', generation = generation + 1,
                    removed_at_ms = ?2, updated_at_ms = ?2
                 WHERE account_id = ?1 AND generation = ?3 AND state = ?4",
                rusqlite::params![
                    account_id,
                    now_ms,
                    sql_u64(expected_generation)?,
                    account.state.as_str()
                ],
            )?;
            if changed != 1 {
                return Err(StoreError::Conflict(
                    "account changed during removal".to_owned(),
                ));
            }
            transaction.execute(
                "DELETE FROM routing_probe_lease WHERE scope_key = ?1",
                [quota::probe_scope_key(account_id)],
            )?;
            touch_pool(&transaction, &account.pool_id, now_ms)?;
            wake_waiting_tickets(&transaction, &account.pool_id, now_ms)?;
        }
        insert_routing_event(
            &transaction,
            "account_removed",
            Some(account_id),
            Some(&account.pool_id),
            None,
            None,
            json!({"account_id": account_id, "actor": actor, "upstream_revoked": false}),
            now_ms,
        )?;
        transaction.commit()?;
        load_account(self.connection(), account_id)
    }
}
