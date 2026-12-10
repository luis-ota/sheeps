//! Chat artifact persistence (`chat_artifacts`).

use rusqlite::Connection;
use sha2::{Digest, Sha256};
use sheeps_core::chat::{SessionId, TurnId};

use super::chat_support::{corrupt, ms, parse_session, parse_turn, ts};
use super::{find_optional, page_limit, require_row, validate_optional_text};
use crate::StoreError;
use crate::chat_model::{ChatArtifactKind, ChatArtifactRecord, NewChatArtifact};
use crate::validation::{Sha256Hash, json_text, parse_json, validate_text};
use crate::writer::Store;

fn validate_artifact_id(id: &str) -> Result<(), StoreError> {
    if id.len() != 30 || !id.starts_with("art_") || ulid::Ulid::from_string(&id[4..]).is_err() {
        return Err(StoreError::InvalidValue(
            "artifact id must be art_<ULID>".to_owned(),
        ));
    }
    Ok(())
}

fn content_sha256(content: &str) -> Sha256Hash {
    let mut hasher = Sha256::new();
    hasher.update(content.as_bytes());
    let hex = format!("{:x}", hasher.finalize());
    Sha256Hash::parse(&hex).expect("sha256 hex is 64 lowercase hex chars")
}

fn map_artifact(row: &rusqlite::Row<'_>) -> rusqlite::Result<ChatArtifactRecord> {
    let kind = ChatArtifactKind::from_word(&row.get::<_, String>(3)?)
        .ok_or_else(|| corrupt(StoreError::Corrupt))?;
    let content_hash = Sha256Hash::parse(&row.get::<_, String>(7)?).map_err(corrupt)?;
    let size_bytes =
        u64::try_from(row.get::<_, i64>(8)?).map_err(|_| corrupt(StoreError::Corrupt))?;
    let turn_id = row
        .get::<_, Option<String>>(2)?
        .map(|raw| parse_turn(&raw))
        .transpose()
        .map_err(corrupt)?;
    Ok(ChatArtifactRecord {
        id: row.get(0)?,
        session_id: parse_session(&row.get::<_, String>(1)?).map_err(corrupt)?,
        turn_id,
        kind,
        title: row.get(4)?,
        media_type: row.get(5)?,
        content: row.get(6)?,
        content_hash,
        size_bytes,
        metadata: parse_json(&row.get::<_, String>(9)?, "chat artifact metadata")
            .map_err(corrupt)?,
        created_at: ts(row.get(10)?),
        updated_at: ts(row.get(11)?),
    })
}

fn get_artifact_row(connection: &Connection, id: &str) -> Result<ChatArtifactRecord, StoreError> {
    let found = find_optional(
        connection,
        "SELECT id, session_id, turn_id, kind, title, media_type, content, content_hash,
             size_bytes, metadata_json, created_at_ms, updated_at_ms
         FROM chat_artifacts
         WHERE id = ?1",
        &[&id],
        map_artifact,
    )?;
    require_row(found, "chat_artifact")
}

impl Store {
    /// Persists a chat artifact (`diff_turn`, `diff_working`, `diff_branch`, `log`, `checks`, `export`, `review`).
    pub fn put_chat_artifact(
        &mut self,
        artifact: NewChatArtifact,
    ) -> Result<ChatArtifactRecord, StoreError> {
        validate_artifact_id(&artifact.id)?;
        validate_optional_text(artifact.title.as_deref(), "title", 500)?;
        validate_text(&artifact.media_type, "media_type", 255)?;

        let hash = content_sha256(&artifact.content);
        let size_bytes = i64::try_from(artifact.content.len())
            .map_err(|_| StoreError::InvalidValue("artifact content too large".to_owned()))?;
        let metadata_json = json_text(&artifact.metadata)?;
        let created_ms = ms(artifact.created_at);

        let transaction = self.transaction()?;
        transaction.execute(
            "INSERT INTO chat_artifacts(
                 id, session_id, turn_id, kind, title, media_type, content, content_hash,
                 size_bytes, metadata_json, created_at_ms, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11)",
            rusqlite::params![
                artifact.id,
                artifact.session_id.to_string(),
                artifact.turn_id.map(|id| id.to_string()),
                artifact.kind.word(),
                artifact.title,
                artifact.media_type,
                artifact.content,
                hash.as_str(),
                size_bytes,
                metadata_json,
                created_ms
            ],
        )?;
        let record = get_artifact_row(&transaction, &artifact.id)?;
        transaction.commit()?;
        Ok(record)
    }

    /// Loads a chat artifact by id.
    pub fn get_chat_artifact(&self, id: &str) -> Result<ChatArtifactRecord, StoreError> {
        get_artifact_row(self.connection(), id)
    }

    /// Lists chat artifacts for a session, optionally filtered by kind and/or turn_id.
    pub fn list_chat_artifacts(
        &self,
        session_id: SessionId,
        kind: Option<ChatArtifactKind>,
        turn_id: Option<TurnId>,
        limit: u32,
    ) -> Result<Vec<ChatArtifactRecord>, StoreError> {
        let limit = page_limit(limit)?;
        let mut statement = self.connection().prepare(
            "SELECT id, session_id, turn_id, kind, title, media_type, content, content_hash,
                 size_bytes, metadata_json, created_at_ms, updated_at_ms
             FROM chat_artifacts
             WHERE session_id = ?1
               AND (?2 IS NULL OR kind = ?2)
               AND (?3 IS NULL OR turn_id = ?3)
             ORDER BY created_at_ms DESC, id DESC
             LIMIT ?4",
        )?;
        statement
            .query_map(
                rusqlite::params![
                    session_id.to_string(),
                    kind.map(ChatArtifactKind::word),
                    turn_id.map(|id| id.to_string()),
                    limit
                ],
                map_artifact,
            )?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(StoreError::from_sqlite)
    }

    /// Returns the most recent chat artifact matching `(session_id, kind, turn_id)`.
    pub fn latest_chat_artifact(
        &self,
        session_id: SessionId,
        kind: ChatArtifactKind,
        turn_id: Option<TurnId>,
    ) -> Result<Option<ChatArtifactRecord>, StoreError> {
        let mut items = self.list_chat_artifacts(session_id, Some(kind), turn_id, 1)?;
        Ok(items.pop())
    }
}
