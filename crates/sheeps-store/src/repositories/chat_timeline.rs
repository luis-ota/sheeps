//! Timeline: mensagens tipadas, partes e eventos de replay.

use sheeps_core::chat::{ChatEventId, MessageId, Origin, SessionId, TurnId};
use sheeps_core::time::Timestamp;
use ulid::Ulid;

use super::chat_support::{
    QUEUE_COLUMNS, append_audit, insert_event, map_queue_item, ms, next_seq, parse_message,
    parse_session, part_from_row, refresh_session_state, ts,
};
use crate::StoreError;
use crate::chat_model::{
    ChatEventRecord, ChatMessageRecord, ChatPartRecord, ChatTimelinePage, NewChatMessage,
    NewChatPart, QueueItemRecord, SubmitChatMessage, SubmitChatOutcome,
};
use crate::validation::{json_text, parse_json, validate_text};
use crate::writer::Store;

fn validate_part(part: &NewChatPart) -> Result<(), StoreError> {
    match &part.part {
        sheeps_core::chat::Part::Text { text, .. } => validate_text(text, "text", 65_536),
        sheeps_core::chat::Part::System { text } => validate_text(text, "system", 8_192),
        sheeps_core::chat::Part::Reasoning { text, .. } => validate_text(text, "reasoning", 65_536),
        sheeps_core::chat::Part::Action(card) => {
            validate_text(&card.command, "action command", 16_384)?;
            let output_too_long = card
                .output
                .as_deref()
                .is_some_and(|output| output.len() > 65_536);
            if output_too_long {
                return Err(StoreError::InvalidValue(
                    "action output exceeds 65536 bytes".to_owned(),
                ));
            }
            Ok(())
        }
        sheeps_core::chat::Part::Artifact(reference) => {
            validate_text(&reference.kind, "artifact kind", 64)?;
            validate_text(&reference.label, "artifact label", 200)
        }
    }
}

pub(crate) fn insert_message(
    transaction: &rusqlite::Transaction<'_>,
    session: SessionId,
    seq: u64,
    message: &NewChatMessage,
) -> Result<(), StoreError> {
    let origin_json = serde_json::to_value(&message.origin)
        .map_err(|_| StoreError::InvalidValue("origin".to_owned()))?;
    transaction.execute(
        "INSERT INTO messages(id, session_id, seq, turn_id, origin, author_id, reply_to,
             origin_json, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        rusqlite::params![
            message.id.to_string(),
            session.to_string(),
            seq as i64,
            message.turn_id.map(|turn| turn.to_string()),
            message.origin.word(),
            message.author_id,
            message.reply_to.map(|reply| reply.to_string()),
            json_text(&origin_json)?,
            ms(message.created_at)
        ],
    )?;
    for part in &message.parts {
        validate_part(part)?;
        transaction.execute(
            "INSERT INTO message_parts(id, message_id, ordinal, kind, payload_json)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![
                part.id.to_string(),
                message.id.to_string(),
                i64::from(part.ordinal),
                part.part.kind_word(),
                json_text(&part.part)?
            ],
        )?;
    }
    Ok(())
}

pub(crate) fn parts_for(
    connection: &rusqlite::Connection,
    message: MessageId,
) -> Result<Vec<ChatPartRecord>, StoreError> {
    let mut statement = connection
        .prepare(
            "SELECT id, ordinal, payload_json FROM message_parts
             WHERE message_id = ?1 ORDER BY ordinal",
        )
        .map_err(StoreError::from_sqlite)?;
    let rows = statement
        .query_map([message.to_string()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .map_err(StoreError::from_sqlite)?;
    let mut parts = Vec::new();
    for row in rows {
        let (id, ordinal, payload) = row.map_err(StoreError::from_sqlite)?;
        parts.push(part_from_row(&id, ordinal, payload)?);
    }
    Ok(parts)
}

pub(crate) fn get_message(
    connection: &rusqlite::Connection,
    message: MessageId,
) -> Result<ChatMessageRecord, StoreError> {
    let raw = connection
        .query_row(
            "SELECT id, session_id, seq, turn_id, origin_json, author_id, reply_to, created_at_ms
             FROM messages WHERE id = ?1",
            [message.to_string()],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, i64>(7)?,
                ))
            },
        )
        .map_err(|error| match error {
            rusqlite::Error::QueryReturnedNoRows => StoreError::NotFound("message"),
            other => StoreError::from_sqlite(other),
        })?;
    let (id, session, seq, turn, origin, author, reply, created) = raw;
    Ok(ChatMessageRecord {
        id: parse_message(&id)?,
        session_id: parse_session(&session)?,
        seq: seq as u64,
        turn_id: turn
            .map(|raw| TurnId::parse(&raw).map_err(|_| StoreError::Corrupt))
            .transpose()?,
        origin: parse_json::<Origin>(&origin, "origin")?,
        author_id: author,
        reply_to: reply
            .map(|raw| MessageId::parse(&raw).map_err(|_| StoreError::Corrupt))
            .transpose()?,
        created_at: ts(created),
        parts: parts_for(connection, message)?,
    })
}

