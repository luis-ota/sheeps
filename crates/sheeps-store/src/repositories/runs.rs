use rusqlite::Connection;
use rusqlite::types::Value;
use sheeps_core::model::RunState;

use super::events::insert_event;
use super::{
    find_optional, page_limit, parse_bot_id, parse_run_id, parse_run_state, parse_ulid,
    require_row, validate_optional_text,
};
use crate::StoreError;
use crate::idempotency::run_idempotent;
use crate::model::{
    BindTerminalCommand, CreateRunCommand, EventInput, FinishAttemptCommand, NewRun, OutboxDraft,
    RunAttemptRecord, RunFilter, RunRecord, StartAttemptCommand, TerminalBindingRecord,
    TransitionRunCommand,
};
use crate::outbox::insert_draft;
use crate::validation::{json_text, validate_text, validate_timestamp};
use crate::writer::Store;

const RUN_COLUMNS: &str = "run_id, bot_id, bot_version, thread_id, task_id, spec_hash,
    policy_version, acceptance_json, desired_state, observed_state, attempt_count,
    idempotency_scope, idempotency_key, request_hash, created_at_ms, updated_at_ms,
    started_at_ms, finished_at_ms, exit_code, error_code, error_message_redacted, outcome_json";

fn map_run(row: &rusqlite::Row<'_>) -> rusqlite::Result<RunRecord> {
    Ok(RunRecord {
        run_id: parse_run_id(&row.get::<_, String>(0)?)
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
        bot_id: parse_bot_id(&row.get::<_, String>(1)?)
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
        bot_version: row.get(2)?,
        thread_id: row
            .get::<_, Option<String>>(3)?
            .map(|raw| parse_ulid(&raw))
            .transpose()
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
        task_id: row
            .get::<_, Option<String>>(4)?
            .map(|raw| parse_ulid(&raw))
            .transpose()
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
        spec_hash: crate::validation::Sha256Hash::parse(&row.get::<_, String>(5)?)
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
        policy_version: row.get(6)?,
        acceptance: crate::validation::parse_json(&row.get::<_, String>(7)?, "acceptance")
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
        desired_state: parse_run_state(&row.get::<_, String>(8)?)
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
        observed_state: parse_run_state(&row.get::<_, String>(9)?)
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
        attempt_count: row.get(10)?,
        idempotency_scope: row.get(11)?,
        idempotency_key: row.get(12)?,
        request_hash: crate::validation::Sha256Hash::parse(&row.get::<_, String>(13)?)
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
        created_at_ms: row.get(14)?,
        updated_at_ms: row.get(15)?,
        started_at_ms: row.get(16)?,
        finished_at_ms: row.get(17)?,
        exit_code: row.get(18)?,
        error_code: row.get(19)?,
        error_message_redacted: row.get(20)?,
        outcome: super::optional_json(row.get(21)?, "outcome")
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
    })
}

fn validate_new_run(run: &NewRun) -> Result<(), StoreError> {
    validate_timestamp(run.created_at_ms, "created_at_ms")?;
    if run.bot_version == 0 {
        return Err(StoreError::InvalidValue(
            "bot_version must be > 0".to_owned(),
        ));
    }
    validate_text(&run.policy_version, "policy_version", 128)?;
    if run
        .idempotency
        .as_ref()
        .is_some_and(|key| key.request_hash != run.request_hash)
    {
        return Err(StoreError::InvalidValue(
            "run request_hash differs from the idempotency key".to_owned(),
        ));
    }
    Ok(())
}

