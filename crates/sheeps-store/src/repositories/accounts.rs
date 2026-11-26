use rusqlite::{Connection, OptionalExtension};
use serde_json::{Value, json};
use sheeps_core::accounts::{
    AccountCandidate, AccountState, AccountView, ContinuityMode, DistinctSubjectStatus,
    EngineBinding, QuotaWindow, ReservationView, RouteDecision, WaitReason, quota, routing,
};
use ulid::Ulid;

use crate::account_model::*;
use crate::error::StoreError;
use crate::repositories::{require_row, validate_optional_text};
use crate::validation::{json_text, parse_json, payload_hash, validate_text, validate_timestamp};
use crate::writer::Store;

const ACCOUNT_COLUMNS: &str = "a.account_id, a.engine, a.provider, a.label, a.state,
    m.priority, a.generation, a.distinct_subject_status, a.subject_hmac,
    a.created_at_ms, a.updated_at_ms, a.removed_at_ms,
    m.pool_id, m.max_concurrency, m.workspace_scopes_json, m.quota_scopes_json";

fn row_u64(row: &rusqlite::Row<'_>, index: usize) -> rusqlite::Result<u64> {
    row.get::<_, i64>(index).map(|value| value as u64)
}

fn sql_u64(value: u64) -> Result<i64, StoreError> {
    i64::try_from(value)
        .map_err(|_| StoreError::InvalidValue("integer exceeds sqlite range".to_owned()))
}

struct ActiveRoute {
    lease_id: String,
    account_id: String,
    fencing_token: u64,
    selection_cycle: u64,
    route_id: String,
    pool_id: String,
    model: String,
    model_family: Option<String>,
    tier: Option<String>,
    workspace: String,
    continuity_mode: ContinuityMode,
    owner: String,
    reserved_tokens: u64,
    reserved_spend_micros: u64,
}

fn account_state(raw: &str) -> Result<AccountState, StoreError> {
    AccountState::parse(raw).ok_or(StoreError::Corrupt)
}

fn subject_status(raw: &str) -> Result<DistinctSubjectStatus, StoreError> {
    DistinctSubjectStatus::parse(raw).ok_or(StoreError::Corrupt)
}

fn continuity_mode(raw: &str) -> Result<ContinuityMode, StoreError> {
    ContinuityMode::parse(raw).ok_or(StoreError::Corrupt)
}

fn wait_reason(raw: &str) -> Result<WaitReason, StoreError> {
    WaitReason::parse(raw).ok_or(StoreError::Corrupt)
}

fn parse_string_list(raw: &str, field: &str) -> Result<Vec<String>, StoreError> {
    let value: serde_json::Value = parse_json(raw, field)?;
    let values = value
        .as_array()
        .ok_or(StoreError::Corrupt)?
        .iter()
        .map(|item| item.as_str().map(str::to_owned).ok_or(StoreError::Corrupt))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(values)
}

fn load_binding(
    connection: &Connection,
    account_id: &str,
) -> Result<Option<EngineBinding>, StoreError> {
    let row = connection
        .query_row(
            "SELECT account_id, cli_version, protocol_version, credential_ref, engine_home,
                endpoint_scope, credential_generation, capabilities_json, continuity_mode
             FROM engine_binding WHERE account_id = ?1",
            [account_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row_u64(row, 6)?,
                    row.get::<_, String>(7)?,
                    row.get::<_, String>(8)?,
                ))
            },
        )
        .optional()?;
    let Some(row) = row else {
        return Ok(None);
    };
    let capabilities: serde_json::Value = parse_json(&row.7, "binding capabilities")?;
    let models = capabilities
        .get("models")
        .and_then(Value::as_array)
        .ok_or(StoreError::Corrupt)?
        .iter()
        .map(|model| model.as_str().map(str::to_owned).ok_or(StoreError::Corrupt))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Some(EngineBinding {
        account_id: row.0,
        cli_version: row.1,
        protocol_version: row.2,
        credential_ref: row.3,
        engine_home: row.4,
        endpoint_scope: row.5,
        credential_generation: row.6,
        models,
        continuity_mode: continuity_mode(&row.8)?,
    }))
}

