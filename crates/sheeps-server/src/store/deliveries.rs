//! Webhook deliveries: durable acceptance, dedupe and reads.
//!
//! The delivery is persisted before `202` and the automation decision happens
//! afterwards, in the durable queue. A replay creates neither a second
//! delivery nor a second run (docs/product/automation.md §10.3).

use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;

use crate::error::{ServerError, ServerResult};
use crate::store::audit::{self, AuditDecision, AuditEntry};
use crate::store::{ServerStore, Tx, new_id};

/// Data of an already verified delivery.
#[derive(Debug, Clone)]
pub struct NewDelivery<'a> {
    /// Workspace resolved by the hook, never by the body.
    pub workspace_id: &'a str,
    /// Hook that received the POST.
    pub hook_id: &'a str,
    /// Event type (`github.push`).
    pub event: &'a str,
    /// Effective idempotency key.
    pub idempotency_key: &'a str,
    /// Hexadecimal SHA-256 of the raw body.
    pub body_sha256: &'a str,
    /// Body size in bytes.
    pub body_len: usize,
    /// Instant of acceptance.
    pub received_at_ms: i64,
    /// Key retention window.
    pub expires_at_ms: i64,
}

/// Persisted delivery.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DeliveryRecord {
    /// Public `dlv_...` id.
    pub delivery_id: String,
    /// Originating hook.
    pub hook_id: String,
    /// Owning workspace.
    pub workspace_id: String,
    /// Verified event.
    pub event: String,
    /// Idempotency key.
    pub idempotency_key: String,
    /// Body digest.
    pub body_sha256: String,
    /// Body size.
    pub body_len: i64,
    /// Receipt instant.
    pub received_at_ms: i64,
    /// Dedupe expiry.
    pub expires_at_ms: i64,
    /// Delivery state.
    pub status: String,
    /// Materialized work item, when present.
    pub work_item_id: Option<String>,
    /// Resulting run, when present.
    pub run_id: Option<String>,
}

/// Result of an acceptance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeliveryAcceptance {
    /// New delivery persisted.
    Created(DeliveryRecord),
    /// Identical replay: returns the original receipt.
    Duplicate(DeliveryRecord),
}

/// Persists the delivery and the audit in the same transaction.
///
/// The same key with a different digest is `E_IDEMPOTENCY_CONFLICT`, audited,
/// without creating a delivery. An identical replay returns the original
/// receipt.
pub fn accept(store: &mut ServerStore, new: NewDelivery<'_>) -> ServerResult<DeliveryAcceptance> {
    let tx = store.transaction()?;
    if let Some(existing) = find_by_key(&tx, new.hook_id, new.idempotency_key)? {
        if existing.body_sha256 == new.body_sha256 && existing.body_len == new.body_len as i64 {
            audit::append(
                &tx,
                AuditEntry {
                    workspace_id: &existing.workspace_id,
                    actor: &format!("hook:{id}", id = new.hook_id),
                    action: "webhook.duplicate",
                    decision: AuditDecision::Observed,
                    object_kind: "delivery",
                    object_id: &existing.delivery_id,
                    reason_code: Some("duplicate"),
                    detail: &serde_json::json!({"body_sha256": new.body_sha256}),
                    occurred_at_ms: new.received_at_ms,
                },
            )?;
            tx.commit()?;
            return Ok(DeliveryAcceptance::Duplicate(existing));
        }
        audit::append(
            &tx,
            AuditEntry {
                workspace_id: existing.workspace_id.as_str(),
                actor: &format!("hook:{id}", id = new.hook_id),
                action: "webhook.rejected",
                decision: AuditDecision::Denied,
                object_kind: "delivery",
                object_id: &existing.delivery_id,
                reason_code: Some("idempotency_conflict"),
                detail: &serde_json::json!({"body_sha256": new.body_sha256}),
                occurred_at_ms: new.received_at_ms,
            },
        )?;
        tx.commit()?;
        return Err(ServerError::IdempotencyConflict);
    }

    let delivery_id = new_id("dlv_");
    tx.execute(
        "INSERT INTO webhook_deliveries(
            delivery_id, hook_id, workspace_id, event, idempotency_key,
            body_sha256, body_len, received_at_ms, expires_at_ms, status
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'accepted')",
        rusqlite::params![
            delivery_id,
            new.hook_id,
            new.workspace_id,
            new.event,
            new.idempotency_key,
            new.body_sha256,
            new.body_len as i64,
            new.received_at_ms,
            new.expires_at_ms,
        ],
    )?;
    audit::append(
        &tx,
        AuditEntry {
            workspace_id: new.workspace_id,
            actor: &format!("hook:{id}", id = new.hook_id),
            action: "webhook.accepted",
            decision: AuditDecision::Accepted,
            object_kind: "delivery",
            object_id: &delivery_id,
            reason_code: None,
            detail: &serde_json::json!({
                "event": new.event,
                "body_sha256": new.body_sha256,
                "body_len": new.body_len,
            }),
            occurred_at_ms: new.received_at_ms,
        },
    )?;
    let record = get_from(&tx, &delivery_id)?.ok_or_else(|| ServerError::Internal)?;
    tx.commit()?;
    Ok(DeliveryAcceptance::Created(record))
}

