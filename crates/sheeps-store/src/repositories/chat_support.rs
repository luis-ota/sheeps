//! Internal chat repository helpers: row mapping, sequence, derived state,
//! events and the hash-chained audit trail.
//!
//! Vocabulary parsing is centralized: every enum exposes `from_word`, which is
//! the same string serde writes, so the store never keeps a second table.

use rusqlite::{Connection, OptionalExtension, Transaction};
use sha2::{Digest, Sha256};
use sheeps_core::chat::{
    AckEvidence, ChatApproval, ChatApprovalId, ChatEventId, DecisionScope, GateState, Grant,
    GrantId, MessageId, Part, PartId, QueueItemId, QueueState, RiskClass, SessionId, SessionState,
    StateInputs, Turn, TurnState, derive_state,
};
use sheeps_core::hash::ContentHash;
use sheeps_core::time::Timestamp;

use super::parse_bot_id;
use crate::StoreError;
use crate::chat_model::*;
use crate::validation::{json_text, parse_json};

pub(crate) const SESSION_COLUMNS: &str = "id, flock_id, bot_id, title, state, paused, connection, \
     adapter_id, terminal_binding_json, terminal_generation, last_seq, created_at_ms, updated_at_ms, \
     archived_at_ms, sheep_bot_id";

pub(crate) const QUEUE_COLUMNS: &str = "id, session_id, seq, state, body, dispatch_attempts, \
     created_at_ms, updated_at_ms, dispatched_at_ms, acked_at_ms, ack_deadline_at_ms, \
     cancel_requested_at_ms, retry_of, nonce, ack_evidence_json";

pub(crate) const TURN_COLUMNS: &str = "id, session_id, request_message_id, queue_item_id, attempt, \
     state, nonce, started_at_ms, ended_at_ms, exit_code, error_class, ack_evidence_json, \
     created_at_ms";

pub(crate) const APPROVAL_COLUMNS: &str = "id, session_id, turn_id, action_kind, command_json, \
     command_hash, risk_class, affected_paths_json, reason, policy_version, state, scope, \
     requested_at_ms, expires_at_ms, decided_at_ms, decided_by, decision_note, \
     display_nonce, displayed_at_ms";

pub(crate) const GRANT_COLUMNS: &str = "id, approval_id, session_id, scope, command_hash, \
     paths_json, issued_by, issued_at_ms, expires_at_ms, revoked_at_ms, used_at_ms, used_turn_id, \
     turn_id";

pub(crate) fn corrupt<E>(error: E) -> rusqlite::Error
where
    E: std::error::Error + Send + Sync + 'static,
{
    rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(error))
}

fn vocabulary<T>(raw: &str, parse: fn(&str) -> Option<T>) -> rusqlite::Result<T> {
    parse(raw).ok_or_else(|| corrupt(StoreError::Corrupt))
}

pub(crate) fn ms(at: Timestamp) -> i64 {
    i64::try_from(at.as_millis()).unwrap_or(i64::MAX)
}

pub(crate) fn ts(value: i64) -> Timestamp {
    Timestamp::from_millis(u64::try_from(value).unwrap_or(0))
}

pub(crate) fn parse_session(raw: &str) -> Result<SessionId, StoreError> {
    SessionId::parse(raw).map_err(|_| StoreError::Corrupt)
}

pub(crate) fn parse_message(raw: &str) -> Result<MessageId, StoreError> {
    MessageId::parse(raw).map_err(|_| StoreError::Corrupt)
}

pub(crate) fn parse_queue_item(raw: &str) -> Result<QueueItemId, StoreError> {
    QueueItemId::parse(raw).map_err(|_| StoreError::Corrupt)
}

pub(crate) fn parse_turn(raw: &str) -> Result<sheeps_core::chat::TurnId, StoreError> {
    sheeps_core::chat::TurnId::parse(raw).map_err(|_| StoreError::Corrupt)
}

pub(crate) fn parse_approval(raw: &str) -> Result<ChatApprovalId, StoreError> {
    ChatApprovalId::parse(raw).map_err(|_| StoreError::Corrupt)
}