pub(crate) fn insert_run(connection: &Connection, run: &NewRun) -> Result<RunRecord, StoreError> {
    validate_new_run(run)?;
    connection.execute(
        "INSERT INTO runs(run_id, bot_id, bot_version, thread_id, task_id, spec_hash,
             policy_version, acceptance_json, desired_state, observed_state, attempt_count,
             idempotency_scope, idempotency_key, request_hash, created_at_ms, updated_at_ms,
             started_at_ms, finished_at_ms, exit_code, error_code, error_message_redacted, outcome_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 0, ?11, ?12, ?13, ?14, ?14,
             NULL, NULL, NULL, NULL, NULL, NULL)",
        rusqlite::params![
            run.run_id.to_string(),
            run.bot_id.to_string(),
            run.bot_version,
            run.thread_id.map(|id| id.to_string()),
            run.task_id.map(|id| id.to_string()),
            run.spec_hash.as_str(),
            run.policy_version,
            json_text(&run.acceptance)?,
            run_state_text(run.desired_state),
            run_state_text(run.observed_state),
            run.idempotency.as_ref().map(|key| key.scope.clone()),
            run.idempotency.as_ref().map(|key| key.key.clone()),
            run.request_hash.as_str(),
            run.created_at_ms
        ],
    )?;
    get_run(connection, run.run_id)
}

pub(crate) fn get_run(
    connection: &Connection,
    run_id: sheeps_core::ids::RunId,
) -> Result<RunRecord, StoreError> {
    let sql = format!("SELECT {RUN_COLUMNS} FROM runs WHERE run_id = ?1");
    let run = find_optional(connection, &sql, &[&run_id.to_string()], map_run)?;
    require_row(run, "run")
}

pub(crate) fn list_runs(
    connection: &Connection,
    filter: &RunFilter,
) -> Result<Vec<RunRecord>, StoreError> {
    let limit = page_limit(filter.limit)?;
    let mut sql = format!("SELECT {RUN_COLUMNS} FROM runs WHERE 1 = 1");
    let mut params: Vec<Value> = Vec::new();
    if let Some(bot_id) = filter.bot_id {
        sql.push_str(" AND bot_id = ?");
        params.push(Value::Text(bot_id.to_string()));
    }
    if let Some(state) = filter.desired_state {
        sql.push_str(" AND desired_state = ?");
        params.push(Value::Text(run_state_text(state).to_owned()));
    }
    if let Some(before_created_at_ms) = filter.before_created_at_ms {
        validate_timestamp(before_created_at_ms, "before_created_at_ms")?;
        sql.push_str(" AND (created_at_ms < ? OR (created_at_ms = ? AND run_id < ?))");
        let before_run_id = filter
            .before_run_id
            .ok_or_else(|| {
                StoreError::InvalidValue(
                    "before_run_id is required with before_created_at_ms".to_owned(),
                )
            })?
            .to_string();
        params.push(Value::Integer(before_created_at_ms));
        params.push(Value::Integer(before_created_at_ms));
        params.push(Value::Text(before_run_id));
    } else if filter.before_run_id.is_some() {
        return Err(StoreError::InvalidValue(
            "before_run_id is required with before_created_at_ms".to_owned(),
        ));
    }
    sql.push_str(" ORDER BY created_at_ms DESC, run_id DESC LIMIT ?");
    params.push(Value::Integer(limit));
    let mut statement = connection.prepare(&sql)?;
    statement
        .query_map(rusqlite::params_from_iter(params.iter()), map_run)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(StoreError::from_sqlite)
}

pub(crate) fn run_state_text(state: RunState) -> &'static str {
    match state {
        RunState::Queued => "queued",
        RunState::Provisioning => "provisioning",
        RunState::Starting => "starting",
        RunState::Running => "running",
        RunState::WaitingApproval => "waiting_approval",
        RunState::BlockedHuman => "blocked_human",
        RunState::NeedsReview => "needs_review",
        RunState::Succeeded => "succeeded",
        RunState::Failed => "failed",
        RunState::Cancelled => "cancelled",
        RunState::Unknown => "unknown",
    }
}

fn validate_event_run(event: &mut EventInput, run_id: sheeps_core::ids::RunId) {
    if event.run_id.is_none() {
        event.run_id = Some(run_id);
    }
}

fn validate_outbox_aggregate(
    outbox: Option<&OutboxDraft>,
    aggregate_type: &str,
    aggregate_id: &str,
) -> Result<(), StoreError> {
    if let Some(outbox) = outbox {
        if outbox.aggregate_type != aggregate_type || outbox.aggregate_id != aggregate_id {
            return Err(StoreError::InvalidValue(
                "outbox aggregate differs from the mutated resource".to_owned(),
            ));
        }
    }
    Ok(())
}

