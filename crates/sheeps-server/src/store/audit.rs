//! Append-only audit with hash chaining.
//!
//! Every acceptance, rejection, claim, wake and decision writes a row in the
//! same state transaction (docs/architecture/automation-server.md §12.1). The
//! row stores only metadata and digests: never a body, prompt, token or
//! secret. The chain detects edited, reordered or forged middle rows. Truncating
//! the tail without breaking the chain is only detectable against an external
//! anchor hash (see [`head_hash`]); the database alone cannot prove completeness.

use rusqlite::{Connection, OptionalExtension};

use crate::crypto::sha256_hex;
use crate::error::{ServerError, ServerResult};
use crate::store::schema::GENESIS_HASH;
use crate::store::{Tx, new_id};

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
    /// Persisted value.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Accepted => "accepted",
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

/// Row read from the trail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditRecord {
    /// Global sequence.
    pub seq: i64,
    /// Event id.
    pub event_id: String,
    /// Record hash.
    pub hash: String,
    /// Previous hash.
    pub prev_hash: String,
    /// Recorded action.
    pub action: String,
    /// Recorded decision.
    pub decision: String,
}

/// Appends a row and returns its id.
pub(crate) fn append(tx: &Tx<'_>, entry: AuditEntry<'_>) -> ServerResult<String> {
    let detail_json = serde_json::to_string(entry.detail)?;
    let previous: Option<String> = tx
        .query_row(
            "SELECT hash FROM automation_audit ORDER BY seq DESC LIMIT 1",
            [],
            |row| row.get(0),
        )
        .optional()?;
    let prev_hash = previous.unwrap_or_else(|| GENESIS_HASH.to_owned());
    let event_id = new_id("evt_");
    let hash = compute_hash(&prev_hash, &event_id, &entry, &detail_json);
    tx.execute(
        "INSERT INTO automation_audit(
            event_id, occurred_at_ms, workspace_id, actor, action, decision,
            object_kind, object_id, reason_code, detail_json, prev_hash, hash
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        rusqlite::params![
            event_id,
            entry.occurred_at_ms,
            entry.workspace_id,
            entry.actor,
            entry.action,
            entry.decision.as_str(),
            entry.object_kind,
            entry.object_id,
            entry.reason_code,
            detail_json,
            prev_hash,
            hash,
        ],
    )?;
    Ok(event_id)
}

fn compute_hash(
    prev_hash: &str,
    event_id: &str,
    entry: &AuditEntry<'_>,
    detail_json: &str,
) -> String {
    let canonical = format!(
        "{prev_hash}\n{event_id}\n{occurred}\n{workspace}\n{actor}\n{action}\n{decision}\n{kind}\n{id}\n{reason}\n{detail_json}",
        occurred = entry.occurred_at_ms,
        workspace = entry.workspace_id,
        actor = entry.actor,
        action = entry.action,
        decision = entry.decision.as_str(),
        kind = entry.object_kind,
        id = entry.object_id,
        reason = entry.reason_code.unwrap_or(""),
    );
    sha256_hex(canonical.as_bytes())
}

/// Recomputes the whole chain; `false` indicates editing, reordering or a
/// forged middle row. A truncated tail is only detectable against an external
/// anchor hash with [`chain_ok_against`].
pub(crate) fn chain_ok(connection: &Connection) -> ServerResult<bool> {
    chain_ok_against(connection, None)
}

/// Recomputes the chain and, when provided, requires its head to match the
/// externally stored anchor. This is what makes tail truncation detectable.
pub(crate) fn chain_ok_against(
    connection: &Connection,
    anchor: Option<&str>,
) -> ServerResult<bool> {
    let mut statement = connection.prepare(
        "SELECT seq, event_id, occurred_at_ms, workspace_id, actor, action,
                decision, object_kind, object_id, reason_code, detail_json,
                prev_hash, hash
         FROM automation_audit ORDER BY seq ASC",
    )?;
    let mut rows = statement.query([])?;
    let mut previous = GENESIS_HASH.to_owned();
    while let Some(row) = rows.next()? {
        let event_id: String = row.get(1)?;
        let detail_json: String = row.get(10)?;
        let prev_hash: String = row.get(11)?;
        let hash: String = row.get(12)?;
        if prev_hash != previous {
            return Ok(false);
        }
        let decision = match row.get::<_, String>(6)?.as_str() {
            "accepted" => AuditDecision::Accepted,
            "denied" => AuditDecision::Denied,
            "observed" => AuditDecision::Observed,
            _ => return Ok(false),
        };
        let workspace_id: String = row.get(3)?;
        let actor: String = row.get(4)?;
        let action: String = row.get(5)?;
        let object_kind: String = row.get(7)?;
        let object_id: String = row.get(8)?;
        let reason_code: Option<String> = row.get(9)?;
        let occurred_at_ms: i64 = row.get(2)?;
        let entry = AuditEntry {
            workspace_id: &workspace_id,
            actor: &actor,
            action: &action,
            decision,
            object_kind: &object_kind,
            object_id: &object_id,
            reason_code: reason_code.as_deref(),
            detail: &serde_json::Value::Null,
            occurred_at_ms,
        };
        if compute_hash(&previous, &event_id, &entry, &detail_json) != hash {
            return Ok(false);
        }
        previous = hash;
    }
    if anchor.is_some_and(|anchor| anchor != previous) {
        return Ok(false);
    }
    Ok(true)
}