pub(crate) fn map_session(row: &rusqlite::Row<'_>) -> rusqlite::Result<ChatSessionRecord> {
    Ok(ChatSessionRecord {
        id: SessionId::parse(&row.get::<_, String>(0)?).map_err(corrupt)?,
        flock_id: row.get(1)?,
        bot_id: row.get(2)?,
        sheep_bot_id: row
            .get::<_, Option<String>>(14)?
            .map(|raw| parse_bot_id(&raw))
            .transpose()
            .map_err(corrupt)?,
        title: row.get(3)?,
        state: vocabulary(&row.get::<_, String>(4)?, SessionState::from_word)?,
        paused: row.get::<_, i64>(5)? != 0,
        connection: vocabulary(&row.get::<_, String>(6)?, ChatConnection::from_word)?,
        adapter_id: row.get(7)?,
        terminal_binding: row
            .get::<_, Option<String>>(8)?
            .map(|raw| parse_json(&raw, "terminal binding"))
            .transpose()
            .map_err(corrupt)?,
        terminal_generation: row.get::<_, i64>(9)? as u32,
        last_seq: row.get::<_, i64>(10)? as u64,
        created_at: ts(row.get(11)?),
        updated_at: ts(row.get(12)?),
        archived_at: row.get::<_, Option<i64>>(13)?.map(ts),
    })
}

pub(crate) fn map_queue_item(row: &rusqlite::Row<'_>) -> rusqlite::Result<QueueItemRecord> {
    Ok(QueueItemRecord {
        id: QueueItemId::parse(&row.get::<_, String>(0)?).map_err(corrupt)?,
        session_id: SessionId::parse(&row.get::<_, String>(1)?).map_err(corrupt)?,
        seq: row.get::<_, i64>(2)? as u64,
        state: vocabulary(&row.get::<_, String>(3)?, QueueState::from_word)?,
        body: row.get(4)?,
        dispatch_attempts: row.get::<_, i64>(5)? as u32,
        created_at: ts(row.get(6)?),
        updated_at: ts(row.get(7)?),
        dispatched_at: row.get::<_, Option<i64>>(8)?.map(ts),
        acked_at: row.get::<_, Option<i64>>(9)?.map(ts),
        ack_deadline_at: row.get::<_, Option<i64>>(10)?.map(ts),
        cancel_requested_at: row.get::<_, Option<i64>>(11)?.map(ts),
        retry_of: row
            .get::<_, Option<String>>(12)?
            .map(|raw| QueueItemId::parse(&raw).map_err(corrupt))
            .transpose()?,
        nonce: row.get(13)?,
        ack_evidence: row
            .get::<_, Option<String>>(14)?
            .map(|raw| parse_json::<AckEvidence>(&raw, "ack evidence"))
            .transpose()
            .map_err(corrupt)?,
    })
}

pub(crate) fn map_turn(row: &rusqlite::Row<'_>) -> rusqlite::Result<Turn> {
    Ok(Turn {
        id: sheeps_core::chat::TurnId::parse(&row.get::<_, String>(0)?).map_err(corrupt)?,
        session_id: SessionId::parse(&row.get::<_, String>(1)?).map_err(corrupt)?,
        request_message_id: MessageId::parse(&row.get::<_, String>(2)?).map_err(corrupt)?,
        queue_item_id: QueueItemId::parse(&row.get::<_, String>(3)?).map_err(corrupt)?,
        attempt: row.get::<_, i64>(4)? as u32,
        state: vocabulary(&row.get::<_, String>(5)?, TurnState::from_word)?,
        nonce: row.get(6)?,
        started_at: row.get::<_, Option<i64>>(7)?.map(ts),
        ended_at: row.get::<_, Option<i64>>(8)?.map(ts),
        exit_code: row.get(9)?,
        error_class: row.get(10)?,
        ack_evidence: row
            .get::<_, Option<String>>(11)?
            .map(|raw| parse_json::<AckEvidence>(&raw, "turn evidence"))
            .transpose()
            .map_err(corrupt)?,
        created_at: ts(row.get(12)?),
    })
}