fn create_run_tx(
    transaction: &rusqlite::Transaction<'_>,
    command: &CreateRunCommand,
) -> Result<RunRecord, StoreError> {
    insert_run(transaction, &command.run)?;
    let mut event = command.event.clone();
    validate_event_run(&mut event, command.run.run_id);
    validate_outbox_aggregate(
        command.outbox.as_ref(),
        "run",
        &command.run.run_id.to_string(),
    )?;
    let recorded = insert_event(transaction, &event)?;
    if !recorded.inserted {
        return Err(StoreError::Conflict(
            "initial event already exists".to_owned(),
        ));
    }
    if let Some(outbox) = &command.outbox {
        insert_draft(transaction, outbox, recorded.seq, command.run.created_at_ms)?;
    }
    get_run(transaction, command.run.run_id)
}

fn transition_run_tx(
    transaction: &rusqlite::Transaction<'_>,
    command: &TransitionRunCommand,
) -> Result<RunRecord, StoreError> {
    let current = get_run(transaction, command.run_id)?;
    if command
        .expected_observed_state
        .is_some_and(|expected| expected != current.observed_state)
    {
        return Err(StoreError::Conflict(
            "observed_state changed since the read".to_owned(),
        ));
    }
    validate_timestamp(command.occurred_at_ms, "occurred_at_ms")?;
    if command.occurred_at_ms < current.updated_at_ms {
        return Err(StoreError::InvalidValue(
            "transition cannot go back in time".to_owned(),
        ));
    }
    if command.desired_state.is_terminal() && command.finished_at_ms.is_none() {
        return Err(StoreError::InvalidValue(
            "terminal run requires finished_at_ms".to_owned(),
        ));
    }
    if let Some(finished_at_ms) = command.finished_at_ms {
        if finished_at_ms < current.created_at_ms {
            return Err(StoreError::InvalidValue(
                "finished_at_ms earlier than creation".to_owned(),
            ));
        }
    }
    validate_optional_text(command.error_code.as_deref(), "error_code", 128)?;
    validate_optional_text(
        command.error_message_redacted.as_deref(),
        "error_message_redacted",
        4096,
    )?;
    let mut event = command.event.clone();
    validate_event_run(&mut event, command.run_id);
    if event.run_id != Some(command.run_id) {
        return Err(StoreError::Conflict(
            "event points to another run".to_owned(),
        ));
    }
    validate_outbox_aggregate(command.outbox.as_ref(), "run", &command.run_id.to_string())?;

    transaction.execute(
        "UPDATE runs SET desired_state = ?2, observed_state = ?3, updated_at_ms = ?4,
             started_at_ms = COALESCE(?5, started_at_ms), finished_at_ms = ?6,
             exit_code = ?7, error_code = ?8, error_message_redacted = ?9, outcome_json = ?10
         WHERE run_id = ?1",
        rusqlite::params![
            command.run_id.to_string(),
            run_state_text(command.desired_state),
            run_state_text(command.observed_state),
            command.occurred_at_ms,
            command.started_at_ms,
            command.finished_at_ms,
            command.exit_code,
            command.error_code,
            command.error_message_redacted,
            command.outcome.as_ref().map(json_text).transpose()?
        ],
    )?;
    let recorded = insert_event(transaction, &event)?;
    if !recorded.inserted {
        return Err(StoreError::Conflict(
            "transition event already exists".to_owned(),
        ));
    }
    if let Some(outbox) = &command.outbox {
        insert_draft(transaction, outbox, recorded.seq, command.occurred_at_ms)?;
    }
    get_run(transaction, command.run_id)
}

impl Store {
    /// Creates run, initial event and outbox in a single transaction.
    pub fn create_run(&mut self, command: CreateRunCommand) -> Result<RunRecord, StoreError> {
        if command
            .event
            .run_id
            .is_some_and(|run_id| run_id != command.run.run_id)
        {
            return Err(StoreError::Conflict(
                "initial event points to another run".to_owned(),
            ));
        }
        if let Some(key) = &command.run.idempotency {
            run_idempotent(
                self,
                key,
                "run",
                &command.run.run_id.to_string(),
                command.run.created_at_ms,
                |transaction| create_run_tx(transaction, &command),
            )
        } else {
            let transaction = self.transaction()?;
            let run = create_run_tx(&transaction, &command)?;
            transaction.commit()?;
            Ok(run)
        }
    }