impl Store {
    /// Submete uma mensagem e, atomicamente, seu item de fila durável.
    pub fn submit_chat_message(
        &mut self,
        submission: SubmitChatMessage,
        now: Timestamp,
    ) -> Result<SubmitChatOutcome, StoreError> {
        if submission.message.parts.is_empty() {
            return Err(StoreError::InvalidValue(
                "message needs at least one part".to_owned(),
            ));
        }
        if let Some(queue) = &submission.queue {
            validate_text(&queue.body, "queue body", 65_536)?;
        }
        let transaction = self.transaction()?;
        let seq = next_seq(&transaction, submission.session_id, now)?;
        insert_message(
            &transaction,
            submission.session_id,
            seq,
            &submission.message,
        )?;
        let mut queue_item = None;
        if let Some(queue) = &submission.queue {
            transaction.execute(
                "INSERT INTO queue_items(id, session_id, seq, state, body, created_at_ms,
                     updated_at_ms, retry_of)
                 VALUES (?1, ?2, ?3, 'queued', ?4, ?5, ?5, ?6)",
                rusqlite::params![
                    queue.id.to_string(),
                    submission.session_id.to_string(),
                    seq as i64,
                    queue.body,
                    ms(queue.created_at),
                    queue.retry_of.map(|id| id.to_string())
                ],
            )?;
            queue_item = Some(
                transaction
                    .query_row(
                        &format!("SELECT {QUEUE_COLUMNS} FROM queue_items WHERE id = ?1"),
                        [queue.id.to_string()],
                        map_queue_item,
                    )
                    .map_err(StoreError::from_sqlite)?,
            );
            append_audit(
                &transaction,
                format!("aud_{}", Ulid::new()),
                now,
                "human",
                submission.message.author_id.as_deref(),
                "queue.accepted",
                &serde_json::json!({
                    "session_id": submission.session_id.to_string(),
                    "seq": seq,
                    "queue_item_id": queue.id.to_string(),
                }),
            )?;
        }
        insert_event(
            &transaction,
            ChatEventId::from_ulid(Ulid::new()),
            submission.session_id,
            seq,
            if queue_item.is_some() {
                "message.accepted"
            } else {
                "message.appended"
            },
            &serde_json::json!({
                "message_id": submission.message.id.to_string(),
                "seq": seq,
                "queue_item_id": queue_item.as_ref().map(|item| item.id.to_string()),
            }),
            now,
        )?;
        refresh_session_state(&transaction, submission.session_id, now)?;
        transaction.commit()?;
        Ok(SubmitChatOutcome {
            message: get_message(self.connection(), submission.message.id)?,
            queue_item,
        })
    }

    /// Acrescenta uma mensagem do sheep ou do sistema, sem fila.
    pub fn append_chat_message(
        &mut self,
        session: SessionId,
        message: NewChatMessage,
        now: Timestamp,
    ) -> Result<ChatMessageRecord, StoreError> {
        if message.parts.is_empty() {
            return Err(StoreError::InvalidValue(
                "message needs at least one part".to_owned(),
            ));
        }
        if message.origin == Origin::Human {
            return Err(StoreError::InvalidValue(
                "human messages go through submit_chat_message".to_owned(),
            ));
        }
        let transaction = self.transaction()?;
        let seq = next_seq(&transaction, session, now)?;
        insert_message(&transaction, session, seq, &message)?;
        insert_event(
            &transaction,
            ChatEventId::from_ulid(Ulid::new()),
            session,
            seq,
            "message.appended",
            &serde_json::json!({
                "message_id": message.id.to_string(),
                "seq": seq,
            }),
            now,
        )?;
        refresh_session_state(&transaction, session, now)?;
        transaction.commit()?;
        get_message(self.connection(), message.id)
    }

    /// Timeline page by `seq`, without loading the whole session.
    pub fn chat_timeline(
        &mut self,
        session: SessionId,
        after_seq: u64,
        limit: u32,
    ) -> Result<ChatTimelinePage, StoreError> {
        let limit = super::page_limit(limit)?;
        let mut statement = self
            .connection()
            .prepare(
                "SELECT id, seq FROM messages WHERE session_id = ?1 AND seq > ?2
                 ORDER BY seq LIMIT ?3",
            )
            .map_err(StoreError::from_sqlite)?;
        let rows = statement
            .query_map(
                rusqlite::params![session.to_string(), after_seq as i64, limit + 1],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
            )
            .map_err(StoreError::from_sqlite)?;
        let mut ids = Vec::new();
        for row in rows {
            ids.push(row.map_err(StoreError::from_sqlite)?);
        }
        let has_more = ids.len() as i64 > limit;
        ids.truncate(limit as usize);
        let mut messages = Vec::with_capacity(ids.len());
        for (raw, _seq) in ids {
            messages.push(get_message(self.connection(), parse_message(&raw)?)?);
        }
        let last_seq = messages
            .last()
            .map(|message| message.seq)
            .unwrap_or(after_seq);
        Ok(ChatTimelinePage {
            messages,
            has_more,
            last_seq,
        })
    }

    /// Última página da timeline. A UI não carrega a sessão inteira.
    pub fn chat_timeline_latest(
        &mut self,
        session: SessionId,
        limit: u32,
    ) -> Result<ChatTimelinePage, StoreError> {
        let limit = super::page_limit(limit)?;
        let mut statement = self
            .connection()
            .prepare(
                "SELECT id, seq FROM messages WHERE session_id = ?1
                 ORDER BY seq DESC LIMIT ?2",
            )
            .map_err(StoreError::from_sqlite)?;
        let rows = statement
            .query_map(rusqlite::params![session.to_string(), limit + 1], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })
            .map_err(StoreError::from_sqlite)?;
        let mut ids = Vec::new();
        for row in rows {
            ids.push(row.map_err(StoreError::from_sqlite)?);
        }
        let has_more = ids.len() as i64 > limit;
        ids.truncate(limit as usize);
        ids.reverse();
        let mut messages = Vec::with_capacity(ids.len());
        for (raw, _seq) in ids {
            messages.push(get_message(self.connection(), parse_message(&raw)?)?);
        }
        let last_seq = messages.last().map(|message| message.seq).unwrap_or(0);
        Ok(ChatTimelinePage {
            messages,
            has_more,
            last_seq,
        })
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

    /// Itens ainda não terminais, para a visão da fila.
    pub fn chat_open_queue(
        &mut self,
        session: SessionId,
    ) -> Result<Vec<QueueItemRecord>, StoreError> {
        self.chat_queue(session).map(|items| {
            items
                .into_iter()
                .filter(|item| {
                    !matches!(
                        item.state,
                        sheeps_core::chat::QueueState::Acked
                            | sheeps_core::chat::QueueState::Cancelled
                    )
                })
                .collect()
        })
    }

    /// Eventos de replay depois de uma sequência.
    pub fn chat_events(
        &mut self,
        session: SessionId,
        after_seq: u64,
        limit: u32,
    ) -> Result<Vec<ChatEventRecord>, StoreError> {
        let limit = super::page_limit(limit)?;
        let mut statement = self
            .connection()
            .prepare(
                "SELECT id, session_id, seq, kind, payload_json, created_at_ms
                 FROM session_events WHERE session_id = ?1 AND seq > ?2
                 ORDER BY seq LIMIT ?3",
            )
            .map_err(StoreError::from_sqlite)?;
        let rows = statement
            .query_map(
                rusqlite::params![session.to_string(), after_seq as i64, limit],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, i64>(5)?,
                    ))
                },
            )
            .map_err(StoreError::from_sqlite)?;
        let mut events = Vec::new();
        for row in rows {
            let (id, session_raw, seq, kind, payload, created) =
                row.map_err(StoreError::from_sqlite)?;
            events.push(ChatEventRecord {
                id: ChatEventId::parse(&id).map_err(|_| StoreError::Corrupt)?,
                session_id: parse_session(&session_raw)?,
                seq: seq as u64,
                kind,
                payload: parse_json(&payload, "event payload")?,
                created_at: ts(created),
            });
        }
        Ok(events)
    }

    /// Trilha de auditoria em ordem cronológica.
    pub fn chat_audit(
        &mut self,
        limit: u32,
    ) -> Result<Vec<crate::chat_model::ChatAuditRecord>, StoreError> {
        let limit = super::page_limit(limit)?;
        let mut statement = self
            .connection()
            .prepare(
                "SELECT id, at_ms, actor_kind, actor_id, kind, subject_json, prev_hash, hash
                 FROM chat_audit ORDER BY rowid LIMIT ?1",
            )
            .map_err(StoreError::from_sqlite)?;
        let rows = statement
            .query_map([limit], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, String>(7)?,
                ))
            })
            .map_err(StoreError::from_sqlite)?;
        let mut records = Vec::new();
        for row in rows {
            let (id, at, actor_kind, actor_id, kind, subject, prev_hash, hash) =
                row.map_err(StoreError::from_sqlite)?;
            records.push(crate::chat_model::ChatAuditRecord {
                id,
                at: ts(at),
                actor_kind,
                actor_id,
                kind,
                subject: parse_json(&subject, "audit subject")?,
                prev_hash,
                hash,
            });
        }
        Ok(records)
    }
}