pub(crate) fn map_approval(row: &rusqlite::Row<'_>) -> rusqlite::Result<ChatApproval> {
    let raw_command: String = row.get(4)?;
    let command: sheeps_core::chat::ActionCommand =
        parse_json(&raw_command, "approval command").map_err(corrupt)?;
    let raw_hash: String = row.get(5)?;
    let command_hash = ContentHash::from_hex(&raw_hash).map_err(corrupt)?;
    let raw_paths: String = row.get(7)?;
    let _paths: serde_json::Value = parse_json(&raw_paths, "approval paths").map_err(corrupt)?;
    Ok(ChatApproval {
        id: ChatApprovalId::parse(&row.get::<_, String>(0)?).map_err(corrupt)?,
        session_id: SessionId::parse(&row.get::<_, String>(1)?).map_err(corrupt)?,
        turn_id: row
            .get::<_, Option<String>>(2)?
            .map(|raw| parse_turn(&raw).map_err(corrupt))
            .transpose()?,
        command,
        command_hash,
        risk_class: vocabulary(&row.get::<_, String>(6)?, RiskClass::from_word)?,
        reason: row.get(8)?,
        policy_version: row.get(9)?,
        state: vocabulary(&row.get::<_, String>(10)?, GateState::from_word)?,
        scope: row
            .get::<_, Option<String>>(11)?
            .map(|raw| vocabulary(&raw, DecisionScope::from_word))
            .transpose()?,
        requested_at: ts(row.get(12)?),
        expires_at: ts(row.get(13)?),
        decided_at: row.get::<_, Option<i64>>(14)?.map(ts),
        decided_by: row.get(15)?,
        decision_note: row.get(16)?,
    })
}

pub(crate) fn map_grant(row: &rusqlite::Row<'_>) -> rusqlite::Result<Grant> {
    Ok(Grant {
        id: GrantId::parse(&row.get::<_, String>(0)?).map_err(corrupt)?,
        approval_id: ChatApprovalId::parse(&row.get::<_, String>(1)?).map_err(corrupt)?,
        session_id: SessionId::parse(&row.get::<_, String>(2)?).map_err(corrupt)?,
        scope: vocabulary(&row.get::<_, String>(3)?, DecisionScope::from_word)?,
        command_hash: ContentHash::from_hex(&row.get::<_, String>(4)?).map_err(corrupt)?,
        paths: parse_json(&row.get::<_, String>(5)?, "grant paths").map_err(corrupt)?,
        issued_by: row.get(6)?,
        issued_at: ts(row.get(7)?),
        expires_at: ts(row.get(8)?),
        revoked_at: row.get::<_, Option<i64>>(9)?.map(ts),
        used_at: row.get::<_, Option<i64>>(10)?.map(ts),
        used_turn_id: row
            .get::<_, Option<String>>(11)?
            .map(|raw| parse_turn(&raw).map_err(corrupt))
            .transpose()?,
        turn_id: row
            .get::<_, Option<String>>(12)?
            .map(|raw| parse_turn(&raw).map_err(corrupt))
            .transpose()?,
    })
}

/// Allocates the session's next sequence and updates `updated_at`.
pub(crate) fn next_seq(
    transaction: &Transaction<'_>,
    session: SessionId,
    now: Timestamp,
) -> Result<u64, StoreError> {
    transaction
        .query_row(
            "UPDATE chat_sessions SET last_seq = last_seq + 1, updated_at_ms = ?2
             WHERE id = ?1 RETURNING last_seq",
            rusqlite::params![session.to_string(), ms(now)],
            |row| row.get::<_, i64>(0),
        )
        .map(|seq| seq as u64)
        .map_err(|error| match error {
            rusqlite::Error::QueryReturnedNoRows => StoreError::NotFound("chat session"),
            other => StoreError::from_sqlite(other),
        })
}

/// Records one UI replay event without allocating another sequence when the
/// caller already allocated one in the same transaction.
pub(crate) fn insert_event(
    transaction: &Transaction<'_>,
    id: ChatEventId,
    session: SessionId,
    seq: u64,
    kind: &str,
    payload: &serde_json::Value,
    now: Timestamp,
) -> Result<(), StoreError> {
    transaction.execute(
        "INSERT INTO session_events(id, session_id, seq, kind, payload_json, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        rusqlite::params![
            id.to_string(),
            session.to_string(),
            seq as i64,
            kind,
            json_text(payload)?,
            ms(now)
        ],
    )?;
    Ok(())
}

