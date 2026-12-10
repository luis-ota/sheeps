//! Secret metadata reference persistence (`secret_refs`).
//!
//! Plaintext secret bytes must NEVER be stored in SQLite. Only validated
//! `secret://<NAME>` references and keyring metadata are persisted here.

use rusqlite::Connection;
use sheeps_core::secret::SecretRef;

use super::{find_optional, require_row};
use crate::StoreError;
use crate::model::{NewSecretRef, SecretRefRecord};
use crate::validation::{validate_text, validate_timestamp};
use crate::writer::Store;

fn map_secret_ref(row: &rusqlite::Row<'_>) -> rusqlite::Result<SecretRefRecord> {
    let raw_ref: String = row.get(0)?;
    let reference =
        SecretRef::parse(&raw_ref).map_err(|_| crate::error::corrupt_row(StoreError::Corrupt))?;
    Ok(SecretRefRecord {
        reference,
        scope: row.get(1)?,
        provider: row.get(2)?,
        keyring_key: row.get(3)?,
        created_at_ms: row.get(4)?,
        updated_at_ms: row.get(5)?,
    })
}

fn get_secret_ref_row(
    connection: &Connection,
    reference: &SecretRef,
) -> Result<SecretRefRecord, StoreError> {
    let found = find_optional(
        connection,
        "SELECT reference, scope, provider, keyring_key, created_at_ms, updated_at_ms
         FROM secret_refs
         WHERE reference = ?1",
        &[&reference.as_str()],
        map_secret_ref,
    )?;
    require_row(found, "secret_ref")
}

fn validate_keyring_key(key: &str) -> Result<(), StoreError> {
    validate_text(key, "keyring_key", 256)?;
    if key.chars().any(char::is_whitespace) {
        return Err(StoreError::InvalidValue(
            "keyring_key must not contain whitespace".to_owned(),
        ));
    }
    Ok(())
}

impl Store {
    /// Registers or updates metadata for a `secret://<NAME>` reference.
    /// Plaintext secret values are never accepted or stored.
    pub fn upsert_secret_ref(
        &mut self,
        input: NewSecretRef,
    ) -> Result<SecretRefRecord, StoreError> {
        validate_text(&input.scope, "scope", 200)?;
        validate_text(&input.provider, "provider", 200)?;
        validate_keyring_key(&input.keyring_key)?;
        validate_timestamp(input.created_at_ms, "created_at_ms")?;

        let transaction = self.transaction()?;
        transaction.execute(
            "INSERT INTO secret_refs(
                 reference, scope, provider, keyring_key, created_at_ms, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?5)
             ON CONFLICT(reference) DO UPDATE SET
                 scope = excluded.scope,
                 provider = excluded.provider,
                 keyring_key = excluded.keyring_key,
                 updated_at_ms = CASE
                     WHEN excluded.updated_at_ms >= secret_refs.updated_at_ms
                     THEN excluded.updated_at_ms
                     ELSE secret_refs.updated_at_ms
                 END",
            rusqlite::params![
                input.reference.as_str(),
                input.scope,
                input.provider,
                input.keyring_key,
                input.created_at_ms
            ],
        )?;
        let record = get_secret_ref_row(&transaction, &input.reference)?;
        transaction.commit()?;
        Ok(record)
    }

    /// Loads metadata for a `secret://<NAME>` reference.
    pub fn get_secret_ref(&self, reference: &SecretRef) -> Result<SecretRefRecord, StoreError> {
        get_secret_ref_row(self.connection(), reference)
    }

    /// Lists all registered secret metadata references, optionally filtered by scope.
    pub fn list_secret_refs(
        &self,
        scope_filter: Option<&str>,
    ) -> Result<Vec<SecretRefRecord>, StoreError> {
        match scope_filter {
            Some(scope) => {
                let mut statement = self.connection().prepare(
                    "SELECT reference, scope, provider, keyring_key, created_at_ms, updated_at_ms
                     FROM secret_refs
                     WHERE scope = ?1
                     ORDER BY reference ASC",
                )?;
                statement
                    .query_map([scope], map_secret_ref)?
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(StoreError::from_sqlite)
            }
            None => {
                let mut statement = self.connection().prepare(
                    "SELECT reference, scope, provider, keyring_key, created_at_ms, updated_at_ms
                     FROM secret_refs
                     ORDER BY reference ASC",
                )?;
                statement
                    .query_map([], map_secret_ref)?
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(StoreError::from_sqlite)
            }
        }
    }
}