    pub fn get_run(&self, run_id: sheeps_core::ids::RunId) -> Result<RunRecord, StoreError> {
        get_run(self.connection(), run_id)
    }

    pub fn list_runs(&self, filter: RunFilter) -> Result<Vec<RunRecord>, StoreError> {
        list_runs(self.connection(), &filter)
    }

    /// Transition, event and outbox are atomic. The complete state machine
    /// remains in the domain; the store only protects structural invariants.
    pub fn transition_run(
        &mut self,
        command: TransitionRunCommand,
    ) -> Result<RunRecord, StoreError> {
        if let Some(key) = &command.idempotency {
            run_idempotent(
                self,
                key,
                "run",
                &command.run_id.to_string(),
                command.occurred_at_ms,
                |transaction| transition_run_tx(transaction, &command),
            )
        } else {
            let transaction = self.transaction()?;
            let run = transition_run_tx(&transaction, &command)?;
            transaction.commit()?;
            Ok(run)
        }
    }
}

fn map_attempt(row: &rusqlite::Row<'_>) -> rusqlite::Result<RunAttemptRecord> {
    Ok(RunAttemptRecord {
        attempt_id: parse_ulid(&row.get::<_, String>(0)?)
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
        run_id: parse_run_id(&row.get::<_, String>(1)?)
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
        attempt_no: row.get(2)?,
        desired_state: parse_run_state(&row.get::<_, String>(3)?)
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
        observed_state: parse_run_state(&row.get::<_, String>(4)?)
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
        started_at_ms: row.get(5)?,
        finished_at_ms: row.get(6)?,
        exit_code: row.get(7)?,
        error_code: row.get(8)?,
        error_message_redacted: row.get(9)?,
        created_at_ms: row.get(10)?,
        updated_at_ms: row.get(11)?,
    })
}

pub(crate) fn get_attempt(
    connection: &Connection,
    attempt_id: ulid::Ulid,
) -> Result<RunAttemptRecord, StoreError> {
    let attempt = find_optional(
        connection,
        "SELECT attempt_id, run_id, attempt_no, desired_state, observed_state,
             started_at_ms, finished_at_ms, exit_code, error_code,
             error_message_redacted, created_at_ms, updated_at_ms
         FROM run_attempts WHERE attempt_id = ?1",
        &[&attempt_id.to_string()],
        map_attempt,
    )?;
    require_row(attempt, "run_attempt")
}

fn start_attempt_tx(
    transaction: &rusqlite::Transaction<'_>,
    command: &StartAttemptCommand,
) -> Result<RunAttemptRecord, StoreError> {
    validate_timestamp(command.started_at_ms, "started_at_ms")?;
    let run = get_run(transaction, command.run_id)?;
    if run.desired_state.is_terminal() {
        return Err(StoreError::Conflict(
            "terminal run does not accept attempts".to_owned(),
        ));
    }
    if command.started_at_ms < run.updated_at_ms {
        return Err(StoreError::InvalidValue(
            "attempt goes back in time".to_owned(),
        ));
    }
    let expected = run
        .attempt_count
        .checked_add(1)
        .ok_or_else(|| StoreError::InvalidValue("attempt_count overflowed".to_owned()))?;
    if command.attempt_no != expected {
        return Err(StoreError::Conflict(
            "attempt_no is not the run's next one".to_owned(),
        ));
    }
    let mut event = command.event.clone();
    validate_event_run(&mut event, command.run_id);
    if event.run_id != Some(command.run_id) || event.attempt_id != Some(command.attempt_id) {
        return Err(StoreError::Conflict(
            "event does not point to run/attempt".to_owned(),
        ));
    }
    validate_outbox_aggregate(command.outbox.as_ref(), "run", &command.run_id.to_string())?;
    transaction.execute(
        "INSERT INTO run_attempts(attempt_id, run_id, attempt_no, desired_state,
             observed_state, started_at_ms, finished_at_ms, exit_code, error_code,
             error_message_redacted, created_at_ms, updated_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, NULL, NULL, NULL, ?6, ?6)",
        rusqlite::params![
            command.attempt_id.to_string(),
            command.run_id.to_string(),
            command.attempt_no,
            run_state_text(command.desired_state),
            run_state_text(command.observed_state),
            command.started_at_ms
        ],
    )?;
    transaction.execute(
        "UPDATE runs SET attempt_count = ?2, desired_state = ?3, observed_state = ?4,
             started_at_ms = COALESCE(started_at_ms, ?5), updated_at_ms = ?5
         WHERE run_id = ?1",
        rusqlite::params![
            command.run_id.to_string(),
            command.attempt_no,
            run_state_text(command.desired_state),
            run_state_text(command.observed_state),
            command.started_at_ms
        ],
    )?;
    let recorded = insert_event(transaction, &event)?;
    if !recorded.inserted {
        return Err(StoreError::Conflict(
            "attempt event already exists".to_owned(),
        ));
    }
    if let Some(outbox) = &command.outbox {
        insert_draft(transaction, outbox, recorded.seq, command.started_at_ms)?;
    }
    get_attempt(transaction, command.attempt_id)
}

