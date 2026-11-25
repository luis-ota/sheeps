//! Fila de entrega durável: claim, dispatch, ack, unknown, cancel e resend.
//!
//! Cada mutação confirma estado + evento + auditoria na mesma transação. O
//! único caminho para `acked` é uma evidência gravada; silêncio produz
//! `unknown` no prazo, nunca sucesso.

use sheeps_core::chat::{
    AckEvidence, AckKind, ChatEventId, MessageId, Part, QueueItem, QueueItemId, QueueState,
    SessionId, TurnId, dispatch_guard, validate_items,
};
use sheeps_core::time::Timestamp;
use ulid::Ulid;

use super::chat_sessions::get_session;
use super::chat_support::{
    QUEUE_COLUMNS, TURN_COLUMNS, append_audit, insert_event, map_queue_item, map_turn, ms,
    next_seq, parse_queue_item, parse_session, refresh_session_state,
};
use super::chat_timeline::parts_for;
use crate::StoreError;
use crate::chat_model::{
    ChatReconcileReport, ChatTurnRecord, NewChatMessage, NewChatPart, NewChatTurn, QueueItemRecord,
    ResendChatItem, TurnOutcome,
};
use crate::validation::{json_text, validate_text};
use crate::writer::Store;

fn item_to_domain(item: &QueueItemRecord) -> QueueItem {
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
        ack_deadline_at: item.ack_deadline_at,
        cancel_requested_at: item.cancel_requested_at,
        retry_of: item.retry_of,
        ack_evidence: item.ack_evidence.clone(),
    }
}

pub(crate) fn load_item(
    connection: &rusqlite::Connection,
    item: QueueItemId,
) -> Result<QueueItemRecord, StoreError> {
    let sql = format!("SELECT {QUEUE_COLUMNS} FROM queue_items WHERE id = ?1");
    let record = super::find_optional(connection, &sql, &[&item.to_string()], map_queue_item)?;
    record.ok_or(StoreError::NotFound("queue item"))
}

fn load_turn(
    connection: &rusqlite::Connection,
    turn: TurnId,
) -> Result<ChatTurnRecord, StoreError> {
    let sql = format!("SELECT {TURN_COLUMNS} FROM turns WHERE id = ?1");
    let record = super::find_optional(connection, &sql, &[&turn.to_string()], map_turn)?;
    record.ok_or(StoreError::NotFound("turn"))
}

fn turn_for_item(
    connection: &rusqlite::Connection,
    item: QueueItemId,
) -> Result<Option<ChatTurnRecord>, StoreError> {
    let sql = format!("SELECT {TURN_COLUMNS} FROM turns WHERE queue_item_id = ?1");
    super::find_optional(connection, &sql, &[&item.to_string()], map_turn)
}