/// Returns the current audit head hash, suitable for storing as an external
/// completeness anchor outside this database.
pub fn head_hash(connection: &Connection) -> ServerResult<String> {
    connection
        .query_row(
            "SELECT hash FROM automation_audit ORDER BY seq DESC LIMIT 1",
            [],
            |row| row.get(0),
        )
        .or_else(|error| match error {
            rusqlite::Error::QueryReturnedNoRows => Ok(GENESIS_HASH.to_owned()),
            error => Err(error),
        })
        .map_err(ServerError::from)
}

/// Latest entries, for timelines and tests.
pub fn recent(
    connection: &Connection,
    workspace_id: &str,
    limit: u32,
) -> ServerResult<Vec<AuditRecord>> {
    let mut statement = connection.prepare(
        "SELECT seq, event_id, hash, prev_hash, action, decision
         FROM automation_audit WHERE workspace_id = ?1
         ORDER BY seq DESC LIMIT ?2",
    )?;
    let rows = statement.query_map(rusqlite::params![workspace_id, i64::from(limit)], |row| {
        Ok(AuditRecord {
            seq: row.get(0)?,
            event_id: row.get(1)?,
            hash: row.get(2)?,
            prev_hash: row.get(3)?,
            action: row.get(4)?,
            decision: row.get(5)?,
        })
    })?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(ServerError::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::ServerStore;

    fn entry<'a>(
        workspace: &'a str,
        action: &'a str,
        detail: &'a serde_json::Value,
    ) -> AuditEntry<'a> {
        AuditEntry {
            workspace_id: workspace,
            actor: "system:test",
            action,
            decision: AuditDecision::Accepted,
            object_kind: "delivery",
            object_id: "dlv_1",
            reason_code: None,
            detail,
            occurred_at_ms: 1,
        }
    }

    #[test]
    fn chain_stays_valid_after_several_rows() {
        let mut store = ServerStore::open_memory().unwrap();
        let detail = serde_json::json!({"bytes": 10});
        {
            let tx = store.transaction().unwrap();
            append(&tx, entry("ws", "webhook.accepted", &detail)).unwrap();
            append(&tx, entry("ws", "queue.claim", &detail)).unwrap();
            tx.commit().unwrap();
        }
        assert!(store.audit_chain_ok().unwrap());
        assert_eq!(store.count(crate::store::Table::Audit).unwrap(), 2);
    }

    #[test]
    fn tail_truncation_requires_an_external_anchor() {
        let mut store = ServerStore::open_memory().unwrap();
        {
            let tx = store.transaction().unwrap();
            let detail = serde_json::json!({"bytes": 1});
            append(&tx, entry("ws", "first", &detail)).unwrap();
            append(&tx, entry("ws", "second", &detail)).unwrap();
            tx.commit().unwrap();
        }
        let anchor = store.audit_head_hash().unwrap();
        let connection = store.connection();
        connection
            .execute("DROP TRIGGER automation_audit_no_delete", [])
            .unwrap();
        let last: i64 = connection
            .query_row("SELECT MAX(seq) FROM automation_audit", [], |row| {
                row.get(0)
            })
            .unwrap();
        connection
            .execute("DELETE FROM automation_audit WHERE seq = ?1", [last])
            .unwrap();
        assert!(store.audit_chain_ok().unwrap());
        assert!(!store.audit_chain_ok_against(&anchor).unwrap());
    }

    #[test]
    fn trigger_prevents_editing_the_trail() {
        let mut store = ServerStore::open_memory().unwrap();
        let detail = serde_json::json!({"bytes": 10});
        {
            let tx = store.transaction().unwrap();
            append(&tx, entry("ws", "webhook.accepted", &detail)).unwrap();
            tx.commit().unwrap();
        }
        let error = store
            .transaction()
            .unwrap()
            .execute("UPDATE automation_audit SET actor = 'x'", [])
            .unwrap_err();
        assert!(error.to_string().contains("append-only"));
        assert!(store.audit_chain_ok().unwrap());
    }

    #[test]
    fn recent_reader_respects_the_workspace() {
        let mut store = ServerStore::open_memory().unwrap();
        let detail = serde_json::json!({"bytes": 10});
        {
            let tx = store.transaction().unwrap();
            append(&tx, entry("ws-a", "webhook.accepted", &detail)).unwrap();
            append(&tx, entry("ws-b", "webhook.accepted", &detail)).unwrap();
            tx.commit().unwrap();
        }
        let rows = recent(&store.transaction().unwrap(), "ws-a", 10).unwrap();
        assert_eq!(rows.len(), 1);
    }
}
