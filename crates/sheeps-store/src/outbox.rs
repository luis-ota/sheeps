//! Outbox transacional at-least-once.

use rusqlite::{Connection, OptionalExtension};
use ulid::Ulid;

use crate::StoreError;
use crate::model::{
    ClaimOutbox, EffectReceipt, MarkOutboxUnknown, NewOutbox, OutboxDraft, OutboxItem, OutboxState,
    RetryOutbox,
};
use crate::repositories::{find_optional, parse_ulid, require_row, validate_optional_text};
use crate::validation::{
    exponential_backoff, json_text, payload_hash, validate_text, validate_timestamp,
};
use crate::writer::Store;

fn parse_state(raw: &str) -> Result<OutboxState, StoreError> {
    match raw {
        "pending" => Ok(OutboxState::Pending),
        "inflight" => Ok(OutboxState::Inflight),
        "unknown" => Ok(OutboxState::Unknown),
        "delivered" => Ok(OutboxState::Delivered),
        "dead" => Ok(OutboxState::Dead),
        _ => Err(StoreError::Corrupt),
    }
}

fn validate_draft(draft: &OutboxDraft) -> Result<(), StoreError> {
    validate_text(&draft.aggregate_type, "aggregate_type", 128)?;
    validate_text(&draft.aggregate_id, "aggregate_id", 512)?;
    validate_text(&draft.kind, "kind", 200)?;
    validate_text(&draft.consumer, "consumer", 128)?;
    validate_text(&draft.idempotency_key, "idempotency_key", 512)?;
    validate_timestamp(draft.available_at_ms, "available_at_ms")?;
    if draft.event_version == 0 {
        return Err(StoreError::InvalidValue(
            "event_version deve ser > 0".to_owned(),
        ));
    }
    Ok(())
}

fn map_outbox(row: &rusqlite::Row<'_>) -> rusqlite::Result<OutboxItem> {
    Ok(OutboxItem {
        outbox_id: parse_ulid(&row.get::<_, String>(0)?)
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
        aggregate_type: row.get(1)?,
        aggregate_id: row.get(2)?,
        aggregate_seq: row.get(3)?,
        kind: row.get(4)?,
        event_version: row.get(5)?,
        consumer: row.get(6)?,
        payload: crate::validation::parse_json(&row.get::<_, String>(7)?, "outbox payload")
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
        payload_hash: crate::validation::Sha256Hash::parse(&row.get::<_, String>(8)?)
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
        idempotency_key: row.get(9)?,
        state: parse_state(&row.get::<_, String>(10)?)
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
        attempts: row.get(11)?,
        available_at_ms: row.get(12)?,
        lease_owner: row.get(13)?,
        lease_until_ms: row.get(14)?,
        last_error_code: row.get(15)?,
        last_error_message: row.get(16)?,
        created_at_ms: row.get(17)?,
        updated_at_ms: row.get(18)?,
        delivered_at_ms: row.get(19)?,
    })
}

const COLUMNS: &str = "outbox_id, aggregate_type, aggregate_id, aggregate_seq, kind,
    event_version, consumer, payload_json, payload_hash, idempotency_key, state,
    attempts, available_at_ms, lease_owner, lease_until_ms, last_error_code,
    last_error_message, created_at_ms, updated_at_ms, delivered_at_ms";

pub(crate) fn insert_draft(
    connection: &Connection,
    draft: &OutboxDraft,
    aggregate_seq: i64,
    created_at_ms: i64,
) -> Result<Ulid, StoreError> {
    validate_draft(draft)?;
    validate_timestamp(created_at_ms, "created_at_ms")?;
    if aggregate_seq <= 0 {
        return Err(StoreError::InvalidValue(
            "aggregate_seq deve ser > 0".to_owned(),
        ));
    }
    let hash = payload_hash(&draft.payload)?;
    connection.execute(
        "INSERT INTO outbox(outbox_id, aggregate_type, aggregate_id, aggregate_seq,
             kind, event_version, consumer, payload_json, payload_hash, idempotency_key,
             state, attempts, available_at_ms, lease_owner, lease_until_ms,
             last_error_code, last_error_message, created_at_ms, updated_at_ms, delivered_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'pending', 0, ?11,
             NULL, NULL, NULL, NULL, ?12, ?12, NULL)",
        rusqlite::params![
            draft.outbox_id.to_string(),
            draft.aggregate_type,
            draft.aggregate_id,
            aggregate_seq,
            draft.kind,
            draft.event_version,
            draft.consumer,
            json_text(&draft.payload)?,
            hash.as_str(),
            draft.idempotency_key,
            draft.available_at_ms,
            created_at_ms
        ],
    )?;
    Ok(draft.outbox_id)
}

