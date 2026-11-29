//! Chat sessions, terminal binding, pause and mirrored draft.

use sheeps_core::chat::{SessionId, TerminalBinding};
use sheeps_core::ids::BotId;
use sheeps_core::time::Timestamp;

use super::chat_support::{SESSION_COLUMNS, map_session, ms, parse_session, refresh_session_state};
use super::find_optional;
use crate::StoreError;
use crate::chat_model::{ChatConnection, ChatDraftRecord, ChatSessionRecord, NewChatSession};
use crate::validation::{json_text, validate_text};
use crate::writer::Store;

fn validate_session_fields(new: &NewChatSession) -> Result<(), StoreError> {
    validate_text(&new.flock_id, "flock_id", 128)?;
    validate_text(&new.bot_id, "bot_id", 200)?;
    validate_text(&new.title, "title", 200)?;
    validate_text(&new.adapter_id, "adapter_id", 200)?;
    Ok(())
}

pub(crate) fn get_session(
    connection: &rusqlite::Connection,
    session: SessionId,
) -> Result<ChatSessionRecord, StoreError> {
    let sql = format!("SELECT {SESSION_COLUMNS} FROM chat_sessions WHERE id = ?1");
    let record = find_optional(connection, &sql, &[&session.to_string()], map_session)?;
    record.ok_or(StoreError::NotFound("chat session"))
}

