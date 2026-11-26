//! Durable delivery queue: loading, claiming and dispatch recording.
//!
//! Every mutation loads the domain [`QueueItem`], applies one typed transition
//! and persists the result in the same transaction as the event and audit row.
//! Forbidden transitions are rejected by the domain machine, never by SQL.

use sheeps_core::chat::{
    ChatEventId, MessageId, QueueError, QueueItem, QueueItemId, QueueState, SessionId,
    dispatch_guard, validate_items,
};
use sheeps_core::time::Timestamp;
use ulid::Ulid;

use super::chat_sessions::get_session;
use super::chat_support::{
    QUEUE_COLUMNS, TURN_COLUMNS, append_audit, insert_event, map_queue_item, map_turn, ms, next_seq,
};
use crate::StoreError;
use crate::chat_model::QueueItemRecord;
use crate::validation::{json_text, validate_text};
use crate::writer::Store;

pub(crate) fn item_to_domain(item: &QueueItemRecord) -> QueueItem {
    QueueItem {
        id: item.id,
        session_id: item.session_id,
        seq: item.seq,
        state: item.state,
        body: item.body.clone(),
        dispatch_attempts: item.dispatch_attempts,
        created_at: item.created_at,
        updated_at: item.updated_at,
        dispatched_at: item.dispatched_at,
        acked_at: item.acked_at,
        ack_deadline_at: item.ack_deadline_at,
        cancel_requested_at: item.cancel_requested_at,
        nonce: item.nonce.clone(),
        retry_of: item.retry_of,
        ack_evidence: item.ack_evidence.clone(),
    }
}

/// Persists the whole mutable part of one item. There is no other writer of
/// queue state in the store.
pub(crate) fn persist_item(
    transaction: &rusqlite::Transaction<'_>,
    item: &QueueItem,
) -> Result<(), StoreError> {
    let evidence = item.ack_evidence.as_ref().map(json_text).transpose()?;
    transaction.execute(
        "UPDATE queue_items SET state = ?2, updated_at_ms = ?3, dispatch_attempts = ?4,
             dispatched_at_ms = ?5, acked_at_ms = ?6, ack_deadline_at_ms = ?7,
             cancel_requested_at_ms = ?8, nonce = ?9, ack_evidence_json = ?10
         WHERE id = ?1",
        rusqlite::params![
            item.id.to_string(),
            item.state.word(),
            ms(item.updated_at),
            i64::from(item.dispatch_attempts),
            item.dispatched_at.map(ms),
            item.acked_at.map(ms),
            item.ack_deadline_at.map(ms),
            item.cancel_requested_at.map(ms),
            item.nonce,
            evidence
        ],
    )?;
    Ok(())
}

pub(crate) fn transition_error(error: QueueError) -> StoreError {
    StoreError::Conflict(error.to_string())
}

pub(crate) fn load_item(
    connection: &rusqlite::Connection,
    item: QueueItemId,
) -> Result<QueueItemRecord, StoreError> {
    let sql = format!("SELECT {QUEUE_COLUMNS} FROM queue_items WHERE id = ?1");
    let record = super::find_optional(connection, &sql, &[&item.to_string()], map_queue_item)?;
    record.ok_or(StoreError::NotFound("queue item"))
}

pub(crate) fn load_turn(
    connection: &rusqlite::Connection,
    turn: sheeps_core::chat::TurnId,
) -> Result<sheeps_core::chat::Turn, StoreError> {
    let sql = format!("SELECT {TURN_COLUMNS} FROM turns WHERE id = ?1");
    let record = super::find_optional(connection, &sql, &[&turn.to_string()], map_turn)?;
    record.ok_or(StoreError::NotFound("turn"))
}

pub(crate) fn turn_for_item(
    connection: &rusqlite::Connection,
    item: QueueItemId,
) -> Result<Option<sheeps_core::chat::Turn>, StoreError> {
    let sql = format!("SELECT {TURN_COLUMNS} FROM turns WHERE queue_item_id = ?1");
    super::find_optional(connection, &sql, &[&item.to_string()], map_turn)
}