/// Looks up a delivery by public id.
pub fn get(store: &ServerStore, delivery_id: &str) -> ServerResult<Option<DeliveryRecord>> {
    get_from(store.connection(), delivery_id)
}

fn get_from(connection: &Connection, delivery_id: &str) -> ServerResult<Option<DeliveryRecord>> {
    connection
        .query_row(
            "SELECT delivery_id, hook_id, workspace_id, event, idempotency_key,
                    body_sha256, body_len, received_at_ms, expires_at_ms, status,
                    work_item_id, run_id
             FROM webhook_deliveries WHERE delivery_id = ?1",
            [delivery_id],
            map_record,
        )
        .optional()
        .map_err(ServerError::from)
}

/// Accepted deliveries still without a work item, for the automation matcher.
pub fn pending_for_hook(
    connection: &Connection,
    hook_id: &str,
    limit: u32,
) -> ServerResult<Vec<DeliveryRecord>> {
    let mut statement = connection.prepare(
        "SELECT delivery_id, hook_id, workspace_id, event, idempotency_key,
                body_sha256, body_len, received_at_ms, expires_at_ms, status,
                work_item_id, run_id
         FROM webhook_deliveries
         WHERE hook_id = ?1 AND status = 'accepted'
         ORDER BY received_at_ms ASC, delivery_id ASC LIMIT ?2",
    )?;
    let rows = statement.query_map(rusqlite::params![hook_id, limit], map_record)?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(ServerError::from)
}

/// Marks the delivery as filtered out because no automation subscribed to
/// its exact event. This closes the inbox instead of leaving it pending.
pub(crate) fn mark_filtered_out(tx: &Tx<'_>, delivery_id: &str) -> ServerResult<()> {
    let changed = tx.execute(
        "UPDATE webhook_deliveries
         SET status = 'filtered_out'
         WHERE delivery_id = ?1 AND status = 'accepted'",
        [delivery_id],
    )?;
    if changed != 1 {
        return Err(ServerError::Conflict("delivery is not pending"));
    }
    Ok(())
}

/// Marks the delivery as queued for a work item.
pub(crate) fn mark_queued(tx: &Tx<'_>, delivery_id: &str, work_item_id: &str) -> ServerResult<()> {
    let changed = tx.execute(
        "UPDATE webhook_deliveries
         SET status = 'queued', work_item_id = ?2
         WHERE delivery_id = ?1 AND status = 'accepted'",
        rusqlite::params![delivery_id, work_item_id],
    )?;
    if changed != 1 {
        return Err(ServerError::Conflict("delivery is not pending"));
    }
    Ok(())
}

fn map_record(row: &rusqlite::Row<'_>) -> rusqlite::Result<DeliveryRecord> {
    Ok(DeliveryRecord {
        delivery_id: row.get(0)?,
        hook_id: row.get(1)?,
        workspace_id: row.get(2)?,
        event: row.get(3)?,
        idempotency_key: row.get(4)?,
        body_sha256: row.get(5)?,
        body_len: row.get(6)?,
        received_at_ms: row.get(7)?,
        expires_at_ms: row.get(8)?,
        status: row.get(9)?,
        work_item_id: row.get(10)?,
        run_id: row.get(11)?,
    })
}

fn find_by_key(
    connection: &Connection,
    hook_id: &str,
    key: &str,
) -> ServerResult<Option<DeliveryRecord>> {
    connection
        .query_row(
            "SELECT delivery_id, hook_id, workspace_id, event, idempotency_key,
                    body_sha256, body_len, received_at_ms, expires_at_ms, status,
                    work_item_id, run_id
             FROM webhook_deliveries
             WHERE hook_id = ?1 AND idempotency_key = ?2",
            rusqlite::params![hook_id, key],
            map_record,
        )
        .optional()
        .map_err(ServerError::from)
}