impl Store {
    /// Creates an idle session. The terminal is only created on first dispatch.
    pub fn create_chat_session(
        &mut self,
        new: NewChatSession,
    ) -> Result<ChatSessionRecord, StoreError> {
        validate_session_fields(&new)?;
        let transaction = self.transaction()?;
        transaction.execute(
            "INSERT INTO chat_sessions(id, flock_id, bot_id, title, state, paused, connection,
                 adapter_id, terminal_binding_json, terminal_generation, last_seq,
                 created_at_ms, updated_at_ms, archived_at_ms)
             VALUES (?1, ?2, ?3, ?4, 'ready', 0, 'ok', ?5, NULL, 0, 0, ?6, ?6, NULL)",
            rusqlite::params![
                new.id.to_string(),
                new.flock_id,
                new.bot_id,
                new.title,
                new.adapter_id,
                ms(new.created_at)
            ],
        )?;
        refresh_session_state(&transaction, new.id, new.created_at)?;
        transaction.commit()?;
        self.get_chat_session(new.id)
    }

    /// Pins the registered identity of the session's sheep. Only a NULL value is
    /// written: once pinned, a later rename or archive of the bot does not
    /// change the session, and a second call is a no-op.
    pub fn pin_chat_sheep_bot_id(
        &mut self,
        session: SessionId,
        sheep: BotId,
    ) -> Result<ChatSessionRecord, StoreError> {
        self.connection().execute(
            "UPDATE chat_sessions SET sheep_bot_id = ?2
             WHERE id = ?1 AND sheep_bot_id IS NULL",
            rusqlite::params![session.to_string(), sheep.to_string()],
        )?;
        self.get_chat_session(session)
    }

    /// Reads one session by id.
    pub fn get_chat_session(
        &mut self,
        session: SessionId,
    ) -> Result<ChatSessionRecord, StoreError> {
        get_session(self.connection(), session)
    }

    /// Lists the sessions of a flock, newest first.
    pub fn list_chat_sessions(
        &mut self,
        flock_id: &str,
    ) -> Result<Vec<ChatSessionRecord>, StoreError> {
        validate_text(flock_id, "flock_id", 128)?;
        let sql = format!(
            "SELECT {SESSION_COLUMNS} FROM chat_sessions WHERE flock_id = ?1
             ORDER BY updated_at_ms DESC, id DESC"
        );
        let mut statement = self
            .connection()
            .prepare(&sql)
            .map_err(StoreError::from_sqlite)?;
        let rows = statement
            .query_map([flock_id], map_session)
            .map_err(StoreError::from_sqlite)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(StoreError::from_sqlite)
    }

    /// Records the current binding (or its absence) and the connection state.
    pub fn set_chat_binding(
        &mut self,
        session: SessionId,
        binding: Option<&TerminalBinding>,
        generation: u32,
        connection: ChatConnection,
        now: Timestamp,
    ) -> Result<ChatSessionRecord, StoreError> {
        let transaction = self.transaction()?;
        let binding_json = match binding {
            Some(binding) => Some(json_text(
                &serde_json::to_value(binding)
                    .map_err(|_| StoreError::InvalidValue("terminal binding".to_owned()))?,
            )?),
            None => None,
        };
        transaction.execute(
            "UPDATE chat_sessions SET terminal_binding_json = ?2, terminal_generation = ?3,
                 connection = ?4, updated_at_ms = ?5 WHERE id = ?1",
            rusqlite::params![
                session.to_string(),
                binding_json,
                i64::from(generation),
                connection.word(),
                ms(now)
            ],
        )?;
        refresh_session_state(&transaction, session, now)?;
        transaction.commit()?;
        self.get_chat_session(session)
    }

    /// Marks the connection lost or unconfirmable. The queue holds.
    pub fn set_chat_connection(
        &mut self,
        session: SessionId,
        connection: ChatConnection,
        now: Timestamp,
    ) -> Result<ChatSessionRecord, StoreError> {
        let transaction = self.transaction()?;
        transaction.execute(
            "UPDATE chat_sessions SET connection = ?2, updated_at_ms = ?3 WHERE id = ?1",
            rusqlite::params![session.to_string(), connection.word(), ms(now)],
        )?;
        refresh_session_state(&transaction, session, now)?;
        transaction.commit()?;
        self.get_chat_session(session)
    }

    /// Pauses or resumes a session; the queue is not discarded.
    pub fn set_chat_paused(
        &mut self,
        session: SessionId,
        paused: bool,
        now: Timestamp,
    ) -> Result<ChatSessionRecord, StoreError> {
        let transaction = self.transaction()?;
        transaction.execute(
            "UPDATE chat_sessions SET paused = ?2, updated_at_ms = ?3 WHERE id = ?1",
            rusqlite::params![session.to_string(), i64::from(paused), ms(now)],
        )?;
        refresh_session_state(&transaction, session, now)?;
        transaction.commit()?;
        self.get_chat_session(session)
    }

    /// Archives without deleting anything.
    pub fn archive_chat_session(
        &mut self,
        session: SessionId,
        archived: bool,
        now: Timestamp,
    ) -> Result<ChatSessionRecord, StoreError> {
        let transaction = self.transaction()?;
        transaction.execute(
            "UPDATE chat_sessions SET archived_at_ms = ?2, updated_at_ms = ?3 WHERE id = ?1",
            rusqlite::params![session.to_string(), archived.then(|| ms(now)), ms(now)],
        )?;
        refresh_session_state(&transaction, session, now)?;
        transaction.commit()?;
        self.get_chat_session(session)
    }

    /// Mirrors the composer draft with the cursor position.
    pub fn save_chat_draft(
        &mut self,
        session: SessionId,
        body: &str,
        cursor: usize,
        now: Timestamp,
    ) -> Result<(), StoreError> {
        if body.len() > 65_536 {
            return Err(StoreError::InvalidValue(
                "draft body exceeds 65536 bytes".to_owned(),
            ));
        }
        if cursor > body.len() {
            return Err(StoreError::InvalidValue(
                "draft cursor is past the body".to_owned(),
            ));
        }
        self.connection().execute(
            "INSERT INTO drafts(session_id, body, cursor, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(session_id) DO UPDATE SET body = excluded.body,
                 cursor = excluded.cursor, updated_at_ms = excluded.updated_at_ms",
            rusqlite::params![
                session.to_string(),
                body,
                i64::try_from(cursor).unwrap_or(i64::MAX),
                ms(now)
            ],
        )?;
        Ok(())
    }

    /// Loads a session draft, when it exists.
    pub fn chat_draft(
        &mut self,
        session: SessionId,
    ) -> Result<Option<ChatDraftRecord>, StoreError> {
        let row = self
            .connection()
            .query_row(
                "SELECT session_id, body, cursor, updated_at_ms FROM drafts WHERE session_id = ?1",
                [session.to_string()],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, i64>(3)?,
                    ))
                },
            )
            .map(Some)
            .or_else(|error| match error {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                other => Err(other),
            })
            .map_err(StoreError::from_sqlite)?;
        row.map(|(raw_session, body, cursor, updated_at_ms)| {
            let session_id = parse_session(&raw_session)?;
            Ok(ChatDraftRecord {
                session_id,
                body,
                cursor: cursor as usize,
                updated_at: sheeps_core::time::Timestamp::from_millis(updated_at_ms as u64),
            })
        })
        .transpose()
    }

    /// Explicit connection state of a session.
    pub fn chat_connection(&mut self, session: SessionId) -> Result<ChatConnection, StoreError> {
        let raw: String = self
            .connection()
            .query_row(
                "SELECT connection FROM chat_sessions WHERE id = ?1",
                [session.to_string()],
                |row| row.get(0),
            )
            .map_err(|error| match error {
                rusqlite::Error::QueryReturnedNoRows => StoreError::NotFound("chat session"),
                other => StoreError::from_sqlite(other),
            })?;
        ChatConnection::from_word(&raw).ok_or(StoreError::Corrupt)
    }
}
