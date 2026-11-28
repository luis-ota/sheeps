use std::path::{Component, Path};

use rusqlite::Connection;

use super::{
    find_optional, page_limit, parse_run_id, parse_ulid, require_row, validate_optional_text,
};
use crate::StoreError;
use crate::model::{ArtifactRecord, ArtifactVerificationState, NewArtifact};
use crate::validation::validate_timestamp;
use crate::writer::Store;

fn verification_text(state: ArtifactVerificationState) -> &'static str {
    match state {
        ArtifactVerificationState::Pending => "pending",
        ArtifactVerificationState::Verified => "verified",
        ArtifactVerificationState::Rejected => "rejected",
    }
}

fn parse_verification(raw: &str) -> Result<ArtifactVerificationState, StoreError> {
    match raw {
        "pending" => Ok(ArtifactVerificationState::Pending),
        "verified" => Ok(ArtifactVerificationState::Verified),
        "rejected" => Ok(ArtifactVerificationState::Rejected),
        _ => Err(StoreError::Corrupt),
    }
}

fn validate_relative_path(raw: &str) -> Result<(), StoreError> {
    if raw.is_empty()
        || raw.len() > 1024
        || raw.contains('\\')
        || raw.contains('\0')
        || raw.contains("//")
    {
        return Err(StoreError::InvalidValue(
            "relative_path is invalid".to_owned(),
        ));
    }
    let path = Path::new(raw);
    if path.is_absolute()
        || path.components().any(|component| {
            matches!(
                component,
                Component::ParentDir | Component::Prefix(_) | Component::RootDir
            )
        })
    {
        return Err(StoreError::InvalidValue(
            "relative_path must be relative and without ..".to_owned(),
        ));
    }
    if raw.ends_with('/') {
        return Err(StoreError::InvalidValue(
            "relative_path must point to a file".to_owned(),
        ));
    }
    Ok(())
}

fn map_artifact(row: &rusqlite::Row<'_>) -> rusqlite::Result<ArtifactRecord> {
    Ok(ArtifactRecord {
        artifact_id: parse_ulid(&row.get::<_, String>(0)?)
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
        run_id: parse_run_id(&row.get::<_, String>(1)?)
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
        attempt_id: row
            .get::<_, Option<String>>(2)?
            .map(|raw| parse_ulid(&raw))
            .transpose()
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
        kind: row.get(3)?,
        relative_path: row.get(4)?,
        sha256: crate::validation::Sha256Hash::parse(&row.get::<_, String>(5)?)
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
        size_bytes: row.get::<_, i64>(6)? as u64,
        media_type: row.get(7)?,
        verification_state: parse_verification(&row.get::<_, String>(8)?)
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
        created_at_ms: row.get(9)?,
        verified_at_ms: row.get(10)?,
    })
}

pub(crate) fn get_artifact(
    connection: &Connection,
    artifact_id: ulid::Ulid,
) -> Result<ArtifactRecord, StoreError> {
    let artifact = find_optional(
        connection,
        "SELECT artifact_id, run_id, attempt_id, kind, relative_path, sha256,
             size_bytes, media_type, verification_state, created_at_ms, verified_at_ms
         FROM artifacts WHERE artifact_id = ?1",
        &[&artifact_id.to_string()],
        map_artifact,
    )?;
    require_row(artifact, "artifact")
}

pub(crate) fn insert_artifact(
    connection: &Connection,
    artifact: &NewArtifact,
) -> Result<ArtifactRecord, StoreError> {
    validate_timestamp(artifact.created_at_ms, "created_at_ms")?;
    validate_relative_path(&artifact.relative_path)?;
    if artifact.size_bytes > i64::MAX as u64 {
        return Err(StoreError::InvalidValue(
            "size_bytes exceeds SQLite INTEGER".to_owned(),
        ));
    }
    if artifact.kind.is_empty() || artifact.kind.len() > 128 {
        return Err(StoreError::InvalidValue("kind is invalid".to_owned()));
    }
    validate_optional_text(artifact.media_type.as_deref(), "media_type", 255)?;
    connection.execute(
        "INSERT INTO artifacts(artifact_id, run_id, attempt_id, kind, relative_path,
             sha256, size_bytes, media_type, verification_state, created_at_ms, verified_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'pending', ?9, NULL)",
        rusqlite::params![
            artifact.artifact_id.to_string(),
            artifact.run_id.to_string(),
            artifact.attempt_id.map(|id| id.to_string()),
            artifact.kind,
            artifact.relative_path,
            artifact.sha256.as_str(),
            artifact.size_bytes as i64,
            artifact.media_type,
            artifact.created_at_ms
        ],
    )?;
    get_artifact(connection, artifact.artifact_id)
}

pub(crate) fn list_artifacts(
    connection: &Connection,
    run_id: sheeps_core::ids::RunId,
    limit: u32,
) -> Result<Vec<ArtifactRecord>, StoreError> {
    let limit = page_limit(limit)?;
    let mut statement = connection.prepare(
        "SELECT artifact_id, run_id, attempt_id, kind, relative_path, sha256,
             size_bytes, media_type, verification_state, created_at_ms, verified_at_ms
         FROM artifacts WHERE run_id = ?1 ORDER BY created_at_ms, artifact_id LIMIT ?2",
    )?;
    statement
        .query_map(rusqlite::params![run_id.to_string(), limit], map_artifact)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(StoreError::from_sqlite)
}

impl Store {
    pub fn record_artifact(&mut self, artifact: NewArtifact) -> Result<ArtifactRecord, StoreError> {
        let transaction = self.transaction()?;
        let record = insert_artifact(&transaction, &artifact)?;
        transaction.commit()?;
        Ok(record)
    }

    pub fn get_artifact(&self, artifact_id: ulid::Ulid) -> Result<ArtifactRecord, StoreError> {
        get_artifact(self.connection(), artifact_id)
    }

    pub fn list_artifacts(
        &self,
        run_id: sheeps_core::ids::RunId,
        limit: u32,
    ) -> Result<Vec<ArtifactRecord>, StoreError> {
        list_artifacts(self.connection(), run_id, limit)
    }

    pub fn verify_artifact(
        &mut self,
        artifact_id: ulid::Ulid,
        verified: bool,
        verified_at_ms: i64,
    ) -> Result<ArtifactRecord, StoreError> {
        validate_timestamp(verified_at_ms, "verified_at_ms")?;
        let transaction = self.transaction()?;
        let current = get_artifact(&transaction, artifact_id)?;
        if current.verification_state != ArtifactVerificationState::Pending {
            return Err(StoreError::Conflict(
                "artifact has already been verified".to_owned(),
            ));
        }
        if verified_at_ms < current.created_at_ms {
            return Err(StoreError::InvalidValue(
                "verification earlier than creation".to_owned(),
            ));
        }
        let state = if verified {
            ArtifactVerificationState::Verified
        } else {
            ArtifactVerificationState::Rejected
        };
        transaction.execute(
            "UPDATE artifacts SET verification_state = ?2, verified_at_ms = ?3 WHERE artifact_id = ?1",
            rusqlite::params![artifact_id.to_string(), verification_text(state), verified_at_ms],
        )?;
        let artifact = get_artifact(&transaction, artifact_id)?;
        transaction.commit()?;
        Ok(artifact)
    }
}