pub(crate) fn insert_outbox(
    connection: &Connection,
    item: &NewOutbox,
) -> Result<OutboxItem, StoreError> {
    insert_draft(
        connection,
        &item.draft,
        item.aggregate_seq,
        item.created_at_ms,
    )?;
    get_outbox(connection, item.draft.outbox_id)
}

pub(crate) fn get_outbox(
    connection: &Connection,
    outbox_id: Ulid,
) -> Result<OutboxItem, StoreError> {
    let sql = format!("SELECT {COLUMNS} FROM outbox WHERE outbox_id = ?1");
    let item = find_optional(connection, &sql, &[&outbox_id.to_string()], map_outbox)?;
    require_row(item, "outbox")
}

impl Store {
    pub fn enqueue_outbox(&mut self, item: NewOutbox) -> Result<OutboxItem, StoreError> {
        let transaction = self.transaction()?;
        let inserted = insert_outbox(&transaction, &item)?;
        transaction.commit()?;
        Ok(inserted)
    }

    pub fn get_outbox(&self, outbox_id: Ulid) -> Result<OutboxItem, StoreError> {
        get_outbox(self.connection(), outbox_id)
    }

    /// Claim curto e exclusivo. O efeito externo acontece depois do commit.
    pub fn claim_outbox(&mut self, claim: ClaimOutbox) -> Result<Option<OutboxItem>, StoreError> {
        validate_text(&claim.consumer, "consumer", 128)?;
        validate_text(&claim.owner, "owner", 256)?;
        validate_timestamp(claim.now_ms, "now_ms")?;
        validate_timestamp(claim.lease_until_ms, "lease_until_ms")?;
        if claim.lease_until_ms <= claim.now_ms {
            return Err(StoreError::InvalidValue(
                "lease_until_ms deve ser futuro".to_owned(),
            ));
        }

        let transaction = self.transaction()?;
        let candidate: Option<String> = transaction
            .query_row(
                "SELECT outbox_id FROM outbox
                 WHERE consumer = ?1 AND (
                     (state = 'pending' AND available_at_ms <= ?2)
                     OR (state = 'inflight' AND lease_until_ms <= ?2)
                 )
                 AND NOT EXISTS (
                     SELECT 1 FROM outbox AS earlier
                     WHERE earlier.aggregate_type = outbox.aggregate_type
                       AND earlier.aggregate_id = outbox.aggregate_id
                       AND earlier.aggregate_seq < outbox.aggregate_seq
                       AND earlier.state <> 'delivered'
                 )
                 ORDER BY created_at_ms ASC, aggregate_seq ASC, outbox_id ASC LIMIT 1",
                rusqlite::params![&claim.consumer, &claim.now_ms],
                |row| row.get(0),
            )
            .optional()?;
        let Some(outbox_id) = candidate else {
            transaction.commit()?;
            return Ok(None);
        };
        let changed = transaction.execute(
            "UPDATE outbox SET state = 'inflight', attempts = attempts + 1,
                 lease_owner = ?2, lease_until_ms = ?3, updated_at_ms = ?4
             WHERE outbox_id = ?1",
            rusqlite::params![
                &outbox_id,
                &claim.owner,
                &claim.lease_until_ms,
                &claim.now_ms
            ],
        )?;
        if changed != 1 {
            return Err(StoreError::Conflict(
                "claim da outbox mudou de estado".to_owned(),
            ));
        }
        let item = get_outbox(&transaction, parse_ulid(&outbox_id)?)?;
        transaction.commit()?;
        Ok(Some(item))
    }

