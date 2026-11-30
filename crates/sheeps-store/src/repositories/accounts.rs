use rusqlite::{Connection, OptionalExtension};
use serde_json::{Value, json};
use sheeps_core::accounts::{
    AccountState, ContinuityMode, DistinctSubjectStatus, EngineBinding, QuotaWindow,
    ReservationView, WaitReason, WaitState,
};
use ulid::Ulid;

use crate::account_model::*;
use crate::error::StoreError;
use crate::repositories::require_row;
use crate::validation::{json_text, parse_json, payload_hash, validate_text, validate_timestamp};
use crate::writer::Store;

mod audit;
mod enrollment;
mod leases;
mod quota;
mod routes;
mod waits;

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

fn wait_state(raw: &str) -> Result<WaitState, StoreError> {
    WaitState::parse(raw).ok_or(StoreError::Corrupt)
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
             FROM account_lease
             WHERE account_id = ?1 AND released_at_ms IS NULL
               AND reconciliation_state = 'active'",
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
        state: wait_state(&row.get::<_, String>(5)?)
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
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
        auto_continue_once: row.get::<_, i64>(15)? != 0,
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
                queued_at_ms, updated_at_ms, generation, probe_count, admitted_route_id,
                auto_continue_once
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
                queued_at_ms, updated_at_ms, generation, probe_count, admitted_route_id,
                auto_continue_once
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
         WHERE pool_id = ?1 AND state = 'waiting'",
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
    // Only the Sheeps-managed reference for this exact account is accepted. A
    // literal token, another account's reference, or any other scheme is
    // rejected. The error names the rule, never the rejected value.
    if command.credential_ref != format!("codex-managed://{}", command.account_id) {
        return Err(StoreError::InvalidValue(
            "credential_ref must be codex-managed://<account_id> of this account".to_owned(),
        ));
    }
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
                queued_at_ms, updated_at_ms, generation, probe_count, admitted_route_id,
                auto_continue_once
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
}