fn finish_attempt_tx(
    transaction: &rusqlite::Transaction<'_>,
    command: &FinishAttemptCommand,
) -> Result<RunAttemptRecord, StoreError> {
    validate_timestamp(command.finished_at_ms, "finished_at_ms")?;
    validate_optional_text(command.error_code.as_deref(), "error_code", 128)?;
    validate_optional_text(
        command.error_message_redacted.as_deref(),
        "error_message_redacted",
        4096,
    )?;
    let attempt = get_attempt(transaction, command.attempt_id)?;
    if attempt.finished_at_ms.is_some() {
        return Err(StoreError::Conflict(
            "attempt was already finalized".to_owned(),
        ));
    }
    if command.finished_at_ms < attempt.started_at_ms {
        return Err(StoreError::InvalidValue(
            "end earlier than the attempt start".to_owned(),
        ));
    }
    let mut event = command.event.clone();
    validate_event_run(&mut event, attempt.run_id);
    if event.run_id != Some(attempt.run_id) || event.attempt_id != Some(command.attempt_id) {
        return Err(StoreError::Conflict(
            "event does not point to run/attempt".to_owned(),
        ));
    }
    validate_outbox_aggregate(command.outbox.as_ref(), "run", &attempt.run_id.to_string())?;
    transaction.execute(
        "UPDATE run_attempts SET observed_state = ?2, finished_at_ms = ?3, exit_code = ?4,
             error_code = ?5, error_message_redacted = ?6, updated_at_ms = ?3
         WHERE attempt_id = ?1",
        rusqlite::params![
            command.attempt_id.to_string(),
            run_state_text(command.observed_state),
            command.finished_at_ms,
            command.exit_code,
            command.error_code,
            command.error_message_redacted
        ],
    )?;
    transaction.execute(
        "UPDATE runs SET observed_state = ?2, updated_at_ms = ?3 WHERE run_id = ?1",
        rusqlite::params![
            attempt.run_id.to_string(),
            run_state_text(command.observed_state),
            command.finished_at_ms
        ],
    )?;
    let recorded = insert_event(transaction, &event)?;
    if !recorded.inserted {
        return Err(StoreError::Conflict(
            "completion event already exists".to_owned(),
        ));
    }
    if let Some(outbox) = &command.outbox {
        insert_draft(transaction, outbox, recorded.seq, command.finished_at_ms)?;
    }
    get_attempt(transaction, command.attempt_id)
}

fn map_binding(row: &rusqlite::Row<'_>) -> rusqlite::Result<TerminalBindingRecord> {
    Ok(TerminalBindingRecord {
        binding_id: parse_ulid(&row.get::<_, String>(0)?)
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
        attempt_id: parse_ulid(&row.get::<_, String>(1)?)
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
        core_id: row.get(2)?,
        core_instance_id: row.get(3)?,
        machine_id: row.get(4)?,
        terminal_id: row.get(5)?,
        labels: crate::validation::parse_json(&row.get::<_, String>(6)?, "labels")
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
        observed_status: row.get(7)?,
        bound_at_ms: row.get(8)?,
        released_at_ms: row.get(9)?,
    })
}