fn validate_session_items(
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

fn event(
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
    /// Reivindica o primeiro item enfileirado. Retorna `None` quando a sessão
    /// não pode despachar agora (pausa, gate, item em voo ou fila vazia).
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
        let Some(item) =
            super::find_optional(&transaction, &sql, &[&session.to_string()], map_queue_item)?
        else {
            return Ok(None);
        };
        transaction.execute(
            "UPDATE queue_items SET state = 'dispatching', dispatch_attempts = dispatch_attempts + 1,
                 updated_at_ms = ?2 WHERE id = ?1 AND state = 'queued'",
            rusqlite::params![item.id.to_string(), ms(now)],
        )?;
        event(
            &transaction,
            session,
            "queue.dispatching",
            &serde_json::json!({
                "queue_item_id": item.id.to_string(),
                "seq": item.seq,
                "attempt": item.dispatch_attempts + 1,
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
        refresh_session_state(&transaction, session, now)?;
        validate_session_items(&transaction, session)?;
        transaction.commit()?;
        self.chat_queue_item(item.id).map(Some)
    }

    /// Lê um item pelo id.
    pub fn chat_queue_item(&mut self, item: QueueItemId) -> Result<QueueItemRecord, StoreError> {
        load_item(self.connection(), item)
    }

    /// Confirma o envio com o turno aberto e o prazo de ack.
    pub fn record_chat_dispatch(
        &mut self,
        item: QueueItemId,
        turn: NewChatTurn,
        ack_deadline: Timestamp,
        now: Timestamp,
    ) -> Result<(QueueItemRecord, ChatTurnRecord), StoreError> {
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
        validate_text(&turn.nonce, "nonce", 128)?;
        transaction.execute(
            "INSERT INTO turns(id, session_id, request_message_id, queue_item_id, attempt,
                 state, outcome, nonce, started_at_ms, ended_at_ms, exit_code, error_class,
                 ack_evidence_json, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, 'pending', NULL, ?6, NULL, NULL, NULL, NULL, NULL, ?7)",
            rusqlite::params![
                turn.id.to_string(),
                turn.session_id.to_string(),
                turn.request_message_id.to_string(),
                turn.queue_item_id.to_string(),
                i64::from(turn.attempt),
                turn.nonce,
                ms(turn.created_at)
            ],
        )?;
        transaction.execute(
            "UPDATE queue_items SET state = 'dispatched', dispatched_at_ms = ?2,
                 ack_deadline_at_ms = ?3, nonce = ?4, updated_at_ms = ?2
             WHERE id = ?1 AND state = 'dispatching'",
            rusqlite::params![item.to_string(), ms(now), ms(ack_deadline), turn.nonce],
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
        refresh_session_state(&transaction, turn.session_id, now)?;
        validate_session_items(&transaction, turn.session_id)?;
        transaction.commit()?;
        Ok((
            load_item(self.connection(), item)?,
            load_turn(self.connection(), turn.id)?,
        ))
    }

    /// Confirma a entrega com evidência. Este é o único caminho para `acked`.
    pub fn ack_chat_item(
        &mut self,
        item: QueueItemId,
        evidence: AckEvidence,
        now: Timestamp,
    ) -> Result<QueueItemRecord, StoreError> {
        evidence
            .validate()
            .map_err(|_| StoreError::InvalidValue("ack evidence is incomplete".to_owned()))?;
        let transaction = self.transaction()?;
        let current = load_item(&transaction, item)?;
        if !matches!(current.state, QueueState::Dispatched | QueueState::Unknown) {
            return Err(StoreError::Conflict(
                "only dispatched or unknown items can be acked".to_owned(),
            ));
        }
        let nonce_mismatch = current
            .nonce
            .as_deref()
            .is_some_and(|nonce| evidence.kind != AckKind::Human && !evidence.matches_nonce(nonce));
        if nonce_mismatch {
            return Err(StoreError::Conflict(
                "ack evidence does not match the delivery nonce".to_owned(),
            ));
        }
        let evidence_json = json_text(&evidence)?;
        transaction.execute(
            "UPDATE queue_items SET state = 'acked', acked_at_ms = ?2, ack_evidence_json = ?3,
                 updated_at_ms = ?2 WHERE id = ?1",
            rusqlite::params![item.to_string(), ms(now), evidence_json],
        )?;
        if let Some(turn) = turn_for_item(&transaction, item)? {
            transaction.execute(
                "UPDATE turns SET state = 'running',
                     started_at_ms = COALESCE(started_at_ms, ?2), ack_evidence_json = ?3
                 WHERE id = ?1 AND state IN ('pending', 'running')",
                rusqlite::params![turn.id.to_string(), ms(now), json_text(&evidence)?],
            )?;
        }
        event(
            &transaction,
            current.session_id,
            "queue.acked",
            &serde_json::json!({
                "queue_item_id": item.to_string(),
                "seq": current.seq,
                "evidence": evidence.kind,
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
                "evidence": evidence.kind,
            }),
        )?;
        refresh_session_state(&transaction, current.session_id, now)?;
        validate_session_items(&transaction, current.session_id)?;
        transaction.commit()?;
        self.chat_queue_item(item)
    }

    /// Falha definitiva antes de qualquer aceitação.
    pub fn fail_chat_item(
        &mut self,
        item: QueueItemId,
        class: &str,
        now: Timestamp,
    ) -> Result<QueueItemRecord, StoreError> {
        let transaction = self.transaction()?;
        let current = load_item(&transaction, item)?;
        if !matches!(
            current.state,
            QueueState::Dispatching | QueueState::Dispatched
        ) {
            return Err(StoreError::Conflict("item is not in flight".to_owned()));
        }
        transaction.execute(
            "UPDATE queue_items SET state = 'failed', updated_at_ms = ?2 WHERE id = ?1",
            rusqlite::params![item.to_string(), ms(now)],
        )?;
        if let Some(turn) = turn_for_item(&transaction, item)? {
            transaction.execute(
                "UPDATE turns SET state = 'failed', outcome = 'failed', ended_at_ms = ?2,
                     error_class = ?3 WHERE id = ?1 AND state IN ('pending', 'running')",
                rusqlite::params![turn.id.to_string(), ms(now), class],
            )?;
        }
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
        refresh_session_state(&transaction, current.session_id, now)?;
        transaction.commit()?;
        self.chat_queue_item(item)
    }

    /// Resultado não conhecível. Nunca reenvia automaticamente.
    pub fn unknown_chat_item(
        &mut self,
        item: QueueItemId,
        class: &str,
        now: Timestamp,
    ) -> Result<QueueItemRecord, StoreError> {
        let transaction = self.transaction()?;
        let current = load_item(&transaction, item)?;
        if !current.state.in_flight() {
            return Err(StoreError::Conflict("item is not in flight".to_owned()));
        }
        transaction.execute(
            "UPDATE queue_items SET state = 'unknown', updated_at_ms = ?2 WHERE id = ?1",
            rusqlite::params![item.to_string(), ms(now)],
        )?;
        if let Some(turn) = turn_for_item(&transaction, item)? {
            transaction.execute(
                "UPDATE turns SET state = 'unknown', outcome = 'unknown', ended_at_ms = ?2,
                     error_class = ?3 WHERE id = ?1 AND state IN ('pending', 'running')",
                rusqlite::params![turn.id.to_string(), ms(now), class],
            )?;
        }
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
        refresh_session_state(&transaction, current.session_id, now)?;
        transaction.commit()?;
        self.chat_queue_item(item)
    }

    /// Cancela antes do dispatch. Depois dele, registra apenas o pedido, a
    /// menos que o adaptador confirme (`confirmed = true`).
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
        let new_state = match current.state {
            QueueState::Queued => Some(QueueState::Cancelled),
            QueueState::Dispatching | QueueState::Dispatched if confirmed => {
                Some(QueueState::Cancelled)
            }
            QueueState::Dispatching | QueueState::Dispatched => {
                transaction.execute(
                    "UPDATE queue_items SET cancel_requested_at_ms = ?2, updated_at_ms = ?2
                     WHERE id = ?1",
                    rusqlite::params![item.to_string(), ms(now)],
                )?;
                None
            }
            _ => {
                return Err(StoreError::Conflict(
                    "item cannot be cancelled in its current state".to_owned(),
                ));
            }
        };
        if let Some(new_state) = new_state {
            transaction.execute(
                "UPDATE queue_items SET state = ?2, updated_at_ms = ?3 WHERE id = ?1",
                rusqlite::params![item.to_string(), new_state.word(), ms(now)],
            )?;
            if let Some(turn) = turn_for_item(&transaction, item)? {
                transaction.execute(
                    "UPDATE turns SET state = 'cancelled', outcome = 'cancelled',
                         ended_at_ms = ?2 WHERE id = ?1 AND state IN ('pending', 'running')",
                    rusqlite::params![turn.id.to_string(), ms(now)],
                )?;
            }
        }
        event(
            &transaction,
            current.session_id,
            if new_state.is_some() {
                "queue.cancelled"
            } else {
                "queue.cancel_requested"
            },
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
            if new_state.is_some() {
                "queue.cancelled"
            } else {
                "queue.cancel_requested"
            },
            &serde_json::json!({
                "session_id": current.session_id.to_string(),
                "queue_item_id": item.to_string(),
            }),
        )?;
        refresh_session_state(&transaction, current.session_id, now)?;
        transaction.commit()?;
        self.chat_queue_item(item)
    }

    /// Reenvio humano: cria uma mensagem de sistema e um novo item `queued`.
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
        refresh_session_state(&transaction, old.session_id, now)?;
        transaction.commit()?;
        self.chat_queue_item(resend.new_item.id)
    }

    /// Marca um item `unknown` como entregue, com nota humana.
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

    /// Turno aberto da sessão, se houver.
    pub fn running_chat_turn(
        &mut self,
        session: SessionId,
    ) -> Result<Option<ChatTurnRecord>, StoreError> {
        let sql = format!(
            "SELECT {TURN_COLUMNS} FROM turns WHERE session_id = ?1
             AND state IN ('pending', 'running') ORDER BY created_at_ms DESC LIMIT 1"
        );
        super::find_optional(self.connection(), &sql, &[&session.to_string()], map_turn)
    }

    /// Turno por id.
    pub fn chat_turn(&mut self, turn: TurnId) -> Result<ChatTurnRecord, StoreError> {
        load_turn(self.connection(), turn)
    }

    /// Fecha um turno com desfecho declarado.
    pub fn finish_chat_turn(
        &mut self,
        turn: TurnId,
        outcome: TurnOutcome,
        exit_code: Option<i32>,
        error_class: Option<&str>,
        now: Timestamp,
    ) -> Result<ChatTurnRecord, StoreError> {
        let (state, outcome_word) = match outcome {
            TurnOutcome::Succeeded => ("completed", "succeeded"),
            TurnOutcome::Failed => ("failed", "failed"),
            TurnOutcome::Cancelled => ("cancelled", "cancelled"),
            TurnOutcome::Unknown => ("unknown", "unknown"),
        };
        let transaction = self.transaction()?;
        let current = load_turn(&transaction, turn)?;
        if !current.state.is_open() {
            return Err(StoreError::Conflict("turn is already closed".to_owned()));
        }
        transaction.execute(
            "UPDATE turns SET state = ?2, outcome = ?3, ended_at_ms = ?4, exit_code = ?5,
                 error_class = COALESCE(?6, error_class) WHERE id = ?1",
            rusqlite::params![
                turn.to_string(),
                state,
                outcome_word,
                ms(now),
                exit_code,
                error_class
            ],
        )?;
        event(
            &transaction,
            current.session_id,
            "turn.finished",
            &serde_json::json!({
                "turn_id": turn.to_string(),
                "outcome": outcome_word,
                "exit_code": exit_code,
            }),
            now,
        )?;
        append_audit(
            &transaction,
            format!("aud_{}", Ulid::new()),
            now,
            "system",
            None,
            "turn.finished",
            &serde_json::json!({
                "session_id": current.session_id.to_string(),
                "turn_id": turn.to_string(),
                "outcome": outcome_word,
            }),
        )?;
        refresh_session_state(&transaction, current.session_id, now)?;
        transaction.commit()?;
        load_turn(self.connection(), turn)
    }

    /// Marca `unknown` os itens cujo prazo de ack venceu.
    pub fn expire_chat_deadlines(
        &mut self,
        now: Timestamp,
    ) -> Result<ChatReconcileReport, StoreError> {
        let transaction = self.transaction()?;
        let mut expired: Vec<(String, String)> = Vec::new();
        {
            let mut statement = transaction
                .prepare(
                    "SELECT id, session_id FROM queue_items WHERE state = 'dispatched'
                 AND ack_deadline_at_ms IS NOT NULL AND ack_deadline_at_ms <= ?1",
                )
                .map_err(StoreError::from_sqlite)?;
            let mut rows = statement
                .query([ms(now)])
                .map_err(StoreError::from_sqlite)?;
            while let Some(row) = rows.next().map_err(StoreError::from_sqlite)? {
                expired.push((row.get(0)?, row.get(1)?));
            }
        }
        let mut report = ChatReconcileReport::default();
        for (raw_item, raw_session) in expired {
            let item = parse_queue_item(&raw_item)?;
            let session = parse_session(&raw_session)?;
            transaction.execute(
                "UPDATE queue_items SET state = 'unknown', updated_at_ms = ?2 WHERE id = ?1",
                rusqlite::params![item.to_string(), ms(now)],
            )?;
            transaction.execute(
                "UPDATE turns SET state = 'unknown', outcome = 'unknown', ended_at_ms = ?2,
                     error_class = 'ack_timeout'
                 WHERE queue_item_id = ?1 AND state IN ('pending', 'running')",
                rusqlite::params![item.to_string(), ms(now)],
            )?;
            event(
                &transaction,
                session,
                "queue.timeout",
                &serde_json::json!({ "queue_item_id": item.to_string() }),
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
                    "session_id": session.to_string(),
                    "queue_item_id": item.to_string(),
                    "class": "ack_timeout",
                }),
            )?;
            refresh_session_state(&transaction, session, now)?;
            report.items_unknown += 1;
            report.turns_unknown += 1;
            report.sessions_touched += 1;
        }
        transaction.commit()?;
        Ok(report)
    }

    /// Varredura de boot: nada em voo pode ser provado sem evidência.
    pub fn reconcile_chat(&mut self, now: Timestamp) -> Result<ChatReconcileReport, StoreError> {
        let transaction = self.transaction()?;
        let mut in_flight: Vec<(String, String)> = Vec::new();
        {
            let mut statement = transaction
                .prepare(
                    "SELECT id, session_id FROM queue_items
                 WHERE state IN ('dispatching', 'dispatched')",
                )
                .map_err(StoreError::from_sqlite)?;
            let mut rows = statement.query([]).map_err(StoreError::from_sqlite)?;
            while let Some(row) = rows.next().map_err(StoreError::from_sqlite)? {
                in_flight.push((row.get(0)?, row.get(1)?));
            }
        }
        let mut report = ChatReconcileReport::default();
        for (raw_item, raw_session) in in_flight {
            let item = parse_queue_item(&raw_item)?;
            let session = parse_session(&raw_session)?;
            transaction.execute(
                "UPDATE queue_items SET state = 'unknown', updated_at_ms = ?2 WHERE id = ?1",
                rusqlite::params![item.to_string(), ms(now)],
            )?;
            transaction.execute(
                "UPDATE turns SET state = 'unknown', outcome = 'unknown', ended_at_ms = ?2,
                     error_class = 'unproven'
                 WHERE queue_item_id = ?1 AND state IN ('pending', 'running')",
                rusqlite::params![item.to_string(), ms(now)],
            )?;
            event(
                &transaction,
                session,
                "reconcile.unknown",
                &serde_json::json!({ "queue_item_id": item.to_string() }),
                now,
            )?;
            append_audit(
                &transaction,
                format!("aud_{}", Ulid::new()),
                now,
                "system",
                None,
                "reconcile.unknown",
                &serde_json::json!({
                    "session_id": session.to_string(),
                    "queue_item_id": item.to_string(),
                }),
            )?;
            refresh_session_state(&transaction, session, now)?;
            report.items_unknown += 1;
            report.turns_unknown += 1;
            report.sessions_touched += 1;
        }
        // A turn can stay open after its item was already acked. At boot nothing
        // about it is provable either, so it becomes `unknown` instead of
        // blocking the session as `working` forever.
        let mut open_turns: Vec<(String, String)> = Vec::new();
        {
            let mut statement = transaction
                .prepare("SELECT id, session_id FROM turns WHERE state IN ('pending', 'running')")
                .map_err(StoreError::from_sqlite)?;
            let mut rows = statement.query([]).map_err(StoreError::from_sqlite)?;
            while let Some(row) = rows.next().map_err(StoreError::from_sqlite)? {
                open_turns.push((row.get(0)?, row.get(1)?));
            }
        }
        for (raw_turn, raw_session) in open_turns {
            let turn = TurnId::parse(&raw_turn).map_err(|_| StoreError::Corrupt)?;
            let session = parse_session(&raw_session)?;
            transaction.execute(
                "UPDATE turns SET state = 'unknown', outcome = 'unknown', ended_at_ms = ?2,
                     error_class = 'unproven'
                 WHERE id = ?1 AND state IN ('pending', 'running')",
                rusqlite::params![turn.to_string(), ms(now)],
            )?;
            event(
                &transaction,
                session,
                "turn.unknown",
                &serde_json::json!({ "turn_id": turn.to_string() }),
                now,
            )?;
            append_audit(
                &transaction,
                format!("aud_{}", Ulid::new()),
                now,
                "system",
                None,
                "turn.unknown",
                &serde_json::json!({
                    "session_id": session.to_string(),
                    "turn_id": turn.to_string(),
                }),
            )?;
            refresh_session_state(&transaction, session, now)?;
            report.turns_unknown += 1;
        }
        transaction.commit()?;
        Ok(report)
    }

    /// Mensagem que originou um item, encontrada pela sequência.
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

    /// Consistência de I3/I4/I6 para uma sessão (usada no boot e em testes).
    pub fn check_chat_consistency(&mut self, session: SessionId) -> Result<(), StoreError> {
        validate_session_items(self.connection(), session)
    }

    /// Partes de uma mensagem (diagnóstico e testes).
    pub fn chat_message_parts(
        &mut self,
        message: MessageId,
    ) -> Result<Vec<crate::chat_model::ChatPartRecord>, StoreError> {
        parts_for(self.connection(), message)
    }

    /// Sequência visível de um item; útil para exibir `resend of #n`.
    pub fn chat_item_seq(&mut self, item: QueueItemId) -> Result<u64, StoreError> {
        Ok(load_item(self.connection(), item)?.seq)
    }
}