pub(crate) fn validate_session_items(
    connection: &rusqlite::Connection,
    session: SessionId,
) -> Result<(), StoreError> {
    let sql = format!("SELECT {QUEUE_COLUMNS} FROM queue_items WHERE session_id = ?1 ORDER BY seq");
    let mut statement = connection.prepare(&sql).map_err(StoreError::from_sqlite)?;
    let rows = statement
        .query_map([session.to_string()], map_queue_item)
        .map_err(StoreError::from_sqlite)?;
    let mut items = Vec::new();
    for row in rows {
        items.push(item_to_domain(&row.map_err(StoreError::from_sqlite)?));
    }
    validate_items(&items)
        .map_err(|_| StoreError::InvariantViolation("chat queue invariant".to_owned()))
}

pub(crate) fn event(
    transaction: &rusqlite::Transaction<'_>,
    session: SessionId,
    kind: &str,
    payload: &serde_json::Value,
    now: Timestamp,
) -> Result<u64, StoreError> {
    let seq = next_seq(transaction, session, now)?;
    insert_event(
        transaction,
        ChatEventId::from_ulid(Ulid::new()),
        session,
        seq,
        kind,
        payload,
        now,
    )?;
    Ok(seq)
}

impl Store {
    /// Claims the first queued item. Returns `None` when the session cannot
    /// dispatch now (paused, gate, item in flight or empty queue).
    pub fn claim_chat_item(
        &mut self,
        session: SessionId,
        now: Timestamp,
    ) -> Result<Option<QueueItemRecord>, StoreError> {
        let transaction = self.transaction()?;
        let snapshot = get_session(&transaction, session)?;
        if snapshot.paused || snapshot.archived_at.is_some() {
            return Ok(None);
        }
        if snapshot.connection != crate::chat_model::ChatConnection::Ok {
            return Ok(None);
        }
        let in_flight: i64 = transaction
            .query_row(
                "SELECT count(*) FROM queue_items WHERE session_id = ?1
                 AND state IN ('dispatching', 'dispatched')",
                [session.to_string()],
                |row| row.get(0),
            )
            .map_err(StoreError::from_sqlite)?;
        if dispatch_guard(snapshot.state, in_flight as usize).is_err() {
            return Ok(None);
        }
        let sql = format!(
            "SELECT {QUEUE_COLUMNS} FROM queue_items WHERE session_id = ?1 AND state = 'queued'
             ORDER BY seq LIMIT 1"
        );
        let Some(record) =
            super::find_optional(&transaction, &sql, &[&session.to_string()], map_queue_item)?
        else {
            return Ok(None);
        };
        let mut item = item_to_domain(&record);
        item.claim(now).map_err(transition_error)?;
        persist_item(&transaction, &item)?;
        event(
            &transaction,
            session,
            "queue.dispatching",
            &serde_json::json!({
                "queue_item_id": item.id.to_string(),
                "seq": item.seq,
                "attempt": item.dispatch_attempts,
            }),
            now,
        )?;
        append_audit(
            &transaction,
            format!("aud_{}", Ulid::new()),
            now,
            "system",
            None,
            "queue.dispatched_attempt",
            &serde_json::json!({
                "session_id": session.to_string(),
                "queue_item_id": item.id.to_string(),
                "seq": item.seq,
            }),
        )?;
        refresh_state(&transaction, session, now)?;
        validate_session_items(&transaction, session)?;
        transaction.commit()?;
        self.chat_queue_item(item.id).map(Some)
    }

    /// Reads one item by id.
    pub fn chat_queue_item(&mut self, item: QueueItemId) -> Result<QueueItemRecord, StoreError> {
        load_item(self.connection(), item)
    }