/// Previous audit hash; an empty chain starts at zeros.
fn previous_audit_hash(connection: &Connection) -> Result<String, StoreError> {
    connection
        .query_row(
            "SELECT hash FROM chat_audit ORDER BY rowid DESC LIMIT 1",
            [],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map(|value| value.unwrap_or_else(|| "0".repeat(64)))
        .map_err(StoreError::from_sqlite)
}

/// Appends one chained row to the chat audit trail.
pub(crate) fn append_audit(
    transaction: &Transaction<'_>,
    id: impl Into<String>,
    now: Timestamp,
    actor_kind: &str,
    actor_id: Option<&str>,
    kind: &str,
    subject: &serde_json::Value,
) -> Result<(), StoreError> {
    let prev = previous_audit_hash(transaction)?;
    let subject_text = serde_json::to_string(subject)
        .map_err(|_| StoreError::InvalidValue("audit subject".to_owned()))?;
    let mut hasher = Sha256::new();
    hasher.update(prev.as_bytes());
    hasher.update(b"\n");
    hasher.update(ms(now).to_string().as_bytes());
    hasher.update(b"\n");
    hasher.update(actor_kind.as_bytes());
    hasher.update(b"\n");
    hasher.update(actor_id.unwrap_or("").as_bytes());
    hasher.update(b"\n");
    hasher.update(kind.as_bytes());
    hasher.update(b"\n");
    hasher.update(subject_text.as_bytes());
    let hash = format!("{:x}", hasher.finalize());
    transaction.execute(
        "INSERT INTO chat_audit(id, at_ms, actor_kind, actor_id, kind, subject_json,
             prev_hash, hash)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        rusqlite::params![
            id.into(),
            ms(now),
            actor_kind,
            actor_id,
            kind,
            subject_text,
            prev,
            hash
        ],
    )?;
    Ok(())
}

/// Recomputes and persists the session's derived state.
pub(crate) fn refresh_session_state(
    transaction: &Transaction<'_>,
    session: SessionId,
    now: Timestamp,
) -> Result<SessionState, StoreError> {
    let paused: i64 = transaction.query_row(
        "SELECT paused FROM chat_sessions WHERE id = ?1",
        [session.to_string()],
        |row| row.get(0),
    )?;
    let connection: String = transaction.query_row(
        "SELECT connection FROM chat_sessions WHERE id = ?1",
        [session.to_string()],
        |row| row.get(0),
    )?;
    let archived: Option<i64> = transaction.query_row(
        "SELECT archived_at_ms FROM chat_sessions WHERE id = ?1",
        [session.to_string()],
        |row| row.get(0),
    )?;
    let gate_pending: i64 = transaction.query_row(
        "SELECT count(*) FROM chat_approvals WHERE session_id = ?1 AND state = 'pending'",
        [session.to_string()],
        |row| row.get(0),
    )?;
    let open_turns: i64 = transaction.query_row(
        "SELECT count(*) FROM turns WHERE session_id = ?1
         AND state IN ('pending', 'running', 'waiting_human')",
        [session.to_string()],
        |row| row.get(0),
    )?;
    let dispatching: i64 = transaction.query_row(
        "SELECT count(*) FROM queue_items WHERE session_id = ?1 AND state = 'dispatching'",
        [session.to_string()],
        |row| row.get(0),
    )?;
    let queued: i64 = transaction.query_row(
        "SELECT count(*) FROM queue_items WHERE session_id = ?1 AND state = 'queued'",
        [session.to_string()],
        |row| row.get(0),
    )?;
    let state = derive_state(StateInputs {
        archived: archived.is_some(),
        paused: paused != 0,
        gate_pending: gate_pending > 0,
        turn_running: open_turns > 0,
        dispatching: dispatching > 0,
        queued: queued > 0,
        disconnected: connection == ChatConnection::Disconnected.word(),
        unconfirmable: connection == ChatConnection::Unknown.word(),
    });
    transaction.execute(
        "UPDATE chat_sessions SET state = ?2, updated_at_ms = ?3 WHERE id = ?1",
        rusqlite::params![session.to_string(), state.word(), ms(now)],
    )?;
    Ok(state)
}

/// Converts domain gate errors into store errors without leaking payloads.
pub(crate) fn gate_error(error: sheeps_core::chat::GateError) -> StoreError {
    StoreError::InvalidValue(error.to_string())
}

pub(crate) fn part_from_row(
    id: &str,
    ordinal: i64,
    payload: String,
) -> Result<ChatPartRecord, StoreError> {
    Ok(ChatPartRecord {
        id: PartId::parse(id).map_err(|_| StoreError::Corrupt)?,
        ordinal: ordinal as u32,
        part: parse_json::<Part>(&payload, "message part")?,
    })
}
