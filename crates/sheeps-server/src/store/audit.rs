//! Append-only audit trail on the canonical `audit_events` table.
//!
//! Every acceptance, rejection, claim, wake and decision writes a row in the
//! same transaction as the state it describes. The canonical table is
//! append-only (triggers in migration 0001) and each row carries the SHA-256 of
//! its payload, so [`intact`] detects an edited payload. The row stores only
//! metadata and digests: never a body, prompt, token or secret.

use rusqlite::{Connection, OptionalExtension};

use crate::crypto::sha256_hex;
use crate::error::ServerResult;
use crate::store::Tx;

/// Decision recorded in the trail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditDecision {
    /// Request accepted and persisted.
    Accepted,
    /// Request denied (auth, replay, policy, fence).
    Denied,
    /// Observed fact (claim, lease, wake).
    Observed,
}

impl AuditDecision {
    /// Persisted value; the canonical vocabulary is `allowed`/`denied`/`observed`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Accepted => "allowed",
            Self::Denied => "denied",
            Self::Observed => "observed",
        }
    }
}

/// Audit entry supplied by the services.
#[derive(Debug, Clone)]
pub struct AuditEntry<'a> {
    /// Workspace owning the fact.
    pub workspace_id: &'a str,
    /// Principal that acted (`hook:...`, `token:...`, `system:...`, `human:...`).
    pub actor: &'a str,
    /// Stable action (`webhook.accepted`, `queue.claim`, ...).
    pub action: &'a str,
    /// Decision.
    pub decision: AuditDecision,
    /// Kind of the affected object.
    pub object_kind: &'a str,
    /// Id of the affected object.
    pub object_id: &'a str,
    /// Closed reason code, when present.
    pub reason_code: Option<&'a str>,
    /// Metadata without sensitive content.
    pub detail: &'a serde_json::Value,
    /// Instant of the fact.
    pub occurred_at_ms: i64,
}

/// Appends a canonical audit row and returns its event id.
pub(crate) fn append(tx: &Tx<'_>, entry: AuditEntry<'_>) -> ServerResult<String> {
    let event_id = ulid::Ulid::new().to_string();
    let payload = serde_json::json!({
        "workspace_id": entry.workspace_id,
        "reason_code": entry.reason_code,
        "detail": entry.detail,
    });
    let payload_json = serde_json::to_string(&payload)?;
    let payload_hash = sha256_hex(payload_json.as_bytes());
    tx.execute(
        "INSERT INTO audit_events(event_id, actor, action, resource_type, resource_id,
             decision, policy_version, payload_json, payload_hash, correlation_id,
             occurred_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, ?7, ?8, NULL, ?9)",
        rusqlite::params![
            event_id,
            entry.actor,
            entry.action,
            entry.object_kind,
            entry.object_id,
            entry.decision.as_str(),
            payload_json,
            payload_hash,
            entry.occurred_at_ms,
        ],
    )?;
    Ok(event_id)
}