fn load_quota_windows(
    connection: &Connection,
    account_id: &str,
) -> Result<Vec<QuotaWindow>, StoreError> {
    let mut statement = connection.prepare(
        "SELECT window_id, account_id, scope_key, limit_id, dimension, model_family,
            used_percent, reset_at_ms, not_before_ms, source, confidence, blocking,
            observed_at_ms, expires_at_ms, revision
         FROM quota_window WHERE account_id = ?1
         ORDER BY scope_key, limit_id, dimension",
    )?;
    let rows = statement
        .query_map([account_id], |row| {
            Ok(QuotaWindow {
                window_id: row.get(0)?,
                account_id: row.get(1)?,
                scope_key: row.get(2)?,
                limit_id: row.get(3)?,
                dimension: row.get(4)?,
                model_family: row.get(5)?,
                used_percent: row.get(6)?,
                reset_at_ms: row.get(7)?,
                not_before_ms: row.get(8)?,
                source: row.get(9)?,
                confidence: row.get(10)?,
                blocking: row.get::<_, i64>(11)? != 0,
                observed_at_ms: row.get(12)?,
                expires_at_ms: row.get(13)?,
                revision: row_u64(row, 14)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

fn load_reservations(
    connection: &Connection,
    account_id: &str,
) -> Result<ReservationView, StoreError> {
    let row = connection
        .query_row(
            "SELECT count(*), COALESCE(sum(reserved_tokens), 0)
             FROM account_lease WHERE account_id = ?1 AND released_at_ms IS NULL",
            [account_id],
            |row| Ok((row.get::<_, u32>(0)?, row_u64(row, 1)?)),
        )
        .optional()?
        .unwrap_or((0, 0));
    Ok(ReservationView {
        account_id: account_id.to_owned(),
        active_concurrency: row.0,
        reserved_tokens: row.1,
    })
}

pub(crate) fn load_account(
    connection: &Connection,
    account_id: &str,
) -> Result<AccountRecord, StoreError> {
    let base = connection
        .query_row(
            &format!(
                "SELECT {ACCOUNT_COLUMNS} FROM account_identity a
                JOIN pool_membership m ON m.account_id = a.account_id
                WHERE a.account_id = ?1"
            ),
            [account_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, i32>(5)?,
                    row_u64(row, 6)?,
                    row.get::<_, String>(7)?,
                    row.get::<_, Option<String>>(8)?,
                    row.get::<_, i64>(9)?,
                    row.get::<_, i64>(10)?,
                    row.get::<_, Option<i64>>(11)?,
                    row.get::<_, String>(12)?,
                    row.get::<_, u32>(13)?,
                    row.get::<_, String>(14)?,
                    row.get::<_, String>(15)?,
                ))
            },
        )
        .optional()?
        .ok_or(StoreError::NotFound("account"))?;
    let binding = load_binding(connection, account_id)?;
    let quota_windows = load_quota_windows(connection, account_id)?;
    let reservations = load_reservations(connection, account_id)?;
    Ok(AccountRecord {
        account_id: base.0,
        engine: base.1,
        provider: base.2,
        label: base.3,
        state: account_state(&base.4)?,
        priority: base.5,
        max_concurrency: base.13,
        generation: base.6,
        distinct_subject_status: subject_status(&base.7)?,
        subject_hmac: base.8,
        workspace_scopes: parse_string_list(&base.14, "workspace scopes")?,
        quota_scopes: parse_string_list(&base.15, "quota scopes")?,
        binding,
        quota_windows,
        active_leases: reservations.active_concurrency,
        reserved_tokens: reservations.reserved_tokens,
        created_at_ms: base.9,
        updated_at_ms: base.10,
        removed_at_ms: base.11,
        pool_id: base.12,
    })
}

pub(crate) fn load_pool(
    connection: &Connection,
    pool_id: &str,
) -> Result<AccountPoolRecord, StoreError> {
    connection
        .query_row(
            "SELECT pool_id, engine, provider, policy_version, selection_cycle, generation,
                created_at_ms, updated_at_ms FROM account_pool WHERE pool_id = ?1",
            [pool_id],
            |row| {
                Ok(AccountPoolRecord {
                    pool_id: row.get(0)?,
                    engine: row.get(1)?,
                    provider: row.get(2)?,
                    policy_version: row.get(3)?,
                    selection_cycle: row_u64(row, 4)?,
                    generation: row_u64(row, 5)?,
                    created_at_ms: row.get(6)?,
                    updated_at_ms: row.get(7)?,
                })
            },
        )
        .optional()
        .map_err(StoreError::from_sqlite)
        .and_then(|row| require_row(row, "account pool"))
}

pub(crate) fn list_pool_accounts(
    connection: &Connection,
    pool_id: &str,
) -> Result<Vec<AccountRecord>, StoreError> {
    let mut statement = connection.prepare(
        "SELECT a.account_id FROM account_identity a
         JOIN pool_membership m ON m.account_id = a.account_id
         WHERE m.pool_id = ?1 ORDER BY m.priority, a.account_id",
    )?;
    let ids = statement
        .query_map([pool_id], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    ids.iter()
        .map(|account_id| load_account(connection, account_id))
        .collect()
}

pub(crate) fn map_wait_ticket(row: &rusqlite::Row<'_>) -> rusqlite::Result<WaitTicketRecord> {
    let admission: AdmitRoute = serde_json::from_value(
        parse_json(&row.get::<_, String>(7)?, "wait request")
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
    )
    .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?;
    let candidates = parse_string_list(&row.get::<_, String>(6)?, "wait candidates")
        .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?;
    Ok(WaitTicketRecord {
        ticket_id: row.get(0)?,
        run_id: row.get(1)?,
        step_id: row.get(2)?,
        pool_id: row.get(3)?,
        reason: wait_reason(&row.get::<_, String>(4)?)
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
        state: row.get(5)?,
        candidate_accounts: candidates,
        request: admission.request,
        owner: admission.owner,
        reserved_tokens: admission.reserved_tokens,
        reserved_spend_micros: admission.reserved_spend_micros,
        lease_ttl_ms: admission.lease_ttl_ms,
        wake_at_ms: row.get(8)?,
        queue_priority: row.get(9)?,
        queued_at_ms: row.get(10)?,
        updated_at_ms: row.get(11)?,
        generation: row_u64(row, 12)?,
        probe_count: row.get(13)?,
        admitted_route_id: row.get(14)?,
    })
}

fn load_wait_ticket(
    connection: &Connection,
    ticket_id: &str,
) -> Result<WaitTicketRecord, StoreError> {
    connection
        .query_row(
            "SELECT ticket_id, run_id, step_id, pool_id, reason, state,
                candidate_accounts_json, request_json, wake_at_ms, queue_priority,
                queued_at_ms, updated_at_ms, generation, probe_count, admitted_route_id
             FROM wait_ticket WHERE ticket_id = ?1",
            [ticket_id],
            map_wait_ticket,
        )
        .optional()
        .map_err(StoreError::from_sqlite)
        .and_then(|row| require_row(row, "wait ticket"))
}

fn existing_wait_ticket(
    connection: &Connection,
    run_id: &str,
    step_id: &str,
) -> Result<Option<WaitTicketRecord>, StoreError> {
    connection
        .query_row(
            "SELECT ticket_id, run_id, step_id, pool_id, reason, state,
                candidate_accounts_json, request_json, wake_at_ms, queue_priority,
                queued_at_ms, updated_at_ms, generation, probe_count, admitted_route_id
             FROM wait_ticket WHERE run_id = ?1 AND step_id = ?2",
            [run_id, step_id],
            map_wait_ticket,
        )
        .optional()
        .map_err(StoreError::from_sqlite)
}

#[allow(clippy::too_many_arguments)]
fn insert_routing_event(
    connection: &Connection,
    kind: &str,
    account_id: Option<&str>,
    pool_id: Option<&str>,
    run_id: Option<&str>,
    ticket_id: Option<&str>,
    payload: Value,
    occurred_at_ms: i64,
) -> Result<i64, StoreError> {
    validate_text(kind, "routing event kind", 128)?;
    validate_timestamp(occurred_at_ms, "occurred_at_ms")?;
    let hash = payload_hash(&payload)?;
    connection.execute(
        "INSERT INTO routing_event(routing_event_id, account_id, pool_id, run_id, ticket_id,
            kind, payload_json, payload_hash, occurred_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        rusqlite::params![
            Ulid::new().to_string(),
            account_id,
            pool_id,
            run_id,
            ticket_id,
            kind,
            json_text(&payload)?,
            hash.as_str(),
            occurred_at_ms
        ],
    )?;
    Ok(connection.last_insert_rowid())
}

fn touch_pool(connection: &Connection, pool_id: &str, now_ms: i64) -> Result<u64, StoreError> {
    connection.execute(
        "UPDATE account_pool SET generation = generation + 1, updated_at_ms = ?2
         WHERE pool_id = ?1",
        rusqlite::params![pool_id, now_ms],
    )?;
    Ok(connection.query_row(
        "SELECT generation FROM account_pool WHERE pool_id = ?1",
        [pool_id],
        |row| row_u64(row, 0),
    )?)
}

fn refresh_pool_wait_state(
    connection: &Connection,
    pool_id: &str,
    eligibility_class: &str,
    now_ms: i64,
) -> Result<(), StoreError> {
    connection.execute(
        "INSERT INTO pool_wait_state(pool_id, eligibility_class, generation, next_check_at_ms, updated_at_ms)
         VALUES (?1, ?2, 1, NULL, ?3)
         ON CONFLICT(pool_id) DO UPDATE SET
            eligibility_class = excluded.eligibility_class,
            generation = pool_wait_state.generation + 1,
            updated_at_ms = excluded.updated_at_ms",
        rusqlite::params![pool_id, eligibility_class, now_ms],
    )?;
    connection.execute(
        "UPDATE pool_wait_state
         SET next_check_at_ms = (
            SELECT min(wake_at_ms) FROM wait_ticket
            WHERE pool_id = ?1 AND state = 'waiting' AND wake_at_ms IS NOT NULL
         )
         WHERE pool_id = ?1",
        [pool_id],
    )?;
    Ok(())
}

fn wake_waiting_tickets(
    connection: &Connection,
    pool_id: &str,
    now_ms: i64,
) -> Result<(), StoreError> {
    connection.execute(
        "UPDATE wait_ticket
         SET wake_at_ms = CASE WHEN wake_at_ms IS NULL THEN ?2 ELSE min(wake_at_ms, ?2) END,
             generation = generation + 1, updated_at_ms = ?2
         WHERE pool_id = ?1 AND state = 'waiting'
           AND reason IN ('capacity', 'required_account', 'blocked_resume')",
        rusqlite::params![pool_id, now_ms],
    )?;
    refresh_pool_wait_state(connection, pool_id, "codex/openai/default", now_ms)
}

fn validate_new_account(command: &NewAccount) -> Result<(), StoreError> {
    validate_text(&command.account_id, "account_id", 128)?;
    validate_text(&command.engine, "engine", 64)?;
    validate_text(&command.provider, "provider", 64)?;
    validate_text(&command.label, "label", 128)?;
    validate_text(&command.credential_ref, "credential_ref", 256)?;
    validate_text(&command.engine_home, "engine_home", 4096)?;
    validate_text(&command.endpoint_scope, "endpoint_scope", 512)?;
    validate_timestamp(command.created_at_ms, "created_at_ms")?;
    if command.engine != sheeps_core::accounts::ENGINE_CODEX
        || command.provider != sheeps_core::accounts::PROVIDER_OPENAI
    {
        return Err(StoreError::InvalidValue(
            "only the codex/openai account pool is supported".to_owned(),
        ));
    }
    if command.workspace_scopes.is_empty() {
        return Err(StoreError::InvalidValue(
            "at least one authorized workspace is required".to_owned(),
        ));
    }
    Ok(())
}

impl Store {
    /// Creates a pending enrollment and its single-writer pool atomically.
    pub fn create_account(&mut self, command: NewAccount) -> Result<EnrollmentResult, StoreError> {
        validate_new_account(&command)?;
        let transaction = self.transaction()?;
        let existing_pool_id: Option<String> = transaction
            .query_row(
                "SELECT pool_id FROM account_pool WHERE engine = ?1 AND provider = ?2",
                [&command.engine, &command.provider],
                |row| row.get(0),
            )
            .optional()?;
        let is_new_pool = existing_pool_id.is_none();
        let pool_id = existing_pool_id.unwrap_or_else(|| format!("pool_{}", Ulid::new()));
        if is_new_pool {
            transaction.execute(
                "INSERT INTO account_pool(pool_id, engine, provider, policy_version,
                    selection_cycle, generation, created_at_ms, updated_at_ms)
                 VALUES (?1, ?2, ?3, 'account-routing-v1', 0, 1, ?4, ?4)",
                rusqlite::params![
                    pool_id,
                    command.engine,
                    command.provider,
                    command.created_at_ms
                ],
            )?;
        }
        transaction.execute(
            "INSERT INTO account_identity(account_id, engine, provider, label, state, priority,
                generation, distinct_subject_status, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, 'pending_login', ?5, 1, 'unknown', ?6, ?6)",
            rusqlite::params![
                command.account_id,
                command.engine,
                command.provider,
                command.label,
                command.priority,
                command.created_at_ms
            ],
        )?;
        transaction.execute(
            "INSERT INTO engine_binding(account_id, cli_version, protocol_version, credential_ref,
                engine_home, endpoint_scope, credential_generation, capabilities_json,
                continuity_mode, updated_at_ms)
             VALUES (?1, 'unknown', 'unqualified', ?2, ?3, ?4, 1, ?5, 'opaque_cli', ?6)",
            rusqlite::params![
                command.account_id,
                command.credential_ref,
                command.engine_home,
                command.endpoint_scope,
                json_text(&json!({"models": []}))?,
                command.created_at_ms
            ],
        )?;
        transaction.execute(
            "INSERT INTO pool_membership(pool_id, account_id, priority, max_concurrency,
                workspace_scopes_json, quota_scopes_json, created_at_ms)
             VALUES (?1, ?2, ?3, 1, ?4, ?5, ?6)",
            rusqlite::params![
                pool_id,
                command.account_id,
                command.priority,
                json_text(&command.workspace_scopes)?,
                json_text(&command.quota_scopes)?,
                command.created_at_ms
            ],
        )?;
        touch_pool(&transaction, &pool_id, command.created_at_ms)?;
        wake_waiting_tickets(&transaction, &pool_id, command.created_at_ms)?;
        insert_routing_event(
            &transaction,
            "account_enrollment_created",
            Some(&command.account_id),
            Some(&pool_id),
            None,
            None,
            json!({
                "account_id": command.account_id,
                "pool_id": pool_id,
                "engine": command.engine,
                "provider": command.provider,
                "priority": command.priority,
                "policy_version": "account-routing-v1"
            }),
            command.created_at_ms,
        )?;
        transaction.commit()?;
        Ok(EnrollmentResult {
            account_id: command.account_id,
            expected_generation: 1,
            pool_id,
            engine_home: command.engine_home,
        })
    }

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
        if account.state == AccountState::Removed {
            return Err(StoreError::Conflict(
                "removed account cannot log in".to_owned(),
            ));
        }
        let generation = account.generation.saturating_add(1);
        transaction.execute(
            "UPDATE account_identity SET state = 'pending_login', generation = ?2, updated_at_ms = ?3
             WHERE account_id = ?1",
            rusqlite::params![account_id, sql_u64(generation)?, now_ms],
        )?;
        transaction.execute(
            "UPDATE engine_binding SET credential_generation = credential_generation + 1, updated_at_ms = ?2
             WHERE account_id = ?1",
            rusqlite::params![account_id, now_ms],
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
            engine_home: account
                .binding
                .map(|binding| binding.engine_home)
                .unwrap_or_default(),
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
        let transaction = self.transaction()?;
        let account = load_account(&transaction, account_id)?;
        if account.generation != expected_generation || account.state == AccountState::Removed {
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
        transaction.execute(
            "UPDATE account_identity SET state = 'needs_auth', generation = generation + 1,
                updated_at_ms = ?2 WHERE account_id = ?1",
            rusqlite::params![account_id, now_ms],
        )?;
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

    /// Completes enrollment only if no disable/remove/newer login won the race.
    pub fn complete_enrollment(&mut self, command: CompleteEnrollment) -> Result<bool, StoreError> {
        validate_timestamp(command.updated_at_ms, "updated_at_ms")?;
        validate_text(&command.runtime_generation, "runtime_generation", 128)?;
        let transaction = self.transaction()?;
        let account = load_account(&transaction, &command.account_id)?;
        if account.generation != command.expected_generation
            || account.state == AccountState::Removed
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
                        account.account_id
                    ],
                    |row| row.get(0),
                )
                .optional()?;
            if duplicate.is_some() {
                DistinctSubjectStatus::SuspectedDuplicate
            } else {
                DistinctSubjectStatus::Unknown
            }
        } else {
            DistinctSubjectStatus::Unknown
        };

        let state = if account.state == AccountState::Disabled {
            AccountState::Disabled
        } else if command.authenticated {
            AccountState::Ready
        } else {
            AccountState::NeedsAuth
        };
        transaction.execute(
            "UPDATE account_identity SET state = ?2, generation = generation + 1,
                distinct_subject_status = ?3, subject_hmac = ?4, updated_at_ms = ?5
             WHERE account_id = ?1",
            rusqlite::params![
                command.account_id,
                state.as_str(),
                distinct_subject_status.as_str(),
                command.subject_hmac,
                command.updated_at_ms
            ],
        )?;
        transaction.execute(
            "UPDATE engine_binding SET cli_version = ?2, protocol_version = ?3,
                credential_generation = ?4, capabilities_json = ?5, continuity_mode = ?6,
                updated_at_ms = ?7 WHERE account_id = ?1",
            rusqlite::params![
                command.account_id,
                command.cli_version,
                command.protocol_version,
                sql_u64(command.credential_generation)?,
                json_text(&json!({"models": command.models}))?,
                command.continuity_mode.as_str(),
                command.updated_at_ms
            ],
        )?;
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
        let transaction = self.transaction()?;
        let account = load_account(&transaction, &command.account_id)?;
        if account.generation != command.expected_generation {
            return Err(StoreError::Conflict(
                "account generation changed".to_owned(),
            ));
        }
        if account.state == AccountState::Removed || command.state == AccountState::Removed {
            return Err(StoreError::Conflict(
                "use remove_account for the removal tombstone".to_owned(),
            ));
        }
        let state = if command.state == AccountState::Ready
            && account
                .binding
                .as_ref()
                .is_none_or(|binding| binding.models.is_empty())
        {
            AccountState::NeedsAuth
        } else {
            command.state
        };
        transaction.execute(
            "UPDATE account_identity SET state = ?2, generation = generation + 1, updated_at_ms = ?3
             WHERE account_id = ?1",
            rusqlite::params![command.account_id, state.as_str(), command.updated_at_ms],
        )?;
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
        let transaction = self.transaction()?;
        let account = load_account(&transaction, account_id)?;
        if account.generation != expected_generation {
            return Err(StoreError::Conflict(
                "account generation changed".to_owned(),
            ));
        }
        if account.state != AccountState::Removed {
            transaction.execute(
                "UPDATE account_identity SET state = 'removed', generation = generation + 1,
                    removed_at_ms = ?2, updated_at_ms = ?2 WHERE account_id = ?1",
                rusqlite::params![account_id, now_ms],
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

    /// Atomically persists one structured quota observation with revision CAS.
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
        if account.generation != command.expected_generation
            || binding.credential_generation != command.expected_credential_generation
            || account.state == AccountState::Removed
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

        let window_count = command.windows.len();
        let observed_availability = command.authenticated
            && (command.windows.is_empty()
                || command
                    .windows
                    .iter()
                    .any(|window| window.blocking_known && !window.blocking));
        if !command.authenticated {
            transaction.execute(
                "UPDATE account_identity SET state = CASE WHEN state = 'disabled' THEN state ELSE 'needs_auth' END,
                    generation = generation + 1, updated_at_ms = ?2 WHERE account_id = ?1",
                rusqlite::params![command.account_id, command.observed_at_ms],
            )?;
        } else {
            transaction.execute(
                "UPDATE account_identity SET state = CASE WHEN state = 'disabled' THEN state ELSE 'ready' END,
                    generation = generation + 1, updated_at_ms = ?2 WHERE account_id = ?1",
                rusqlite::params![command.account_id, command.observed_at_ms],
            )?;
            for window in command.windows {
                validate_text(&window.scope_key, "scope_key", 512)?;
                validate_text(&window.limit_id, "limit_id", 256)?;
                validate_text(&window.dimension, "dimension", 128)?;
                validate_text(&window.source, "source", 128)?;
                validate_text(&window.confidence, "confidence", 64)?;
                validate_optional_text(window.model_family.as_deref(), "model_family", 256)?;
                transaction.execute(
                    "INSERT INTO quota_window(window_id, account_id, scope_key, limit_id, dimension,
                        model_family, used_percent, reset_at_ms, not_before_ms, source, confidence,
                        blocking, observed_at_ms, expires_at_ms, revision)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, 1)
                     ON CONFLICT(account_id, scope_key, limit_id, dimension) DO UPDATE SET
                        model_family = COALESCE(excluded.model_family, quota_window.model_family),
                        used_percent = COALESCE(excluded.used_percent, quota_window.used_percent),
                        reset_at_ms = COALESCE(excluded.reset_at_ms, quota_window.reset_at_ms),
                        not_before_ms = COALESCE(excluded.not_before_ms, quota_window.not_before_ms),
                        source = excluded.source,
                        confidence = excluded.confidence,
                        blocking = CASE WHEN ?15 = 1 THEN excluded.blocking ELSE quota_window.blocking END,
                        observed_at_ms = excluded.observed_at_ms,
                        expires_at_ms = COALESCE(excluded.expires_at_ms, quota_window.expires_at_ms),
                        revision = quota_window.revision + 1",
                    rusqlite::params![
                        Ulid::new().to_string(),
                        command.account_id,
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
                        window.expires_at_ms,
                        i64::from(window.blocking_known)
                    ],
                )?;
            }
        }
        touch_pool(&transaction, &account.pool_id, command.observed_at_ms)?;
        if observed_availability {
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
                "window_count": window_count,
                "evidence_hash": command.evidence_hash,
                "issues": command.issue_codes
            }),
            command.observed_at_ms,
        )?;
        transaction.commit()?;
        Ok(true)
    }

    pub fn account(&self, account_id: &str) -> Result<AccountRecord, StoreError> {
        load_account(self.connection(), account_id)
    }

    pub fn list_accounts(
        &self,
        engine: Option<&str>,
        provider: Option<&str>,
        include_removed: bool,
    ) -> Result<Vec<AccountRecord>, StoreError> {
        let mut sql = String::from(
            "SELECT a.account_id FROM account_identity a
             JOIN pool_membership m ON m.account_id = a.account_id WHERE 1 = 1",
        );
        let mut params: Vec<rusqlite::types::Value> = Vec::new();
        if let Some(engine) = engine {
            sql.push_str(" AND a.engine = ?");
            params.push(rusqlite::types::Value::Text(engine.to_owned()));
        }
        if let Some(provider) = provider {
            sql.push_str(" AND a.provider = ?");
            params.push(rusqlite::types::Value::Text(provider.to_owned()));
        }
        if !include_removed {
            sql.push_str(" AND a.state <> 'removed'");
        }
        sql.push_str(" ORDER BY a.engine, a.provider, m.priority, a.account_id");
        let mut statement = self.connection().prepare(&sql)?;
        let ids = statement
            .query_map(rusqlite::params_from_iter(params), |row| {
                row.get::<_, String>(0)
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        ids.iter()
            .map(|account_id| load_account(self.connection(), account_id))
            .collect()
    }

    pub fn pool(&self, pool_id: &str) -> Result<AccountPoolRecord, StoreError> {
        load_pool(self.connection(), pool_id)
    }

    pub fn list_pools(&self) -> Result<Vec<AccountPoolRecord>, StoreError> {
        let mut statement = self.connection().prepare(
            "SELECT pool_id, engine, provider, policy_version, selection_cycle, generation,
                created_at_ms, updated_at_ms FROM account_pool ORDER BY engine, provider",
        )?;
        statement
            .query_map([], |row| {
                Ok(AccountPoolRecord {
                    pool_id: row.get(0)?,
                    engine: row.get(1)?,
                    provider: row.get(2)?,
                    policy_version: row.get(3)?,
                    selection_cycle: row_u64(row, 4)?,
                    generation: row_u64(row, 5)?,
                    created_at_ms: row.get(6)?,
                    updated_at_ms: row.get(7)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(StoreError::from_sqlite)
    }

    pub fn inspect_pool(&self, pool_id: &str) -> Result<PoolInspection, StoreError> {
        let pool = load_pool(self.connection(), pool_id)?;
        let accounts = list_pool_accounts(self.connection(), pool_id)?;
        let wait_state = self
            .connection()
            .query_row(
                "SELECT pool_id, eligibility_class, generation, next_check_at_ms, updated_at_ms
                 FROM pool_wait_state WHERE pool_id = ?1",
                [pool_id],
                |row| {
                    Ok(PoolWaitStateRecord {
                        pool_id: row.get(0)?,
                        eligibility_class: row.get(1)?,
                        generation: row_u64(row, 2)?,
                        next_check_at_ms: row.get(3)?,
                        updated_at_ms: row.get(4)?,
                    })
                },
            )
            .optional()?;
        let mut statement = self.connection().prepare(
            "SELECT ticket_id, run_id, step_id, pool_id, reason, state,
                candidate_accounts_json, request_json, wake_at_ms, queue_priority,
                queued_at_ms, updated_at_ms, generation, probe_count, admitted_route_id
             FROM wait_ticket WHERE pool_id = ?1 AND state IN ('waiting', 'paused')
             ORDER BY queue_priority DESC, queued_at_ms, ticket_id",
        )?;
        let waiting_tickets = statement
            .query_map([pool_id], map_wait_ticket)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(PoolInspection {
            pool,
            accounts,
            wait_state,
            waiting_tickets,
        })
    }

    /// Selects and reserves an account, or durably enqueues a coordinated wait.
    pub fn admit_route(&mut self, command: AdmitRoute) -> Result<AdmitOutcome, StoreError> {
        validate_text(&command.owner, "owner", 256)?;
        validate_text(&command.request.run_id, "run_id", 512)?;
        validate_text(&command.request.model, "model", 256)?;
        validate_text(&command.request.workspace, "workspace", 4096)?;
        validate_timestamp(command.now_ms, "now_ms")?;
        if command.lease_ttl_ms <= 0 {
            return Err(StoreError::InvalidValue(
                "lease ttl must be positive".to_owned(),
            ));
        }
        let transaction = self.transaction()?;
        let pool = load_pool(&transaction, &command.request.pool_id)?;

        let existing_lease: Option<ActiveRoute> = transaction
            .query_row(
                "SELECT l.lease_id, l.account_id, l.fencing_token, r.selection_cycle,
                    r.route_id, r.pool_id, r.model, r.model_family, r.tier, r.workspace,
                    r.continuity_mode, l.owner, l.reserved_tokens, l.reserved_spend_micros
                 FROM account_lease l JOIN route_selection r ON r.lease_id = l.lease_id
                 WHERE l.run_id = ?1 AND l.released_at_ms IS NULL",
                [&command.request.run_id],
                |row| {
                    Ok(ActiveRoute {
                        lease_id: row.get(0)?,
                        account_id: row.get(1)?,
                        fencing_token: row_u64(row, 2)?,
                        selection_cycle: row_u64(row, 3)?,
                        route_id: row.get(4)?,
                        pool_id: row.get(5)?,
                        model: row.get(6)?,
                        model_family: row.get(7)?,
                        tier: row.get(8)?,
                        workspace: row.get(9)?,
                        continuity_mode: continuity_mode(&row.get::<_, String>(10)?)
                            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
                        owner: row.get(11)?,
                        reserved_tokens: row_u64(row, 12)?,
                        reserved_spend_micros: row_u64(row, 13)?,
                    })
                },
            )
            .optional()?;
        if let Some(active) = existing_lease {
            if active.pool_id != command.request.pool_id
                || active.model != command.request.model
                || active.model_family != command.request.model_family
                || active.tier != command.request.tier
                || active.workspace != command.request.workspace
                || active.continuity_mode != command.request.continuity_mode
                || active.owner != command.owner
                || active.reserved_tokens != command.reserved_tokens
                || active.reserved_spend_micros != command.reserved_spend_micros
            {
                return Err(StoreError::Conflict(
                    "active route cannot change its frozen policy or reservation".to_owned(),
                ));
            }
            transaction.commit()?;
            return Ok(AdmitOutcome::Selected {
                route_id: active.route_id,
                account_id: active.account_id,
                lease_id: active.lease_id,
                fencing_token: active.fencing_token,
                selection_cycle: active.selection_cycle,
            });
        }

        if let Some(ticket) = existing_wait_ticket(&transaction, &command.request.run_id, "main")? {
            if ticket.request != command.request
                || ticket.owner != command.owner
                || ticket.reserved_tokens != command.reserved_tokens
                || ticket.reserved_spend_micros != command.reserved_spend_micros
                || ticket.lease_ttl_ms != command.lease_ttl_ms
            {
                return Err(StoreError::Conflict(
                    "waiting run cannot change its frozen policy or reservation".to_owned(),
                ));
            }
            if matches!(
                ticket.state.as_str(),
                "paused" | "cancelled" | "admitted" | "blocked"
            ) {
                insert_routing_event(
                    &transaction,
                    "admission_prevented_by_ticket_state",
                    None,
                    Some(&pool.pool_id),
                    Some(&command.request.run_id),
                    Some(&ticket.ticket_id),
                    json!({"ticket_state": ticket.state, "generation": ticket.generation}),
                    command.now_ms,
                )?;
                transaction.commit()?;
                return Ok(AdmitOutcome::Waiting {
                    ticket_id: ticket.ticket_id,
                    reason: ticket.reason,
                    candidate_accounts: ticket.candidate_accounts,
                    wake_at_ms: ticket.wake_at_ms,
                    generation: ticket.generation,
                    probe_count: ticket.probe_count,
                    ticket_state: ticket.state,
                });
            }
        }

        let accounts = list_pool_accounts(&transaction, &pool.pool_id)?;
        let candidates: Vec<AccountCandidate> = accounts
            .into_iter()
            .map(|account| {
                let reservations = ReservationView {
                    account_id: account.account_id.clone(),
                    active_concurrency: account.active_leases,
                    reserved_tokens: account.reserved_tokens,
                };
                AccountCandidate {
                    account: AccountView {
                        account_id: account.account_id.clone(),
                        engine: account.engine,
                        provider: account.provider,
                        state: account.state,
                        priority: account.priority,
                        max_concurrency: account.max_concurrency,
                        workspace_scopes: account.workspace_scopes,
                        quota_scopes: account.quota_scopes,
                        distinct_subject_status: account.distinct_subject_status,
                        binding: account.binding,
                    },
                    windows: account.quota_windows,
                    reservations,
                }
            })
            .collect();
        let decision = routing::plan_route(
            &command.request,
            &candidates,
            pool.selection_cycle,
            command.now_ms,
        );
        match decision {
            RouteDecision::Selected {
                account_id,
                selection_cycle,
            } => {
                let selected_binding = candidates
                    .iter()
                    .find(|candidate| candidate.account.account_id == account_id)
                    .and_then(|candidate| candidate.account.binding.as_ref())
                    .ok_or(StoreError::InvariantViolation(
                        "selected account has no engine binding".to_owned(),
                    ))?;
                if !matches!(
                    command.request.continuity_mode,
                    ContinuityMode::NewThread | ContinuityMode::OpaqueCli
                ) && selected_binding.continuity_mode != command.request.continuity_mode
                {
                    return Err(StoreError::Conflict(
                        "continuity mode is not qualified for the selected binding".to_owned(),
                    ));
                }
                let route_generation = pool.generation.saturating_add(1);
                let fencing_token = transaction
                    .query_row(
                        "SELECT COALESCE(max(fencing_token), 0) + 1 FROM account_lease WHERE account_id = ?1",
                        [&account_id],
                        |row| row_u64(row, 0),
                    )?;
                let lease_id = format!("lease_{}", Ulid::new());
                let route_id = format!("route_{}", Ulid::new());
                let expires_at_ms = command.now_ms.saturating_add(command.lease_ttl_ms);
                transaction.execute(
                    "INSERT INTO account_lease(lease_id, account_id, run_id, attempt_id, owner,
                        fencing_token, reserved_concurrency, reserved_tokens, reserved_spend_micros,
                        acquired_at_ms, expires_at_ms, heartbeat_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, ?8, ?9, ?10, ?9)",
                    rusqlite::params![
                        lease_id,
                        account_id,
                        command.request.run_id,
                        command.request.attempt_id,
                        command.owner,
                        sql_u64(fencing_token)?,
                        sql_u64(command.reserved_tokens)?,
                        sql_u64(command.reserved_spend_micros)?,
                        command.now_ms,
                        expires_at_ms
                    ],
                )?;
                transaction.execute(
                    "INSERT INTO route_selection(route_id, run_id, attempt_id, pool_id, account_id,
                        lease_id, model, model_family, tier, workspace, continuity_mode,
                        route_generation, selection_cycle, created_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                    rusqlite::params![
                        route_id,
                        command.request.run_id,
                        command.request.attempt_id,
                        pool.pool_id,
                        account_id,
                        lease_id,
                        command.request.model,
                        command.request.model_family,
                        command.request.tier,
                        command.request.workspace,
                        command.request.continuity_mode.as_str(),
                        sql_u64(route_generation)?,
                        sql_u64(selection_cycle)?,
                        command.now_ms
                    ],
                )?;
                transaction.execute(
                    "UPDATE account_pool SET selection_cycle = ?2, generation = ?3, updated_at_ms = ?4
                     WHERE pool_id = ?1",
                    rusqlite::params![pool.pool_id, sql_u64(selection_cycle)?, sql_u64(route_generation)?, command.now_ms],
                )?;
                transaction.execute(
                    "UPDATE wait_ticket SET state = 'admitted', admitted_route_id = ?2,
                        generation = generation + 1, updated_at_ms = ?3
                     WHERE run_id = ?1 AND step_id = 'main' AND state = 'waiting'",
                    rusqlite::params![command.request.run_id, route_id, command.now_ms],
                )?;
                let seq = insert_routing_event(
                    &transaction,
                    "route_selected",
                    Some(&account_id),
                    Some(&pool.pool_id),
                    Some(&command.request.run_id),
                    None,
                    json!({
                        "route_id": route_id,
                        "lease_id": lease_id,
                        "account_id": account_id,
                        "model": command.request.model,
                        "tier": command.request.tier,
                        "workspace": command.request.workspace,
                        "continuity_mode": command.request.continuity_mode.as_str(),
                        "route_generation": route_generation,
                        "selection_cycle": selection_cycle,
                        "fencing_token": fencing_token
                    }),
                    command.now_ms,
                )?;
                transaction.execute(
                    "INSERT INTO outbox(outbox_id, aggregate_type, aggregate_id, aggregate_seq,
                        kind, event_version, consumer, payload_json, payload_hash, idempotency_key,
                        state, attempts, available_at_ms, created_at_ms, updated_at_ms)
                     VALUES (?1, 'account_pool', ?2, ?3, 'account_route_selected', 1,
                        'account-coordinator', ?4, ?5, ?6, 'pending', 0, ?7, ?7, ?7)",
                    rusqlite::params![
                        Ulid::new().to_string(),
                        pool.pool_id,
                        seq,
                        json_text(&json!({"route_id": route_id, "account_id": account_id, "run_id": command.request.run_id}))?,
                        payload_hash(&json!({"route_id": route_id, "account_id": account_id, "run_id": command.request.run_id}))?.as_str(),
                        format!("route:{route_id}"),
                        command.now_ms
                    ],
                )?;
                transaction.commit()?;
                Ok(AdmitOutcome::Selected {
                    route_id,
                    account_id,
                    lease_id,
                    fencing_token,
                    selection_cycle,
                })
            }
            RouteDecision::Waiting {
                reason,
                candidate_accounts,
                wake_at_ms,
            } => {
                let existing = existing_wait_ticket(&transaction, &command.request.run_id, "main")?;
                let probe_count = existing.as_ref().map_or(0, |ticket| {
                    if ticket.wake_at_ms.is_some_and(|wake| wake <= command.now_ms) {
                        ticket.probe_count.saturating_add(1)
                    } else {
                        ticket.probe_count
                    }
                });
                let has_quota_blocker = candidates.iter().any(|candidate| {
                    candidate.windows.iter().any(|window| {
                        window.blocking
                            && candidate.account.state == AccountState::Ready
                            && window.model_family.as_deref().is_none_or(|family| {
                                family
                                    == command
                                        .request
                                        .model_family
                                        .as_deref()
                                        .unwrap_or(&command.request.model)
                            })
                            && (candidate_accounts.contains(&candidate.account.account_id)
                                || candidate_accounts.iter().any(|account_id| {
                                    candidates
                                        .iter()
                                        .find(|item| item.account.account_id == *account_id)
                                        .is_some_and(|item| {
                                            item.account.state == AccountState::Ready
                                                && item
                                                    .account
                                                    .quota_scopes
                                                    .iter()
                                                    .any(|scope| scope == &window.scope_key)
                                        })
                                }))
                    })
                });
                let mut wake_at_ms = wake_at_ms.or_else(|| {
                    if has_quota_blocker
                        && matches!(reason, WaitReason::Capacity | WaitReason::RequiredAccount)
                    {
                        Some(quota::unknown_reset_next_check(command.now_ms, probe_count))
                    } else {
                        None
                    }
                });
                if probe_count > 0
                    && wake_at_ms.is_some_and(|wake| wake <= command.now_ms)
                    && matches!(
                        reason,
                        WaitReason::Capacity
                            | WaitReason::RequiredAccount
                            | WaitReason::BlockedResume
                    )
                {
                    wake_at_ms = Some(quota::unknown_reset_next_check(command.now_ms, probe_count));
                }
                let generation = existing
                    .as_ref()
                    .map_or(1, |ticket| ticket.generation.saturating_add(1));
                let ticket_id = existing
                    .as_ref()
                    .map(|ticket| ticket.ticket_id.clone())
                    .unwrap_or_else(|| format!("wait_{}", Ulid::new()));
                let queued_at_ms = existing
                    .as_ref()
                    .map_or(command.now_ms, |ticket| ticket.queued_at_ms);
                transaction.execute(
                    "INSERT INTO wait_ticket(ticket_id, run_id, step_id, pool_id, reason, state,
                        candidate_accounts_json, request_json, wake_at_ms, queue_priority,
                        queued_at_ms, updated_at_ms, generation, probe_count)
                     VALUES (?1, ?2, 'main', ?3, ?4, 'waiting', ?5, ?6, ?7, 0, ?8, ?9, ?10, ?11)
                     ON CONFLICT(run_id, step_id) DO UPDATE SET
                        pool_id = excluded.pool_id,
                        reason = excluded.reason,
                        state = 'waiting',
                        candidate_accounts_json = excluded.candidate_accounts_json,
                        request_json = excluded.request_json,
                        wake_at_ms = excluded.wake_at_ms,
                        updated_at_ms = excluded.updated_at_ms,
                        generation = excluded.generation,
                        probe_count = excluded.probe_count",
                    rusqlite::params![
                        ticket_id,
                        command.request.run_id,
                        pool.pool_id,
                        reason.as_str(),
                        json_text(&candidate_accounts)?,
                        json_text(&command)?,
                        wake_at_ms,
                        queued_at_ms,
                        command.now_ms,
                        sql_u64(generation)?,
                        probe_count
                    ],
                )?;
                refresh_pool_wait_state(
                    &transaction,
                    &pool.pool_id,
                    "codex/openai/default",
                    command.now_ms,
                )?;
                let seq = insert_routing_event(
                    &transaction,
                    if existing.is_some() {
                        "wait_rescheduled"
                    } else {
                        "wait_enqueued"
                    },
                    None,
                    Some(&pool.pool_id),
                    Some(&command.request.run_id),
                    Some(&ticket_id),
                    json!({
                        "ticket_id": ticket_id,
                        "reason": reason.as_str(),
                        "candidate_accounts": candidate_accounts,
                        "wake_at_ms": wake_at_ms,
                        "wake_kind": if wake_at_ms.is_some() { "provider_reset_or_next_check" } else { "none" },
                        "generation": generation,
                        "probe_count": probe_count
                    }),
                    command.now_ms,
                )?;
                if let Some(wake_at_ms) = wake_at_ms {
                    let payload = json!({
                        "ticket_id": ticket_id,
                        "pool_id": pool.pool_id,
                        "run_id": command.request.run_id,
                        "generation": generation,
                        "wake_at_ms": wake_at_ms
                    });
                    transaction.execute(
                        "INSERT INTO outbox(outbox_id, aggregate_type, aggregate_id, aggregate_seq,
                            kind, event_version, consumer, payload_json, payload_hash, idempotency_key,
                            state, attempts, available_at_ms, created_at_ms, updated_at_ms)
                         VALUES (?1, 'account_pool', ?2, ?3, 'account_capacity_due', 1,
                            'account-coordinator', ?4, ?5, ?6, 'pending', 0, ?7, ?8, ?8)",
                        rusqlite::params![
                            Ulid::new().to_string(),
                            pool.pool_id,
                            seq,
                            json_text(&payload)?,
                            payload_hash(&payload)?.as_str(),
                            format!("wait:{ticket_id}:{generation}:{wake_at_ms}"),
                            wake_at_ms,
                            command.now_ms
                        ],
                    )?;
                }
                transaction.commit()?;
                Ok(AdmitOutcome::Waiting {
                    ticket_id,
                    reason,
                    candidate_accounts,
                    wake_at_ms,
                    generation,
                    probe_count,
                    ticket_state: "waiting".to_owned(),
                })
            }
            RouteDecision::Blocked { reason } => {
                let ticket_id = format!("wait_{}", Ulid::new());
                transaction.execute(
                    "INSERT INTO wait_ticket(ticket_id, run_id, step_id, pool_id, reason, state,
                        candidate_accounts_json, request_json, wake_at_ms, queue_priority,
                        queued_at_ms, updated_at_ms, generation, probe_count)
                     VALUES (?1, ?2, 'main', ?3, ?4, 'blocked', '[]', ?5, NULL, 0, ?6, ?6, 1, 0)
                     ON CONFLICT(run_id, step_id) DO UPDATE SET reason = excluded.reason,
                        state = 'blocked', updated_at_ms = excluded.updated_at_ms,
                        generation = wait_ticket.generation + 1",
                    rusqlite::params![
                        ticket_id,
                        command.request.run_id,
                        pool.pool_id,
                        reason.as_str(),
                        json_text(&command)?,
                        command.now_ms
                    ],
                )?;
                insert_routing_event(
                    &transaction,
                    "route_blocked",
                    None,
                    Some(&pool.pool_id),
                    Some(&command.request.run_id),
                    Some(&ticket_id),
                    json!({"reason": reason.as_str(), "model": command.request.model}),
                    command.now_ms,
                )?;
                transaction.commit()?;
                Ok(AdmitOutcome::Blocked { reason })
            }
        }
    }

    pub fn release_account_lease(
        &mut self,
        command: ReleaseAccountLease,
    ) -> Result<(), StoreError> {
        validate_text(&command.owner, "owner", 256)?;
        let transaction = self.transaction()?;
        let changed = transaction.execute(
            "UPDATE account_lease SET released_at_ms = ?3
             WHERE lease_id = ?1 AND owner = ?2 AND fencing_token = ?4 AND released_at_ms IS NULL",
            rusqlite::params![
                command.lease_id,
                command.owner,
                command.released_at_ms,
                sql_u64(command.expected_fencing_token)?
            ],
        )?;
        if changed != 1 {
            return Err(StoreError::Conflict("lease ownership changed".to_owned()));
        }
        let account_id: String = transaction.query_row(
            "SELECT account_id FROM account_lease WHERE lease_id = ?1",
            [&command.lease_id],
            |row| row.get(0),
        )?;
        let pool_id: String = transaction.query_row(
            "SELECT pool_id FROM pool_membership WHERE account_id = ?1",
            [&account_id],
            |row| row.get(0),
        )?;
        wake_waiting_tickets(&transaction, &pool_id, command.released_at_ms)?;
        insert_routing_event(
            &transaction,
            "account_lease_released",
            Some(&account_id),
            Some(&pool_id),
            None,
            None,
            json!({"lease_id": command.lease_id, "fencing_token": command.expected_fencing_token}),
            command.released_at_ms,
        )?;
        transaction.commit()?;
        Ok(())
    }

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
                queued_at_ms, updated_at_ms, generation, probe_count, admitted_route_id
             FROM wait_ticket
             WHERE state = 'waiting' AND wake_at_ms IS NOT NULL AND wake_at_ms <= ?1
             ORDER BY queue_priority DESC, queued_at_ms ASC, ticket_id ASC LIMIT ?2",
        )?;
        statement
            .query_map(rusqlite::params![now_ms, limit], map_wait_ticket)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(StoreError::from_sqlite)
    }

    pub fn change_wait_state(
        &mut self,
        command: ChangeWaitState,
    ) -> Result<WaitTicketRecord, StoreError> {
        validate_text(&command.actor, "actor", 256)?;
        if !matches!(command.state.as_str(), "waiting" | "paused" | "cancelled") {
            return Err(StoreError::InvalidValue("invalid wait state".to_owned()));
        }
        let transaction = self.transaction()?;
        let ticket = load_wait_ticket(&transaction, &command.ticket_id)?;
        if ticket.generation != command.expected_generation {
            return Err(StoreError::Conflict("wait generation changed".to_owned()));
        }
        if !matches!(ticket.state.as_str(), "waiting" | "paused") {
            return Err(StoreError::Conflict("wait ticket is terminal".to_owned()));
        }
        transaction.execute(
            "UPDATE wait_ticket SET state = ?2, generation = generation + 1, updated_at_ms = ?3
             WHERE ticket_id = ?1",
            rusqlite::params![command.ticket_id, command.state, command.now_ms],
        )?;
        insert_routing_event(
            &transaction,
            "wait_state_changed",
            None,
            Some(&ticket.pool_id),
            Some(&ticket.run_id),
            Some(&ticket.ticket_id),
            json!({
                "ticket_id": ticket.ticket_id,
                "from": ticket.state,
                "to": command.state,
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

    /// Claims one probe per candidate account for a due ticket.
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
        if ticket.state != "waiting"
            || ticket.generation != command.expected_generation
            || ticket.wake_at_ms.is_none_or(|wake| wake > command.now_ms)
        {
            transaction.commit()?;
            return Ok(Vec::new());
        }
        let mut claims = Vec::new();
        for account_id in ticket.candidate_accounts {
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
            let scope_key = account
                .quota_windows
                .iter()
                .filter(|window| {
                    window.blocking
                        && (window.reset_at_ms.is_none()
                            || window
                                .reset_at_ms
                                .is_some_and(|reset| reset <= command.now_ms))
                        && window
                            .not_before_ms
                            .is_none_or(|not_before| not_before <= command.now_ms)
                })
                .map(|window| window.scope_key.clone())
                .min()
                .map(|scope| format!("quota:{scope}"))
                .unwrap_or_else(|| format!("account:{account_id}"));
            transaction.execute(
                "DELETE FROM routing_probe_lease WHERE scope_key = ?1 AND expires_at_ms <= ?2",
                rusqlite::params![scope_key, command.now_ms],
            )?;
            let inserted = transaction.execute(
                "INSERT OR IGNORE INTO routing_probe_lease(scope_key, owner, generation,
                    acquired_at_ms, expires_at_ms)
                 VALUES (?1, ?2, 1, ?3, ?4)",
                rusqlite::params![
                    scope_key,
                    command.owner,
                    command.now_ms,
                    command.now_ms.saturating_add(command.lease_ttl_ms)
                ],
            )?;
            if inserted == 1 {
                claims.push(ProbeClaim {
                    account_id,
                    scope_key,
                    owner: command.owner.clone(),
                    acquired_at_ms: command.now_ms,
                });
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
        let transaction = self.transaction()?;
        let scope_key = format!("account:{account_id}");
        transaction.execute(
            "DELETE FROM routing_probe_lease WHERE scope_key = ?1 AND expires_at_ms <= ?2",
            rusqlite::params![scope_key, now_ms],
        )?;
        let inserted = transaction.execute(
            "INSERT OR IGNORE INTO routing_probe_lease(scope_key, owner, generation,
                acquired_at_ms, expires_at_ms)
             VALUES (?1, ?2, 1, ?3, ?4)",
            rusqlite::params![
                scope_key,
                owner,
                now_ms,
                now_ms.saturating_add(lease_ttl_ms)
            ],
        )?;
        transaction.commit()?;
        Ok((inserted == 1).then_some(ProbeClaim {
            account_id: account_id.to_owned(),
            scope_key,
            owner: owner.to_owned(),
            acquired_at_ms: now_ms,
        }))
    }

    pub fn release_probe(&mut self, claim: &ProbeClaim, now_ms: i64) -> Result<(), StoreError> {
        let transaction = self.transaction()?;
        transaction.execute(
            "DELETE FROM routing_probe_lease WHERE scope_key = ?1 AND owner = ?2 AND acquired_at_ms = ?3",
            rusqlite::params![claim.scope_key, claim.owner, claim.acquired_at_ms],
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

    pub fn routing_audit(
        &self,
        account_id: Option<&str>,
        pool_id: Option<&str>,
        limit: u32,
    ) -> Result<Vec<RoutingEventRecord>, StoreError> {
        if limit == 0 || limit > 500 {
            return Err(StoreError::InvalidValue(
                "limit must be between 1 and 500".to_owned(),
            ));
        }
        let mut sql = String::from(
            "SELECT seq, routing_event_id, account_id, pool_id, run_id, ticket_id, kind,
                payload_json, occurred_at_ms FROM routing_event WHERE 1 = 1",
        );
        let mut params: Vec<rusqlite::types::Value> = Vec::new();
        if let Some(account_id) = account_id {
            sql.push_str(" AND account_id = ?");
            params.push(rusqlite::types::Value::Text(account_id.to_owned()));
        }
        if let Some(pool_id) = pool_id {
            sql.push_str(" AND pool_id = ?");
            params.push(rusqlite::types::Value::Text(pool_id.to_owned()));
        }
        sql.push_str(" ORDER BY seq DESC LIMIT ?");
        params.push(rusqlite::types::Value::Integer(i64::from(limit)));
        let mut statement = self.connection().prepare(&sql)?;
        statement
            .query_map(rusqlite::params_from_iter(params), |row| {
                Ok(RoutingEventRecord {
                    seq: row.get(0)?,
                    routing_event_id: row.get(1)?,
                    account_id: row.get(2)?,
                    pool_id: row.get(3)?,
                    run_id: row.get(4)?,
                    ticket_id: row.get(5)?,
                    kind: row.get(6)?,
                    payload: parse_json(&row.get::<_, String>(7)?, "routing payload")
                        .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
                    occurred_at_ms: row.get(8)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(StoreError::from_sqlite)
    }
}
