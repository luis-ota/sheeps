use rusqlite::{Connection, OptionalExtension};

use super::{
    find_optional, page_limit, parse_event_kind, parse_run_id, parse_ulid, require_row,
    validate_optional_text,
};
use crate::StoreError;
use crate::model::{
    AuditDecision, AuditEventInput, AuditEventRecord, EventInput, EventKind, RecordEventOutcome,
    StoredDomainEvent, StoredEvent, TimelinePage,
};
use crate::validation::{json_text, parse_json, payload_hash, validate_text, validate_timestamp};
use crate::writer::Store;

fn kind_text(kind: EventKind) -> &'static str {
    match kind {
        EventKind::RunStateChanged => "run_state_changed",
        EventKind::ApprovalRequested => "approval_requested",
        EventKind::Note => "note",
    }
}

fn map_stored_event(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredEvent> {
    let event_id =
        parse_ulid(&row.get::<_, String>(1)?).map_err(|_| rusqlite::Error::QueryReturnedNoRows)?;
    let kind = parse_event_kind(&row.get::<_, String>(4)?)
        .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?;
    let payload = parse_json(&row.get::<_, String>(5)?, "event payload")
        .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?;
    Ok(StoredEvent {
        seq: row.get(0)?,
        event: StoredDomainEvent {
            event_id,
            kind,
            payload,
        },
        run_id: row
            .get::<_, Option<String>>(2)?
            .map(|raw| parse_run_id(&raw))
            .transpose()
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
        attempt_id: row
            .get::<_, Option<String>>(3)?
            .map(|raw| parse_ulid(&raw))
            .transpose()
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
        occurred_at_ms: row.get(7)?,
        actor: row.get(8)?,
        correlation_id: row.get(9)?,
        source: row.get(10)?,
        source_event_id: row.get(11)?,
        core_instance_id: row.get(12)?,
        core_seq: row.get(13)?,
    })
}

fn duplicate_seq(
    connection: &Connection,
    sql: &str,
    params: &[&dyn rusqlite::ToSql],
    expected_kind: &str,
    expected_hash: &str,
) -> Result<Option<i64>, StoreError> {
    let existing = connection
        .query_row(sql, params, |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .optional()?;
    if let Some((seq, kind, hash)) = existing {
        if kind != expected_kind || hash != expected_hash {
            return Err(StoreError::Conflict(
                "evento duplicado com conteúdo diferente".to_owned(),
            ));
        }
        return Ok(Some(seq));
    }
    Ok(None)
}

pub(crate) fn insert_event(
    connection: &Connection,
    input: &EventInput,
) -> Result<RecordEventOutcome, StoreError> {
    validate_timestamp(input.occurred_at_ms, "occurred_at_ms")?;
    validate_optional_text(input.actor.as_deref(), "actor", 256)?;
    validate_optional_text(input.correlation_id.as_deref(), "correlation_id", 256)?;
    validate_optional_text(input.source.as_deref(), "source", 128)?;
    validate_optional_text(input.source_event_id.as_deref(), "source_event_id", 512)?;
    validate_optional_text(input.core_instance_id.as_deref(), "core_instance_id", 256)?;
    if input.core_seq.is_some() != input.core_instance_id.is_some() {
        return Err(StoreError::InvalidValue(
            "core_instance_id e core_seq devem aparecer juntos".to_owned(),
        ));
    }
    if let Some(seq) = input.core_seq {
        if seq < 0 {
            return Err(StoreError::InvalidValue(
                "core_seq deve ser >= 0".to_owned(),
            ));
        }
    }

    let hash = payload_hash(&input.payload)?;
    let kind = kind_text(input.kind);
    let event_id = input.event_id.to_string();
    if let Some(seq) = duplicate_seq(
        connection,
        "SELECT seq, kind, payload_hash FROM run_events WHERE event_id = ?1",
        &[&event_id],
        kind,
        hash.as_str(),
    )? {
        return Ok(RecordEventOutcome {
            seq,
            inserted: false,
            outbox_id: None,
        });
    }
    if let Some(source_event_id) = &input.source_event_id {
        if let Some(seq) = duplicate_seq(
            connection,
            "SELECT seq, kind, payload_hash FROM run_events WHERE source_event_id = ?1",
            &[source_event_id],
            kind,
            hash.as_str(),
        )? {
            return Ok(RecordEventOutcome {
                seq,
                inserted: false,
                outbox_id: None,
            });
        }
    }
    if let (Some(core_instance_id), Some(core_seq)) = (&input.core_instance_id, input.core_seq) {
        if let Some(seq) = duplicate_seq(
            connection,
            "SELECT seq, kind, payload_hash FROM run_events
             WHERE core_instance_id = ?1 AND core_seq = ?2",
            &[core_instance_id, &core_seq],
            kind,
            hash.as_str(),
        )? {
            return Ok(RecordEventOutcome {
                seq,
                inserted: false,
                outbox_id: None,
            });
        }
    }

    let mut run_id = input.run_id;
    if let Some(attempt_id) = input.attempt_id {
        let attempt_run_id: String = connection
            .query_row(
                "SELECT run_id FROM run_attempts WHERE attempt_id = ?1",
                [attempt_id.to_string()],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(StoreError::NotFound("run_attempt"))?;
        let attempt_run_id = parse_run_id(&attempt_run_id)?;
        if run_id.is_some_and(|run_id| run_id != attempt_run_id) {
            return Err(StoreError::Conflict(
                "attempt não pertence ao run do evento".to_owned(),
            ));
        }
        run_id = Some(attempt_run_id);
    }

    connection.execute(
        "INSERT INTO run_events(event_id, run_id, attempt_id, kind, payload_json,
             payload_hash, occurred_at_ms, actor, correlation_id, source,
             source_event_id, core_instance_id, core_seq)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        rusqlite::params![
            event_id,
            run_id.map(|id| id.to_string()),
            input.attempt_id.map(|id| id.to_string()),
            kind,
            json_text(&input.payload)?,
            hash.as_str(),
            input.occurred_at_ms,
            input.actor,
            input.correlation_id,
            input.source,
            input.source_event_id,
            input.core_instance_id,
            input.core_seq
        ],
    )?;
    let seq = connection.last_insert_rowid();
    Ok(RecordEventOutcome {
        seq,
        inserted: true,
        outbox_id: None,
    })
}

pub(crate) fn timeline(
    connection: &Connection,
    run_id: sheeps_core::ids::RunId,
    page: &TimelinePage,
) -> Result<Vec<StoredEvent>, StoreError> {
    require_row(
        find_optional(
            connection,
            "SELECT run_id FROM runs WHERE run_id = ?1",
            &[&run_id.to_string()],
            |row| row.get::<_, String>(0),
        )?,
        "run",
    )?;
    let limit = page_limit(page.limit)?;
    let after_seq = page.after_seq.unwrap_or(0);
    if after_seq < 0 {
        return Err(StoreError::InvalidValue(
            "after_seq deve ser >= 0".to_owned(),
        ));
    }
    let mut statement = connection.prepare(
        "SELECT seq, event_id, run_id, attempt_id, kind, payload_json, payload_hash,
             occurred_at_ms, actor, correlation_id, source, source_event_id,
             core_instance_id, core_seq
         FROM run_events WHERE run_id = ?1 AND seq > ?2
         ORDER BY seq ASC LIMIT ?3",
    )?;
    statement
        .query_map(
            rusqlite::params![run_id.to_string(), after_seq, limit],
            map_stored_event,
        )?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(StoreError::from_sqlite)
}

fn decision_text(decision: AuditDecision) -> &'static str {
    match decision {
        AuditDecision::Allowed => "allowed",
        AuditDecision::Denied => "denied",
        AuditDecision::Observed => "observed",
    }
}

fn parse_decision(raw: &str) -> Result<AuditDecision, StoreError> {
    match raw {
        "allowed" => Ok(AuditDecision::Allowed),
        "denied" => Ok(AuditDecision::Denied),
        "observed" => Ok(AuditDecision::Observed),
        _ => Err(StoreError::Corrupt),
    }
}

fn map_audit(row: &rusqlite::Row<'_>) -> rusqlite::Result<AuditEventRecord> {
    Ok(AuditEventRecord {
        seq: row.get(0)?,
        event_id: parse_ulid(&row.get::<_, String>(1)?)
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
        actor: row.get(2)?,
        action: row.get(3)?,
        resource_type: row.get(4)?,
        resource_id: row.get(5)?,
        decision: parse_decision(&row.get::<_, String>(6)?)
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
        policy_version: row.get(7)?,
        payload: parse_json(&row.get::<_, String>(8)?, "audit payload")
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
        correlation_id: row.get(10)?,
        occurred_at_ms: row.get(11)?,
    })
}

pub(crate) fn insert_audit(
    connection: &Connection,
    input: &AuditEventInput,
) -> Result<i64, StoreError> {
    validate_timestamp(input.occurred_at_ms, "occurred_at_ms")?;
    validate_text(&input.actor, "actor", 256)?;
    validate_text(&input.action, "action", 200)?;
    validate_text(&input.resource_type, "resource_type", 128)?;
    validate_text(&input.resource_id, "resource_id", 512)?;
    validate_optional_text(input.policy_version.as_deref(), "policy_version", 128)?;
    validate_optional_text(input.correlation_id.as_deref(), "correlation_id", 256)?;
    let hash = payload_hash(&input.payload)?;
    let event_id = input.event_id.to_string();
    let existing: Option<(i64, String)> = connection
        .query_row(
            "SELECT seq, payload_hash FROM audit_events WHERE event_id = ?1",
            [&event_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    if let Some((seq, existing_hash)) = existing {
        if existing_hash != hash.as_str() {
            return Err(StoreError::Conflict(
                "auditoria duplicada com hash diferente".to_owned(),
            ));
        }
        return Ok(seq);
    }
    connection.execute(
        "INSERT INTO audit_events(event_id, actor, action, resource_type, resource_id,
             decision, policy_version, payload_json, payload_hash, correlation_id, occurred_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        rusqlite::params![
            event_id,
            input.actor,
            input.action,
            input.resource_type,
            input.resource_id,
            decision_text(input.decision),
            input.policy_version,
            json_text(&input.payload)?,
            hash.as_str(),
            input.correlation_id,
            input.occurred_at_ms
        ],
    )?;
    Ok(connection.last_insert_rowid())
}

pub(crate) fn list_audit(
    connection: &Connection,
    resource_type: &str,
    resource_id: &str,
    limit: u32,
) -> Result<Vec<AuditEventRecord>, StoreError> {
    let limit = page_limit(limit)?;
    let mut statement = connection.prepare(
        "SELECT seq, event_id, actor, action, resource_type, resource_id, decision,
             policy_version, payload_json, payload_hash, correlation_id, occurred_at_ms
         FROM audit_events WHERE resource_type = ?1 AND resource_id = ?2
         ORDER BY seq ASC LIMIT ?3",
    )?;
    statement
        .query_map(
            rusqlite::params![resource_type, resource_id, limit],
            map_audit,
        )?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(StoreError::from_sqlite)
}

impl Store {
    pub fn record_event(
        &mut self,
        command: crate::model::RecordEventCommand,
    ) -> Result<RecordEventOutcome, StoreError> {
        let transaction = self.transaction()?;
        let mut outcome = insert_event(&transaction, &command.event)?;
        if let Some(outbox) = &command.outbox {
            if !outcome.inserted {
                return Err(StoreError::Conflict(
                    "evento duplicado não pode gerar nova outbox".to_owned(),
                ));
            }
            let outbox_id = crate::outbox::insert_draft(
                &transaction,
                outbox,
                outcome.seq,
                command.event.occurred_at_ms,
            )?;
            outcome.outbox_id = Some(outbox_id);
        }
        transaction.commit()?;
        Ok(outcome)
    }

    pub fn timeline(
        &self,
        run_id: sheeps_core::ids::RunId,
        page: &TimelinePage,
    ) -> Result<Vec<StoredEvent>, StoreError> {
        timeline(self.connection(), run_id, page)
    }

    pub fn record_audit(&mut self, event: AuditEventInput) -> Result<i64, StoreError> {
        let transaction = self.transaction()?;
        let seq = insert_audit(&transaction, &event)?;
        transaction.commit()?;
        Ok(seq)
    }

    pub fn list_audit(
        &self,
        resource_type: &str,
        resource_id: &str,
        limit: u32,
    ) -> Result<Vec<AuditEventRecord>, StoreError> {
        list_audit(self.connection(), resource_type, resource_id, limit)
    }

    /// Returns the newest matching audit record, without allowing unrelated or
    /// older records to hide a later decision beyond a bounded page.
    pub fn latest_audit(
        &self,
        resource_type: &str,
        resource_id: &str,
        action: &str,
        decision: AuditDecision,
    ) -> Result<Option<AuditEventRecord>, StoreError> {
        let sql = "SELECT seq, event_id, actor, action, resource_type, resource_id, decision,
                          policy_version, payload_json, payload_hash, correlation_id, occurred_at_ms
                   FROM audit_events
                   WHERE resource_type = ?1 AND resource_id = ?2 AND action = ?3 AND decision = ?4
                   ORDER BY seq DESC LIMIT 1";
        self.connection()
            .query_row(
                sql,
                rusqlite::params![resource_type, resource_id, action, decision_text(decision)],
                map_audit,
            )
            .optional()
            .map_err(StoreError::from_sqlite)
    }
}