    /// Confirms the write with the open turn and the ack deadline.
    pub fn record_chat_dispatch(
        &mut self,
        item: QueueItemId,
        turn: sheeps_core::chat::Turn,
        ack_deadline: Timestamp,
        now: Timestamp,
    ) -> Result<(QueueItemRecord, sheeps_core::chat::Turn), StoreError> {
        let transaction = self.transaction()?;
        let current = load_item(&transaction, item)?;
        if current.state != QueueState::Dispatching {
            return Err(StoreError::Conflict(
                "queue item is not dispatching".to_owned(),
            ));
        }
        if current.session_id != turn.session_id {
            return Err(StoreError::InvalidValue(
                "turn session differs from item".to_owned(),
            ));
        }
        if turn.queue_item_id != item {
            return Err(StoreError::InvalidValue(
                "turn queue item differs from dispatch".to_owned(),
            ));
        }
        validate_text(&turn.nonce, "nonce", 128)?;
        let mut domain_item = item_to_domain(&current);
        domain_item
            .confirm_dispatch(turn.nonce.clone(), ack_deadline, now)
            .map_err(transition_error)?;
        persist_item(&transaction, &domain_item)?;
        let evidence = turn.ack_evidence.as_ref().map(json_text).transpose()?;
        transaction.execute(
            "INSERT INTO turns(id, session_id, request_message_id, queue_item_id, attempt,
                 state, nonce, started_at_ms, ended_at_ms, exit_code, error_class,
                 ack_evidence_json, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            rusqlite::params![
                turn.id.to_string(),
                turn.session_id.to_string(),
                turn.request_message_id.to_string(),
                turn.queue_item_id.to_string(),
                i64::from(turn.attempt),
                turn.state.word(),
                turn.nonce,
                turn.started_at.map(ms),
                turn.ended_at.map(ms),
                turn.exit_code,
                turn.error_class,
                evidence,
                ms(turn.created_at)
            ],
        )?;
        event(
            &transaction,
            turn.session_id,
            "queue.dispatched",
            &serde_json::json!({
                "queue_item_id": item.to_string(),
                "turn_id": turn.id.to_string(),
                "seq": current.seq,
            }),
            now,
        )?;
        append_audit(
            &transaction,
            format!("aud_{}", Ulid::new()),
            now,
            "system",
            None,
            "queue.dispatched",
            &serde_json::json!({
                "session_id": turn.session_id.to_string(),
                "queue_item_id": item.to_string(),
                "turn_id": turn.id.to_string(),
            }),
        )?;
        refresh_state(&transaction, turn.session_id, now)?;
        validate_session_items(&transaction, turn.session_id)?;
        transaction.commit()?;
        Ok((
            load_item(self.connection(), item)?,
            load_turn(self.connection(), turn.id)?,
        ))
    }

    /// Message that originated an item, found by sequence.
    pub fn chat_message_at_seq(
        &mut self,
        session: SessionId,
        seq: u64,
    ) -> Result<Option<MessageId>, StoreError> {
        let raw = super::find_optional(
            self.connection(),
            "SELECT id FROM messages WHERE session_id = ?1 AND seq = ?2",
            &[&session.to_string(), &(seq as i64)],
            |row| row.get::<_, String>(0),
        )?;
        raw.map(|raw| MessageId::parse(&raw).map_err(|_| StoreError::Corrupt))
            .transpose()
    }

    /// I3/I4/I6 consistency for one session (boot and tests).
    pub fn check_chat_consistency(&mut self, session: SessionId) -> Result<(), StoreError> {
        validate_session_items(self.connection(), session)
    }

    /// Parts of a message (diagnostics and tests).
    pub fn chat_message_parts(
        &mut self,
        message: MessageId,
    ) -> Result<Vec<crate::chat_model::ChatPartRecord>, StoreError> {
        super::chat_timeline::parts_for(self.connection(), message)
    }

    /// Visible sequence of an item; used to show `resend of #n`.
    pub fn chat_item_seq(&mut self, item: QueueItemId) -> Result<u64, StoreError> {
        Ok(load_item(self.connection(), item)?.seq)
    }
}

pub(crate) fn refresh_state(
    transaction: &rusqlite::Transaction<'_>,
    session: SessionId,
    now: Timestamp,
) -> Result<(), StoreError> {
    super::chat_support::refresh_session_state(transaction, session, now).map(|_| ())
}
