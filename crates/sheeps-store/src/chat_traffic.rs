//! Read-only feed of chat traffic for the TUI canvas.
//!
//! Only ids and kinds leave this module. Nothing here reads message parts,
//! queue bodies, commands or any other content column. The cursor is the
//! SQLite `rowid` high-water mark of each table. `messages` is append-only by
//! trigger (no update of identity, no delete). `chat_approvals` is append-only
//! by convention only: rows are inserted and their state changes, and no
//! trigger forbids deletes. A gate is reported only while it is still
//! `pending` at poll time, so a decided or expired gate is skipped.

use rusqlite::params;
use sheeps_core::chat::Origin;

use crate::{ReaderStore, StoreError};

/// Rowid high-water marks already delivered to a feed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ChatTrafficCursor {
    /// Last `messages.rowid` seen.
    pub messages: i64,
    /// Last `chat_approvals.rowid` seen.
    pub gates: i64,
}

/// The kind of a traffic record. Only kinds that can name their endpoints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatTrafficKind {
    /// The local human wrote to the session's sheep.
    HumanMessage,
    /// The session's sheep wrote to the human.
    SheepReply,
    /// One sheep wrote to another (names as stored in `origin_json`).
    SheepMessage { from: String, to: String },
    /// The session's sheep asked the human for a decision (pending gate).
    Gate,
}

/// One traffic record: stored id, the session's bot name and the kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatTrafficRecord {
    /// Stored id: `msg_…` for messages, `appr_…` for gates.
    pub id: String,
    /// The session's pinned sheep identity, `chat_sessions.sheep_bot_id` (a
    /// ULID). Sessions without a pin produce no record: a display name is never
    /// used as an endpoint.
    pub session_bot: String,
    pub kind: ChatTrafficKind,
}

impl ReaderStore {
    /// Current high-water marks. A feed takes this once when it starts, so
    /// rows written before it started are never replayed.
    pub fn chat_traffic_head(&self) -> Result<ChatTrafficCursor, StoreError> {
        let connection = self.connection();
        let messages =
            connection.query_row("SELECT COALESCE(MAX(rowid), 0) FROM messages", [], |row| {
                row.get::<_, i64>(0)
            })?;
        let gates = connection.query_row(
            "SELECT COALESCE(MAX(rowid), 0) FROM chat_approvals",
            [],
            |row| row.get::<_, i64>(0),
        )?;
        Ok(ChatTrafficCursor { messages, gates })
    }

    /// Up to `limit` rows past `cursor` from each table, oldest first. Returns
    /// the records that carry endpoints, and the cursor advanced past every row
    /// read (including rows that produced no record, such as system messages).
    pub fn chat_traffic_after(
        &self,
        cursor: ChatTrafficCursor,
        limit: usize,
    ) -> Result<(Vec<ChatTrafficRecord>, ChatTrafficCursor), StoreError> {
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let connection = self.connection();
        let mut next = cursor;
        let mut records = Vec::new();

        // Only the pinned identity is an endpoint. A session without a pin is
        // read past (the cursor still advances) and produces no record.
        let mut messages = connection.prepare_cached(
            "SELECT m.rowid, m.id, m.origin_json, cs.sheep_bot_id
             FROM messages m JOIN chat_sessions cs ON cs.id = m.session_id
             WHERE m.rowid > ?1 ORDER BY m.rowid LIMIT ?2",
        )?;
        let rows = messages.query_map(params![cursor.messages, limit], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
            ))
        })?;
        for row in rows {
            let (rowid, id, origin_json, sheep) = row?;
            next.messages = rowid;
            let (Some(session_bot), Some(kind)) = (sheep, message_kind(&origin_json)) else {
                continue;
            };
            records.push(ChatTrafficRecord {
                id,
                session_bot,
                kind,
            });
        }

        let mut gates = connection.prepare_cached(
            "SELECT a.rowid, a.id, a.state, cs.sheep_bot_id
             FROM chat_approvals a JOIN chat_sessions cs ON cs.id = a.session_id
             WHERE a.rowid > ?1 ORDER BY a.rowid LIMIT ?2",
        )?;
        let rows = gates.query_map(params![cursor.gates, limit], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
            ))
        })?;
        for row in rows {
            let (rowid, id, state, sheep) = row?;
            next.gates = rowid;
            if let (Some(session_bot), "pending") = (sheep, state.as_str()) {
                records.push(ChatTrafficRecord {
                    id,
                    session_bot,
                    kind: ChatTrafficKind::Gate,
                });
            }
        }

        Ok((records, next))
    }
}

/// Maps a stored origin to a traffic kind. System messages have no sheep
/// endpoint and are not traffic. Unknown or unparseable origins are skipped.
fn message_kind(origin_json: &str) -> Option<ChatTrafficKind> {
    match serde_json::from_str::<Origin>(origin_json).ok()? {
        Origin::Human => Some(ChatTrafficKind::HumanMessage),
        Origin::Sheep => Some(ChatTrafficKind::SheepReply),
        Origin::SheepToSheep { from, to } => Some(ChatTrafficKind::SheepMessage { from, to }),
        Origin::System => None,
    }
}