/// Returns `true` when every audit row matches the digest of its payload.
///
/// Domain rows written by `sheeps-store` use the same digest, so the check
/// covers the whole canonical trail, not only the edge rows.
pub(crate) fn intact(connection: &Connection) -> ServerResult<bool> {
    let anchor = connection
        .query_row(
            "SELECT event_count, head_hash FROM legacy_audit_anchor WHERE singleton = 1",
            [],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()?;
    if let Some((anchored_count, anchored_head)) = anchor {
        let mut previous = "0".repeat(64);
        let mut expected_seq = 1_i64;
        let mut statement = connection.prepare(
            "SELECT legacy_seq, legacy_id, occurred_at_ms, legacy_workspace_id,
                    actor, action, legacy_decision, resource_type, legacy_object_id,
                    legacy_reason_code, legacy_detail_json, legacy_prev_hash, legacy_hash
             FROM audit_events WHERE legacy_seq IS NOT NULL ORDER BY legacy_seq",
        )?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let seq: i64 = row.get(0)?;
            let event_id: String = row.get(1)?;
            let occurred: i64 = row.get(2)?;
            let workspace: String = row.get(3)?;
            let actor: String = row.get(4)?;
            let action: String = row.get(5)?;
            let decision: String = row.get(6)?;
            let kind: String = row.get(7)?;
            let object_id: String = row.get(8)?;
            let reason: Option<String> = row.get(9)?;
            let detail: String = row.get(10)?;
            let stored_previous: String = row.get(11)?;
            let stored_hash: String = row.get(12)?;
            let canonical = format!(
                "{previous}\n{event_id}\n{occurred}\n{workspace}\n{actor}\n{action}\n{decision}\n{kind}\n{object_id}\n{}\n{detail}",
                reason.as_deref().unwrap_or("")
            );
            if seq != expected_seq
                || stored_previous != previous
                || sha256_hex(canonical.as_bytes()) != stored_hash
            {
                return Ok(false);
            }
            previous = stored_hash;
            expected_seq += 1;
        }
        if expected_seq - 1 != anchored_count || previous != anchored_head {
            return Ok(false);
        }
    } else {
        let legacy_rows: i64 = connection.query_row(
            "SELECT COUNT(*) FROM audit_events WHERE legacy_seq IS NOT NULL",
            [],
            |row| row.get(0),
        )?;
        if legacy_rows != 0 {
            return Ok(false);
        }
    }
    let mut statement = connection
        .prepare("SELECT payload_json, payload_hash FROM audit_events ORDER BY seq ASC")?;
    let rows = statement.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    for row in rows {
        let (payload_json, payload_hash) = row?;
        if sha256_hex(payload_json.as_bytes()) != payload_hash {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::open_store;

    fn entry<'a>(detail: &'a serde_json::Value) -> AuditEntry<'a> {
        AuditEntry {
            workspace_id: "ws",
            actor: "system:autonomy",
            action: "queue.claim",
            decision: AuditDecision::Observed,
            object_kind: "work_item",
            object_id: "wi_1",
            reason_code: None,
            detail,
            occurred_at_ms: 10,
        }
    }

    #[test]
    fn append_writes_a_canonical_row() {
        let mut store = open_store();
        let detail = serde_json::json!({"attempt": 1});
        let tx = store.transaction().unwrap();
        append(&tx, entry(&detail)).unwrap();
        tx.commit().unwrap();
        assert_eq!(store.count(crate::store::Table::Audit).unwrap(), 1);
        let decision: String = store
            .connection()
            .query_row("SELECT decision FROM audit_events", [], |row| row.get(0))
            .unwrap();
        assert_eq!(decision, "observed");
        assert!(store.audit_intact().unwrap());
    }

    #[test]
    fn rows_cannot_be_updated_or_deleted() {
        let mut store = open_store();
        let detail = serde_json::json!({});
        let tx = store.transaction().unwrap();
        append(&tx, entry(&detail)).unwrap();
        tx.commit().unwrap();
        assert!(
            store
                .connection()
                .execute("UPDATE audit_events SET actor = 'x'", [])
                .is_err()
        );
        assert!(
            store
                .connection()
                .execute("DELETE FROM audit_events", [])
                .is_err()
        );
    }

    #[test]
    fn edited_payload_is_detected() {
        let mut store = open_store();
        let detail = serde_json::json!({"attempt": 1});
        let tx = store.transaction().unwrap();
        append(&tx, entry(&detail)).unwrap();
        tx.commit().unwrap();
        // Simulate an out-of-band edit: the append-only trigger is removed
        // only in this test to prove that the digest check catches it.
        store
            .connection()
            .execute("DROP TRIGGER audit_events_no_update", [])
            .unwrap();
        store
            .connection()
            .execute(
                "UPDATE audit_events SET payload_json = '{\"attempt\":2}'",
                [],
            )
            .unwrap();
        assert!(!store.audit_intact().unwrap());
    }
}
