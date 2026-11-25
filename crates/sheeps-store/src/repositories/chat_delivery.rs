//! Delivery outcomes: ack, failure, unknown, cancellation and human resend.

use sheeps_core::chat::{
    AckEvidence, AckKind, Part, QueueItemId, QueueState, SessionId, TurnState,
};
use sheeps_core::time::Timestamp;
use ulid::Ulid;

use super::chat_queue::{
    event, item_to_domain, load_item, persist_item, refresh_state, transition_error, turn_for_item,
    validate_session_items,
};
use super::chat_support::{QUEUE_COLUMNS, append_audit, map_queue_item, ms, next_seq};
use super::chat_turn::close_turn_for_item;
use crate::StoreError;
use crate::chat_model::{NewChatMessage, NewChatPart, QueueItemRecord, ResendChatItem};
use crate::validation::{json_text, validate_text};
use crate::writer::Store;

impl Store {
    /// Confirms delivery with evidence. This is the only path to `acked`.
    pub fn ack_chat_item(
        &mut self,
        item: QueueItemId,
        evidence: AckEvidence,
        now: Timestamp,
    ) -> Result<QueueItemRecord, StoreError> {
        let transaction = self.transaction()?;
        let current = load_item(&transaction, item)?;
        let mut domain = item_to_domain(&current);
        domain
            .ack(evidence.clone(), now)
            .map_err(transition_error)?;
        persist_item(&transaction, &domain)?;
        if let Some(turn) = turn_for_item(&transaction, item)? {
            if turn.state.is_open() {
                transaction.execute(
                    "UPDATE turns SET state = ?2, started_at_ms = COALESCE(started_at_ms, ?3),
                         ack_evidence_json = ?4
                     WHERE id = ?1 AND state IN ('pending', 'running', 'waiting_human')",
                    rusqlite::params![
                        turn.id.to_string(),
                        TurnState::Running.word(),
                        ms(now),
                        json_text(&evidence)?
                    ],
                )?;
            }
        }
        event(
            &transaction,
            current.session_id,
            "queue.acked",
            &serde_json::json!({
                "queue_item_id": item.to_string(),
                "seq": current.seq,
                "evidence": evidence.kind.word(),
            }),
            now,
        )?;
        append_audit(
            &transaction,
            format!("aud_{}", Ulid::new()),
            now,
            if evidence.kind == AckKind::Human {
                "human"
            } else {
                "adapter"
            },
            evidence.nonce.as_deref().or(Some(evidence.source.as_str())),
            "queue.acked",
            &serde_json::json!({
                "session_id": current.session_id.to_string(),
                "queue_item_id": item.to_string(),
                "evidence": evidence.kind.word(),
            }),
        )?;
        refresh_state(&transaction, current.session_id, now)?;
        validate_session_items(&transaction, current.session_id)?;
        transaction.commit()?;
        self.chat_queue_item(item)
    }

    /// Definitive failure before acceptance.
    pub fn fail_chat_item(
        &mut self,
        item: QueueItemId,
        class: &str,
        now: Timestamp,
    ) -> Result<QueueItemRecord, StoreError> {
        let transaction = self.transaction()?;
        let current = load_item(&transaction, item)?;
        let mut domain = item_to_domain(&current);
        domain.fail(now).map_err(transition_error)?;
        persist_item(&transaction, &domain)?;
        close_turn_for_item(&transaction, item, TurnState::Failed, Some(class), now)?;
        event(
            &transaction,
            current.session_id,
            "queue.failed",
            &serde_json::json!({
                "queue_item_id": item.to_string(),
                "seq": current.seq,
                "class": class,
            }),
            now,
        )?;
        append_audit(
            &transaction,
            format!("aud_{}", Ulid::new()),
            now,
            "adapter",
            None,
            "queue.failed",
            &serde_json::json!({
                "session_id": current.session_id.to_string(),
                "queue_item_id": item.to_string(),
                "class": class,
            }),
        )?;
        refresh_state(&transaction, current.session_id, now)?;
        transaction.commit()?;
        self.chat_queue_item(item)
    }

    /// Unknowable result. Never retried automatically.
    pub fn unknown_chat_item(
        &mut self,
        item: QueueItemId,
        class: &str,
        now: Timestamp,
    ) -> Result<QueueItemRecord, StoreError> {
        let transaction = self.transaction()?;
        let current = load_item(&transaction, item)?;
        let mut domain = item_to_domain(&current);
        domain.unknown(now).map_err(transition_error)?;
        persist_item(&transaction, &domain)?;
        close_turn_for_item(&transaction, item, TurnState::Unknown, Some(class), now)?;
        event(
            &transaction,
            current.session_id,
            "queue.unknown",
            &serde_json::json!({
                "queue_item_id": item.to_string(),
                "seq": current.seq,
                "class": class,
            }),
            now,
        )?;
        append_audit(
            &transaction,
            format!("aud_{}", Ulid::new()),
            now,
            "system",
            None,
            "queue.unknown",
            &serde_json::json!({
                "session_id": current.session_id.to_string(),
                "queue_item_id": item.to_string(),
                "class": class,
            }),
        )?;
        refresh_state(&transaction, current.session_id, now)?;
        transaction.commit()?;
        self.chat_queue_item(item)
    }