    /// Confirmação e recibo do efeito no mesmo commit.
    pub fn complete_outbox(
        &mut self,
        outbox_id: Ulid,
        receipt: EffectReceipt,
    ) -> Result<(), StoreError> {
        validate_timestamp(receipt.completed_at_ms, "completed_at_ms")?;
        validate_text(&receipt.consumer, "consumer", 128)?;
        validate_text(&receipt.key, "key", 512)?;
        let transaction = self.transaction()?;
        let item = get_outbox(&transaction, outbox_id)?;
        if receipt.consumer != item.consumer || receipt.key != item.idempotency_key {
            return Err(StoreError::Conflict(
                "recibo não corresponde ao item da outbox".to_owned(),
            ));
        }
        if receipt.completed_at_ms < item.created_at_ms {
            return Err(StoreError::InvalidValue(
                "recibo anterior à criação da outbox".to_owned(),
            ));
        }
        let existing: Option<String> = transaction
            .query_row(
                "SELECT request_hash FROM effect_receipts WHERE consumer = ?1 AND key = ?2",
                [&receipt.consumer, &receipt.key],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(existing) = existing.as_ref() {
            if existing.as_str() != receipt.request_hash.as_str() {
                return Err(StoreError::IdempotencyConflict {
                    scope: receipt.consumer,
                    key: receipt.key,
                });
            }
        }
        if item.state == OutboxState::Delivered {
            if existing.is_none() {
                transaction.execute(
                    "INSERT INTO effect_receipts(consumer, key, request_hash, response_json, completed_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    rusqlite::params![
                        receipt.consumer,
                        receipt.key,
                        receipt.request_hash.as_str(),
                        json_text(&receipt.response)?,
                        receipt.completed_at_ms
                    ],
                )?;
            }
            transaction.commit()?;
            return Ok(());
        }
        if item.state != OutboxState::Inflight {
            return Err(StoreError::Conflict("outbox não está inflight".to_owned()));
        }

        if existing.is_none() {
            transaction.execute(
                "INSERT INTO effect_receipts(consumer, key, request_hash, response_json, completed_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                rusqlite::params![
                    receipt.consumer,
                    receipt.key,
                    receipt.request_hash.as_str(),
                    json_text(&receipt.response)?,
                    receipt.completed_at_ms
                ],
            )?;
        }
        transaction.execute(
            "UPDATE outbox SET state = 'delivered', lease_owner = NULL, lease_until_ms = NULL,
                 delivered_at_ms = ?2, updated_at_ms = ?2 WHERE outbox_id = ?1",
            rusqlite::params![outbox_id.to_string(), receipt.completed_at_ms],
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub fn retry_outbox(&mut self, retry: RetryOutbox) -> Result<OutboxItem, StoreError> {
        validate_timestamp(retry.now_ms, "now_ms")?;
        validate_optional_text(retry.error_code.as_deref(), "error_code", 128)?;
        validate_optional_text(
            retry.error_message_redacted.as_deref(),
            "error_message_redacted",
            4096,
        )?;
        if retry.policy.base_delay_ms < 0 || retry.policy.max_delay_ms < 0 {
            return Err(StoreError::InvalidValue(
                "backoff não pode ser negativo".to_owned(),
            ));
        }
        let transaction = self.transaction()?;
        let item = get_outbox(&transaction, retry.outbox_id)?;
        if !matches!(item.state, OutboxState::Pending | OutboxState::Inflight) {
            return Err(StoreError::Conflict("outbox não é retryável".to_owned()));
        }
        if retry.now_ms < item.created_at_ms {
            return Err(StoreError::InvalidValue(
                "retry anterior à criação da outbox".to_owned(),
            ));
        }
        let (state, available_at_ms) = if retry.permanent {
            ("dead", item.available_at_ms)
        } else {
            let delay = exponential_backoff(
                item.attempts,
                retry.policy.base_delay_ms,
                retry.policy.max_delay_ms,
            );
            let available_at_ms = retry.now_ms.saturating_add(delay);
            ("pending", available_at_ms)
        };
        transaction.execute(
            "UPDATE outbox SET state = ?2, available_at_ms = ?3, lease_owner = NULL,
                 lease_until_ms = NULL, last_error_code = ?4, last_error_message = ?5,
                 updated_at_ms = ?6 WHERE outbox_id = ?1",
            rusqlite::params![
                retry.outbox_id.to_string(),
                state,
                available_at_ms,
                retry.error_code,
                retry.error_message_redacted,
                retry.now_ms
            ],
        )?;
        let updated = get_outbox(&transaction, retry.outbox_id)?;
        transaction.commit()?;
        Ok(updated)
    }

    /// Timeout/resultado ambíguo nunca volta automaticamente para `pending`.
    pub fn mark_outbox_unknown(
        &mut self,
        command: MarkOutboxUnknown,
    ) -> Result<OutboxItem, StoreError> {
        validate_timestamp(command.now_ms, "now_ms")?;
        validate_text(&command.reason_code, "reason_code", 128)?;
        validate_text(&command.reason_redacted, "reason_redacted", 4096)?;
        let transaction = self.transaction()?;
        let item = get_outbox(&transaction, command.outbox_id)?;
        if !matches!(item.state, OutboxState::Pending | OutboxState::Inflight) {
            return Err(StoreError::Conflict(
                "outbox não pode ficar unknown".to_owned(),
            ));
        }
        if command.now_ms < item.created_at_ms {
            return Err(StoreError::InvalidValue(
                "marcação unknown anterior à criação da outbox".to_owned(),
            ));
        }
        transaction.execute(
            "UPDATE outbox SET state = 'unknown', lease_owner = NULL, lease_until_ms = NULL,
                 last_error_code = ?2, last_error_message = ?3, updated_at_ms = ?4
             WHERE outbox_id = ?1",
            rusqlite::params![
                command.outbox_id.to_string(),
                command.reason_code,
                command.reason_redacted,
                command.now_ms
            ],
        )?;
        let updated = get_outbox(&transaction, command.outbox_id)?;
        transaction.commit()?;
        Ok(updated)
    }
}
