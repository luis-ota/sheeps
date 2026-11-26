//! Idempotência de comandos locais e recibos de efeitos externos.

use rusqlite::{Connection, OptionalExtension, Transaction};
use serde::{Serialize, de::DeserializeOwned};

use crate::StoreError;
use crate::model::IdempotencyKey;
use crate::validation::{json_text, parse_json, validate_text, validate_timestamp};
use crate::writer::Store;

/// Executa uma mutação composta sob uma chave de idempotência.
///
/// A repetição com o mesmo hash devolve o resultado original sem executar o
/// fechamento. A mesma chave com hash diferente é sempre um conflito.
pub fn run_idempotent<T, F>(
    store: &mut Store,
    key: &IdempotencyKey,
    resource_type: &str,
    resource_id: &str,
    now_ms: i64,
    operation: F,
) -> Result<T, StoreError>
where
    T: Serialize + DeserializeOwned,
    F: FnOnce(&Transaction<'_>) -> Result<T, StoreError>,
{
    validate_text(&key.scope, "idempotency scope", 256)?;
    validate_text(&key.key, "idempotency key", 512)?;
    validate_text(resource_type, "resource_type", 128)?;
    validate_text(resource_id, "resource_id", 512)?;
    validate_timestamp(now_ms, "now_ms")?;
    let transaction = store.transaction()?;
    let existing = lookup_receipt(&transaction, &key.scope, &key.key)?;
    if let Some(existing) = existing {
        if existing.request_hash != key.request_hash {
            return Err(StoreError::IdempotencyConflict {
                scope: key.scope.clone(),
                key: key.key.clone(),
            });
        }
        if existing.resource_type != resource_type || existing.resource_id != resource_id {
            return Err(StoreError::Conflict(
                "recibo de idempotência aponta para outro recurso".to_owned(),
            ));
        }
        let result = parse_json(&existing.result_json, "command receipt")?;
        transaction.commit()?;
        return Ok(result);
    }

    let result = operation(&transaction)?;
    let result_json = json_text(&result)?;
    transaction.execute(
        "INSERT INTO command_receipts(scope, key, request_hash, resource_type,
             resource_id, result_json, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        rusqlite::params![
            key.scope,
            key.key,
            key.request_hash.as_str(),
            resource_type,
            resource_id,
            result_json,
            now_ms
        ],
    )?;
    transaction.commit()?;
    Ok(result)
}

#[derive(Debug)]
pub(crate) struct CommandReceipt {
    pub request_hash: crate::validation::Sha256Hash,
    pub resource_type: String,
    pub resource_id: String,
    pub result_json: String,
}

pub(crate) fn lookup_receipt(
    connection: &Connection,
    scope: &str,
    key: &str,
) -> Result<Option<CommandReceipt>, StoreError> {
    connection
        .query_row(
            "SELECT request_hash, resource_type, resource_id, result_json
             FROM command_receipts WHERE scope = ?1 AND key = ?2",
            [scope, key],
            |row| {
                Ok(CommandReceipt {
                    request_hash: crate::validation::Sha256Hash::parse(&row.get::<_, String>(0)?)
                        .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
                    resource_type: row.get(1)?,
                    resource_id: row.get(2)?,
                    result_json: row.get(3)?,
                })
            },
        )
        .optional()
        .map_err(StoreError::from_sqlite)
}