    /// Cancels before dispatch. After it, records only the request unless the
    /// adapter confirms (`confirmed = true`).
    pub fn cancel_chat_item(
        &mut self,
        item: QueueItemId,
        actor_id: &str,
        confirmed: bool,
        now: Timestamp,
    ) -> Result<QueueItemRecord, StoreError> {
        validate_text(actor_id, "actor_id", 200)?;
        let transaction = self.transaction()?;
        let current = load_item(&transaction, item)?;
        let mut domain = item_to_domain(&current);
        if confirmed {
            domain.cancel(now).map_err(transition_error)?;
        } else {
            match domain.state {
                QueueState::Queued => domain.cancel(now).map_err(transition_error)?,
                QueueState::Dispatching | QueueState::Dispatched => {
                    domain.request_cancel(now).map_err(transition_error)?;
                }
                _ => {
                    return Err(StoreError::Conflict(
                        "item cannot be cancelled in its current state".to_owned(),
                    ));
                }
            }
        }
        persist_item(&transaction, &domain)?;
        let cancelled = domain.state == QueueState::Cancelled;
        if cancelled {
            close_turn_for_item(&transaction, item, TurnState::Cancelled, None, now)?;
        }
        let kind = if cancelled {
            "queue.cancelled"
        } else {
            "queue.cancel_requested"
        };
        event(
            &transaction,
            current.session_id,
            kind,
            &serde_json::json!({
                "queue_item_id": item.to_string(),
                "seq": current.seq,
            }),
            now,
        )?;
        append_audit(
            &transaction,
            format!("aud_{}", Ulid::new()),
            now,
            "human",
            Some(actor_id),
            kind,
            &serde_json::json!({
                "session_id": current.session_id.to_string(),
                "queue_item_id": item.to_string(),
            }),
        )?;
        refresh_state(&transaction, current.session_id, now)?;
        transaction.commit()?;
        self.chat_queue_item(item)
    }

    /// Human resend: creates a system message and a new `queued` item.
    pub fn resend_chat_item(
        &mut self,
        resend: ResendChatItem,
        now: Timestamp,
    ) -> Result<QueueItemRecord, StoreError> {
        let transaction = self.transaction()?;
        let old = load_item(&transaction, resend.old_id)?;
        if !matches!(old.state, QueueState::Unknown | QueueState::Failed) {
            return Err(StoreError::Conflict(
                "only unknown or failed items can be resent".to_owned(),
            ));
        }
        let seq = next_seq(&transaction, old.session_id, now)?;
        let message = NewChatMessage {
            id: resend.message_id,
            turn_id: None,
            origin: sheeps_core::chat::Origin::System,
            author_id: Some(resend.actor_id.clone()),
            reply_to: None,
            parts: vec![NewChatPart {
                id: resend.part_id,
                ordinal: 0,
                part: Part::System {
                    text: format!("resend of #{}", old.seq),
                },
            }],
            created_at: now,
        };
        super::chat_timeline::insert_message(&transaction, old.session_id, seq, &message)?;
        transaction.execute(
            "INSERT INTO queue_items(id, session_id, seq, state, body, created_at_ms,
                 updated_at_ms, retry_of)
             VALUES (?1, ?2, ?3, 'queued', ?4, ?5, ?5, ?6)",
            rusqlite::params![
                resend.new_item.id.to_string(),
                old.session_id.to_string(),
                seq as i64,
                resend.new_item.body,
                ms(now),
                old.id.to_string()
            ],
        )?;
        event(
            &transaction,
            old.session_id,
            "queue.resend",
            &serde_json::json!({
                "queue_item_id": resend.new_item.id.to_string(),
                "retry_of": old.id.to_string(),
                "seq": seq,
            }),
            now,
        )?;
        append_audit(
            &transaction,
            format!("aud_{}", Ulid::new()),
            now,
            "human",
            Some(&resend.actor_id),
            "queue.resend",
            &serde_json::json!({
                "session_id": old.session_id.to_string(),
                "queue_item_id": resend.new_item.id.to_string(),
                "retry_of": old.id.to_string(),
            }),
        )?;
        refresh_state(&transaction, old.session_id, now)?;
        transaction.commit()?;
        self.chat_queue_item(resend.new_item.id)
    }

    /// Marks an `unknown` item as delivered with a human note.
    pub fn mark_chat_delivered(
        &mut self,
        item: QueueItemId,
        actor_id: &str,
        note: &str,
        now: Timestamp,
    ) -> Result<QueueItemRecord, StoreError> {
        validate_text(actor_id, "actor_id", 200)?;
        validate_text(note, "note", 2_048)?;
        let evidence = AckEvidence {
            kind: AckKind::Human,
            source: format!("human:{actor_id}"),
            observed: note.to_owned(),
            nonce: None,
            observed_at: now,
        };
        self.ack_chat_item(item, evidence, now)
    }

    /// Full queue of a session, in sequence order.
    pub fn chat_queue(&mut self, session: SessionId) -> Result<Vec<QueueItemRecord>, StoreError> {
        let sql =
            format!("SELECT {QUEUE_COLUMNS} FROM queue_items WHERE session_id = ?1 ORDER BY seq");
        let mut statement = self
            .connection()
            .prepare(&sql)
            .map_err(StoreError::from_sqlite)?;
        let rows = statement
            .query_map([session.to_string()], map_queue_item)
            .map_err(StoreError::from_sqlite)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(StoreError::from_sqlite)
    }

    /// Items that are not terminal yet, for the queue view.
    pub fn chat_open_queue(
        &mut self,
        session: SessionId,
    ) -> Result<Vec<QueueItemRecord>, StoreError> {
        self.chat_queue(session).map(|items| {
            items
                .into_iter()
                .filter(|item| !matches!(item.state, QueueState::Acked | QueueState::Cancelled))
                .collect()
        })
    }
}