fn bind_terminal_tx(
    transaction: &rusqlite::Transaction<'_>,
    command: &BindTerminalCommand,
) -> Result<TerminalBindingRecord, StoreError> {
    validate_timestamp(command.bound_at_ms, "bound_at_ms")?;
    validate_text(&command.core_id, "core_id", 256)?;
    validate_text(&command.core_instance_id, "core_instance_id", 256)?;
    validate_text(&command.machine_id, "machine_id", 256)?;
    validate_text(&command.terminal_id, "terminal_id", 512)?;
    validate_text(&command.observed_status, "observed_status", 128)?;
    let attempt = get_attempt(transaction, command.attempt_id)?;
    if attempt.finished_at_ms.is_some() {
        return Err(StoreError::Conflict(
            "finalized attempt does not accept binding".to_owned(),
        ));
    }
    transaction.execute(
        "INSERT INTO terminal_bindings(binding_id, attempt_id, core_id, core_instance_id,
             machine_id, terminal_id, labels_json, observed_status, bound_at_ms, released_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, NULL)",
        rusqlite::params![
            command.binding_id.to_string(),
            command.attempt_id.to_string(),
            command.core_id,
            command.core_instance_id,
            command.machine_id,
            command.terminal_id,
            json_text(&command.labels)?,
            command.observed_status,
            command.bound_at_ms
        ],
    )?;
    get_binding(transaction, command.binding_id)
}

fn get_binding(
    connection: &Connection,
    binding_id: ulid::Ulid,
) -> Result<TerminalBindingRecord, StoreError> {
    let binding = find_optional(
        connection,
        "SELECT binding_id, attempt_id, core_id, core_instance_id, machine_id,
             terminal_id, labels_json, observed_status, bound_at_ms, released_at_ms
         FROM terminal_bindings WHERE binding_id = ?1",
        &[&binding_id.to_string()],
        map_binding,
    )?;
    require_row(binding, "terminal_binding")
}

impl Store {
    pub fn start_attempt(
        &mut self,
        command: StartAttemptCommand,
    ) -> Result<RunAttemptRecord, StoreError> {
        let transaction = self.transaction()?;
        let attempt = start_attempt_tx(&transaction, &command)?;
        transaction.commit()?;
        Ok(attempt)
    }

    pub fn finish_attempt(
        &mut self,
        command: FinishAttemptCommand,
    ) -> Result<RunAttemptRecord, StoreError> {
        let transaction = self.transaction()?;
        let attempt = finish_attempt_tx(&transaction, &command)?;
        transaction.commit()?;
        Ok(attempt)
    }

    pub fn get_attempt(&self, attempt_id: ulid::Ulid) -> Result<RunAttemptRecord, StoreError> {
        get_attempt(self.connection(), attempt_id)
    }

    pub fn bind_terminal(
        &mut self,
        command: BindTerminalCommand,
    ) -> Result<TerminalBindingRecord, StoreError> {
        let transaction = self.transaction()?;
        let binding = bind_terminal_tx(&transaction, &command)?;
        transaction.commit()?;
        Ok(binding)
    }

    pub fn release_terminal(
        &mut self,
        binding_id: ulid::Ulid,
        released_at_ms: i64,
    ) -> Result<TerminalBindingRecord, StoreError> {
        validate_timestamp(released_at_ms, "released_at_ms")?;
        let transaction = self.transaction()?;
        let changed = transaction.execute(
            "UPDATE terminal_bindings SET released_at_ms = ?2
             WHERE binding_id = ?1 AND released_at_ms IS NULL",
            rusqlite::params![binding_id.to_string(), released_at_ms],
        )?;
        if changed != 1 {
            return Err(StoreError::Conflict("binding is not active".to_owned()));
        }
        let binding = get_binding(&transaction, binding_id)?;
        transaction.commit()?;
        Ok(binding)
    }
}
