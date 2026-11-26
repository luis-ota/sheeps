//! Content-free audit events and the single transactional ledger for
//! `search.*` and `web.*`.
//!
//! Production composes [`SqliteAuditLedger`]: one SQLite database holds both
//! the hash-chained audit log and the pending-effect intents. A `Pending` event
//! and its intent, or a final event and its intent removal, commit in the same
//! transaction. In-memory handles exist for tests only.
//!
//! Triggers make the log append-only inside the database, and
//! [`SqliteAuditLedger::head_hash`] can be stored as an external completeness
//! anchor. Like the canonical server chain, the database alone cannot prove
//! that its tail was not truncated; compare the anchor with
//! [`SqliteAuditLedger::verify_chain_against`].

#[cfg(test)]
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};

use async_trait::async_trait;
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use sheeps_core::hash::ContentHash;
use sheeps_core::ids::{BotId, RunId};
use sheeps_core::time::Timestamp;

use crate::authorization::SearchRegion;
use crate::class::{ApprovalClass, Family};
use crate::error::{ToolError, ToolResult};
use crate::protocol::CostSource;

/// Error code recorded when a pending intent is found open after a restart.
pub const INTERRUPTED_CODE: &str = "E_INTERRUPTED";

/// Gateway decision recorded for every invocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AuditDecision {
    /// Effect recorded before dispatch; reconciled by a final event.
    Pending,
    /// Allowed without notification.
    Allowed,
    /// Allowed and notified (`a1`).
    Notified,
    /// A human approval was consumed.
    Approved,
    /// Returned a gate to the coordinator.
    NeedsApproval,
    /// Refused before provider dispatch.
    Denied,
}

/// Search cache layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CacheLayer {
    /// Process-local LRU.
    L1,
    /// Workspace-scoped persistent cache.
    L2,
    /// Expired L2 entry served after provider failure.
    L3,
}

/// One audit record. It has no query text, page body, highlight, header, or key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditEvent {
    /// Event time.
    pub occurred_at: Timestamp,
    /// Tool name.
    pub tool: String,
    /// Family.
    pub family: Family,
    /// Effective class.
    pub class: ApprovalClass,
    /// Decision.
    pub decision: AuditDecision,
    /// Stable denial or failure code.
    pub error_code: Option<String>,
    /// Bot.
    pub bot_id: BotId,
    /// Run.
    pub run_id: RunId,
    /// Workspace.
    pub workspace_id: String,
    /// Provider, when one was configured.
    pub provider: Option<Provider>,
    /// Search region.
    pub region: Option<SearchRegion>,
    /// Query digest, never query text.
    pub query_hash: Option<ContentHash>,
    /// Normalized query length in Unicode characters.
    pub query_length: Option<u32>,
    /// DLP categories detected; never matched values.
    pub query_redactions: Vec<String>,
    /// Canonical URL digests.
    pub url_digests: Vec<ContentHash>,
    /// Canonical origins.
    pub origins: Vec<String>,
    /// Provider request id.
    pub request_id: Option<String>,
    /// Estimated cost in micro-dollars.
    pub cost_estimated_usd_micros: u64,
    /// Settled cost in micro-dollars.
    pub cost_actual_usd_micros: u64,
    /// Cost source.
    pub cost_source: CostSource,
    /// Cache layer used.
    pub cache_hit: Option<CacheLayer>,
    /// Whether stale cache was served.
    pub stale: bool,
    /// Whether search degraded to `lite`.
    pub degraded: bool,
    /// Pages requested.
    pub pages_requested: u32,
    /// Pages completed.
    pub pages_done: u32,
    /// Opaque gateway job handle.
    pub job_handle: Option<String>,
    /// Artifact id, when content was stored.
    pub artifact_id: Option<String>,
    /// Bytes returned to the caller.
    pub result_bytes: u64,
    /// Digest of the verified web-cell egress proof, when one was required.
    pub egress_proof_digest: Option<ContentHash>,
    /// Digest of the consumed human approval proof, when a gate was cleared.
    pub approval_proof_digest: Option<ContentHash>,
    /// Digest of the exact tool input that produced the effect.
    pub input_digest: Option<ContentHash>,
    /// Idempotency key for an `a1` or `a3` notification.
    pub notification_key: Option<String>,
    /// Policy version.
    pub policy_version: u64,
    /// Grant version.
    pub grant_version: u64,
}

/// Closed provider set. Any other label is refused on reload, so a tampered
/// row cannot smuggle an unknown provider into the trail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Provider {
    /// Exa `search.*`.
    Exa,
    /// Firecrawl Local `web.*`.
    FirecrawlLocal,
}

/// One unreconciled effect: its key, when its intent began, and the intent event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingRecord {
    /// Opaque effect key, a ULID persisted with the intent.
    pub key: String,
    /// When the intent was recorded.
    pub begun_at: Timestamp,
    /// The `Pending` event recorded before dispatch.
    pub event: AuditEvent,
}

/// Single transactional boundary between content-free audit events and the
/// pending-effect intents that reconcile them. Combining these in one store is
/// what prevents an orphan `Pending` event or a duplicated final event.
pub trait AuditLedger: Send + Sync {
    /// Append an event with no associated effect intent.
    fn record(&self, event: AuditEvent) -> ToolResult<()>;
    /// Atomically append a `Pending` event and persist its effect intent.
    fn begin(&self, key: &str, event: &AuditEvent, now: Timestamp) -> ToolResult<()>;
    /// Atomically append a final event and remove its effect intent.
    fn finish(&self, key: &str, event: &AuditEvent) -> ToolResult<()>;
    /// Close intents left open by a previous process, once per process.
    /// Returns how many were interrupted. The recovery flag lives in the ledger.
    fn recover(&self, now: Timestamp) -> ToolResult<usize>;
    /// Require another recovery pass after a failed final event left an intent
    /// open in this process. The flag stays inside the ledger.
    fn invalidate_recovery(&self);
}

/// The pending-intent half of the durable ledger.
///
/// It must be served by the same store as the audit chain: a `Pending` event
/// and its intent, or a final event and the intent removal, commit in one
/// transaction. A composition that supplied two independent stores would break
/// that guarantee, so production injects one durable ledger behind both roles.
/// This trait is implemented by the composition wrapper, not by the raw
/// [`SqliteAuditLedger`], to keep the existing `AuditLedger` method calls
/// unambiguous.
pub trait PendingStore: Send + Sync {
    /// Atomically append a `Pending` event and persist its effect intent.
    fn begin(&self, key: &str, event: &AuditEvent, now: Timestamp) -> ToolResult<()>;
    /// Atomically append a final event and remove its effect intent.
    fn finish(&self, key: &str, event: &AuditEvent) -> ToolResult<()>;
    /// Close intents left open by a previous process, once per process.
    fn recover(&self, now: Timestamp) -> ToolResult<usize>;
    /// Require another recovery pass after a failed final event.
    fn invalidate_recovery(&self);
}

/// Simpler write-only sink still used by in-process test recorders.
#[async_trait]
pub trait AuditSink: Send + Sync {
    /// Append one event. Failure is surfaced to the coordinator.
    async fn record(&self, event: AuditEvent) -> ToolResult<()>;
}

/// Genesis value for the first row's `prev_hash`: SHA-256 of the schema label,
/// so it satisfies the same 64-lowercase-hex CHECK as every stored hash.
const AUDIT_GENESIS: &str = "4e375a7459a46eb4b16b2db03178ad98399d2729e036284e43d512b81ef5568b";

fn chain_hash(prev: &str, body: &str) -> String {
    ContentHash::compute_bytes(format!("{prev}\n{body}").as_bytes()).to_string()
}

const AUDIT_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS audit_events (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    body TEXT NOT NULL CHECK(json_valid(body)),
    prev_hash TEXT NOT NULL
        CHECK(length(prev_hash) = 64 AND prev_hash NOT GLOB '*[^0-9a-f]*'),
    hash TEXT NOT NULL UNIQUE
        CHECK(length(hash) = 64 AND hash NOT GLOB '*[^0-9a-f]*')
);
CREATE TABLE IF NOT EXISTS pending_effects (
    effect_key TEXT PRIMARY KEY,
    begun_at INTEGER NOT NULL,
    event_json TEXT NOT NULL CHECK(json_valid(event_json))
);
CREATE TRIGGER IF NOT EXISTS web_tools_audit_no_update
BEFORE UPDATE ON audit_events
BEGIN SELECT RAISE(ABORT, 'audit_events is append-only'); END;
CREATE TRIGGER IF NOT EXISTS web_tools_audit_no_delete
BEFORE DELETE ON audit_events
BEGIN SELECT RAISE(ABORT, 'audit_events is append-only'); END;
";

/// One SQLite database holding the append-only audit chain and its pending
/// intents. Every event/intent pair is committed in one transaction.
pub struct SqliteAuditLedger {
    connection: Mutex<rusqlite::Connection>,
    recovered: AtomicBool,
}

impl SqliteAuditLedger {
    /// Open or create the persistent ledger.
    pub fn open(path: impl AsRef<std::path::Path>) -> ToolResult<Self> {
        let connection = rusqlite::Connection::open(path).map_err(|_| ToolError::Audit)?;
        Self::from_connection(connection)
    }

    /// In-memory ledger for tests only.
    pub fn in_memory() -> ToolResult<Self> {
        let connection = rusqlite::Connection::open_in_memory().map_err(|_| ToolError::Audit)?;
        Self::from_connection(connection)
    }

    fn from_connection(connection: rusqlite::Connection) -> ToolResult<Self> {
        connection
            .execute_batch(AUDIT_SCHEMA)
            .map_err(|_| ToolError::Audit)?;
        Ok(Self {
            connection: Mutex::new(connection),
            recovered: AtomicBool::new(false),
        })
    }

    fn locked(&self) -> ToolResult<MutexGuard<'_, rusqlite::Connection>> {
        self.connection.lock().map_err(|_| ToolError::Audit)
    }

    /// Append one event inside an open transaction and return its chain hash.
    fn append(tx: &rusqlite::Transaction<'_>, event: &AuditEvent) -> ToolResult<String> {
        let body = serde_json::to_string(event).map_err(|_| ToolError::Audit)?;
        let previous: Option<String> = tx
            .query_row(
                "SELECT hash FROM audit_events ORDER BY seq DESC LIMIT 1",
                [],
                |row| row.get(0),
            )
            .optional()
            .map_err(|_| ToolError::Audit)?;
        let prev = previous.unwrap_or_else(|| AUDIT_GENESIS.to_owned());
        let hash = chain_hash(&prev, &body);
        tx.execute(
            "INSERT INTO audit_events (body, prev_hash, hash) VALUES (?1, ?2, ?3)",
            rusqlite::params![body, prev, hash],
        )
        .map_err(|_| ToolError::Audit)?;
        Ok(hash)
    }

    /// Current audit head, for storage as an external completeness anchor.
    pub fn head_hash(&self) -> ToolResult<String> {
        let connection = self.locked()?;
        connection
            .query_row(
                "SELECT hash FROM audit_events ORDER BY seq DESC LIMIT 1",
                [],
                |row| row.get(0),
            )
            .optional()
            .map_err(|_| ToolError::Audit)
            .map(|hash| hash.unwrap_or_else(|| AUDIT_GENESIS.to_owned()))
    }

    /// Re-hash every row in order, returning the event count. Editing,
    /// reordering, or forging a row fails with `E_AUDIT`. This check alone
    /// cannot detect deletion of the tail; use an external anchor for that.
    pub fn verify_chain(&self) -> ToolResult<usize> {
        Ok(self.verify_chain_inner()?.0)
    }

    /// Same as [`Self::verify_chain`], but also requires the computed head to
    /// match an anchor stored outside this database. This detects a truncated
    /// tail, which is invisible to the chain alone.
    pub fn verify_chain_against(&self, anchor: &str) -> ToolResult<usize> {
        let (count, head) = self.verify_chain_inner()?;
        if head != anchor {
            return Err(ToolError::Audit);
        }
        Ok(count)
    }

    fn verify_chain_inner(&self) -> ToolResult<(usize, String)> {
        let connection = self.locked()?;
        let mut statement = connection
            .prepare("SELECT body, prev_hash, hash FROM audit_events ORDER BY seq")
            .map_err(|_| ToolError::Audit)?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .map_err(|_| ToolError::Audit)?;
        let mut expected_prev = AUDIT_GENESIS.to_owned();
        let mut count = 0_usize;
        for row in rows {
            let (body, prev, hash) = row.map_err(|_| ToolError::Audit)?;
            if prev != expected_prev || chain_hash(&prev, &body) != hash {
                return Err(ToolError::Audit);
            }
            expected_prev = hash;
            count += 1;
        }
        Ok((count, expected_prev))
    }

    /// Every recorded event in append order.
    pub fn events(&self) -> ToolResult<Vec<AuditEvent>> {
        let connection = self.locked()?;
        let mut statement = connection
            .prepare("SELECT body FROM audit_events ORDER BY seq")
            .map_err(|_| ToolError::Audit)?;
        let rows = statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|_| ToolError::Audit)?;
        rows.map(|row| {
            let body = row.map_err(|_| ToolError::Audit)?;
            serde_json::from_str(&body).map_err(|_| ToolError::Audit)
        })
        .collect()
    }

    /// Every unresolved effect, oldest first.
    pub fn open_pending(&self) -> ToolResult<Vec<PendingRecord>> {
        let connection = self.locked()?;
        let mut statement = connection
            .prepare(
                "SELECT effect_key, begun_at, event_json FROM pending_effects
                 ORDER BY begun_at, effect_key",
            )
            .map_err(|_| ToolError::Audit)?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .map_err(|_| ToolError::Audit)?;
        rows.map(|row| {
            let (key, begun, event_json) = row.map_err(|_| ToolError::Audit)?;
            let event = serde_json::from_str(&event_json).map_err(|_| ToolError::Audit)?;
            Ok(PendingRecord {
                key,
                begun_at: Timestamp::from_millis(begun.max(0) as u64),
                event,
            })
        })
        .collect()
    }

    /// Number of effects still awaiting reconciliation.
    pub fn open_count(&self) -> ToolResult<usize> {
        Ok(self.open_pending()?.len())
    }
}

impl AuditLedger for SqliteAuditLedger {
    fn record(&self, event: AuditEvent) -> ToolResult<()> {
        let mut connection = self.locked()?;
        let tx = connection.transaction().map_err(|_| ToolError::Audit)?;
        Self::append(&tx, &event)?;
        tx.commit().map_err(|_| ToolError::Audit)
    }

    fn begin(&self, key: &str, event: &AuditEvent, now: Timestamp) -> ToolResult<()> {
        let event_json = serde_json::to_string(event).map_err(|_| ToolError::Audit)?;
        let mut connection = self.locked()?;
        let tx = connection.transaction().map_err(|_| ToolError::Audit)?;
        tx.execute(
            "INSERT OR REPLACE INTO pending_effects (effect_key, begun_at, event_json)
             VALUES (?1, ?2, ?3)",
            rusqlite::params![key, now.as_millis() as i64, event_json],
        )
        .map_err(|_| ToolError::Audit)?;
        Self::append(&tx, event)?;
        tx.commit().map_err(|_| ToolError::Audit)
    }

    fn finish(&self, key: &str, event: &AuditEvent) -> ToolResult<()> {
        let mut connection = self.locked()?;
        let tx = connection.transaction().map_err(|_| ToolError::Audit)?;
        Self::append(&tx, event)?;
        tx.execute(
            "DELETE FROM pending_effects WHERE effect_key = ?1",
            rusqlite::params![key],
        )
        .map_err(|_| ToolError::Audit)?;
        tx.commit().map_err(|_| ToolError::Audit)
    }

    fn recover(&self, now: Timestamp) -> ToolResult<usize> {
        if self.recovered.load(Ordering::SeqCst) {
            return Ok(0);
        }
        let mut connection = self.locked()?;
        let tx = connection.transaction().map_err(|_| ToolError::Audit)?;
        let mut statement = tx
            .prepare(
                "SELECT effect_key, event_json FROM pending_effects
                 ORDER BY begun_at, effect_key",
            )
            .map_err(|_| ToolError::Audit)?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|_| ToolError::Audit)?;
        let mut open = Vec::new();
        for row in rows {
            open.push(row.map_err(|_| ToolError::Audit)?);
        }
        drop(statement);
        for (key, event_json) in &open {
            let mut event: AuditEvent =
                serde_json::from_str(event_json).map_err(|_| ToolError::Audit)?;
            event.occurred_at = now;
            event.decision = AuditDecision::Denied;
            event.error_code = Some(INTERRUPTED_CODE.to_owned());
            event.result_bytes = 0;
            Self::append(&tx, &event)?;
            tx.execute(
                "DELETE FROM pending_effects WHERE effect_key = ?1",
                rusqlite::params![key],
            )
            .map_err(|_| ToolError::Audit)?;
        }
        tx.commit().map_err(|_| ToolError::Audit)?;
        self.recovered.store(true, Ordering::SeqCst);
        Ok(open.len())
    }

    fn invalidate_recovery(&self) {
        self.recovered.store(false, Ordering::SeqCst);
    }
}

/// Recording sink used only by tests.
#[cfg(test)]
#[derive(Debug, Default)]
pub struct RecordingAudit {
    pub(crate) events: Arc<tokio::sync::Mutex<Vec<AuditEvent>>>,
    pub(crate) fail: std::sync::atomic::AtomicBool,
}

#[cfg(test)]
impl RecordingAudit {
    /// Return a shared handle to recorded events.
    pub fn events(&self) -> Arc<tokio::sync::Mutex<Vec<AuditEvent>>> {
        Arc::clone(&self.events)
    }

    /// Make subsequent writes fail.
    pub fn fail_writes(&self) {
        self.fail.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

#[cfg(test)]
#[async_trait]
impl AuditSink for RecordingAudit {
    async fn record(&self, event: AuditEvent) -> ToolResult<()> {
        if self.fail.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(crate::error::ToolError::Audit);
        }
        self.events.lock().await.push(event);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ulid::Ulid;

    fn sample_event(decision: AuditDecision, at: u64) -> AuditEvent {
        AuditEvent {
            occurred_at: Timestamp::from_millis(at),
            tool: "search.query".into(),
            family: Family::Search,
            class: ApprovalClass::A0,
            decision,
            error_code: None,
            bot_id: BotId::from_ulid(Ulid::new()),
            run_id: RunId::from_ulid(Ulid::new()),
            workspace_id: "workspace".into(),
            provider: Some(Provider::Exa),
            region: Some(SearchRegion::Us),
            query_hash: Some(ContentHash::compute_bytes(b"query")),
            query_length: Some(5),
            query_redactions: vec!["secret".into()],
            url_digests: vec![],
            origins: vec![],
            request_id: Some("request".into()),
            cost_estimated_usd_micros: 7_000,
            cost_actual_usd_micros: 7_000,
            cost_source: CostSource::Provider,
            cache_hit: None,
            stale: false,
            degraded: false,
            pages_requested: 0,
            pages_done: 0,
            job_handle: None,
            artifact_id: None,
            result_bytes: 42,
            egress_proof_digest: None,
            approval_proof_digest: None,
            input_digest: None,
            notification_key: None,
            policy_version: 1,
            grant_version: 1,
        }
    }

    #[test]
    fn sqlite_pending_ledger_survives_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("ledger.sqlite3");
        {
            let ledger = SqliteAuditLedger::open(&path).unwrap();
            ledger
                .begin(
                    "pend_1",
                    &sample_event(AuditDecision::Pending, 10),
                    Timestamp::from_millis(10),
                )
                .unwrap();
            assert_eq!(ledger.open_count().unwrap(), 1);
        }
        let ledger = SqliteAuditLedger::open(&path).unwrap();
        assert_eq!(ledger.open_count().unwrap(), 1);
        ledger
            .finish("pend_1", &sample_event(AuditDecision::Allowed, 20))
            .unwrap();
        assert_eq!(ledger.open_count().unwrap(), 0);
        assert_eq!(ledger.verify_chain().unwrap(), 2);
    }

    #[test]
    fn pending_effects_are_reconciled_idempotently() {
        let ledger = SqliteAuditLedger::in_memory().unwrap();
        let event = sample_event(AuditDecision::Pending, 10);
        ledger
            .begin("pend_1", &event, Timestamp::from_millis(10))
            .unwrap();
        ledger
            .begin("pend_2", &event, Timestamp::from_millis(10))
            .unwrap();
        assert_eq!(ledger.open_count().unwrap(), 2);
        ledger
            .finish("pend_1", &sample_event(AuditDecision::Allowed, 20))
            .unwrap();
        assert_eq!(ledger.open_count().unwrap(), 1);
    }

    #[test]
    fn pending_and_final_events_commit_with_their_intents() {
        let ledger = SqliteAuditLedger::in_memory().unwrap();
        ledger
            .begin(
                "pend_1",
                &sample_event(AuditDecision::Pending, 10),
                Timestamp::from_millis(10),
            )
            .unwrap();
        assert_eq!(ledger.open_count().unwrap(), 1);
        assert_eq!(ledger.verify_chain().unwrap(), 1);
        ledger
            .finish("pend_1", &sample_event(AuditDecision::Allowed, 20))
            .unwrap();
        assert_eq!(ledger.open_count().unwrap(), 0);
        assert_eq!(ledger.verify_chain().unwrap(), 2);
    }

    #[test]
    fn reopen_reconciles_orphaned_intents_as_interrupted() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("ledger.sqlite3");
        {
            let ledger = SqliteAuditLedger::open(&path).unwrap();
            ledger
                .begin(
                    "pend_1",
                    &sample_event(AuditDecision::Pending, 10),
                    Timestamp::from_millis(10),
                )
                .unwrap();
        }
        let ledger = SqliteAuditLedger::open(&path).unwrap();
        let interrupted = ledger.recover(Timestamp::from_millis(99)).unwrap();
        assert_eq!(interrupted, 1);
        assert_eq!(ledger.recover(Timestamp::from_millis(100)).unwrap(), 0);
        assert_eq!(ledger.open_count().unwrap(), 0);
        let events = ledger.events().unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[1].decision, AuditDecision::Denied);
        assert_eq!(events[1].error_code.as_deref(), Some(INTERRUPTED_CODE));
        assert_eq!(events[1].occurred_at, Timestamp::from_millis(99));
    }

    #[test]
    fn chain_detects_edits_and_tail_truncation_only_with_an_anchor() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("ledger.sqlite3");
        {
            let ledger = SqliteAuditLedger::open(&path).unwrap();
            ledger
                .record(sample_event(AuditDecision::Pending, 1))
                .unwrap();
            ledger
                .record(sample_event(AuditDecision::Allowed, 2))
                .unwrap();
        }
        let ledger = SqliteAuditLedger::open(&path).unwrap();
        assert_eq!(ledger.verify_chain().unwrap(), 2);
        let anchor = ledger.head_hash().unwrap();
        assert!(ledger.verify_chain_against(&anchor).is_ok());

        // The triggers refuse in-database tampering.
        assert!(
            ledger
                .connection
                .lock()
                .unwrap()
                .execute("UPDATE audit_events SET body = '{}' WHERE seq = 1", [])
                .is_err()
        );
        assert_eq!(ledger.verify_chain().unwrap(), 2);

        // Dropping the trigger and truncating the tail is invisible to the
        // chain alone, but the external anchor catches it (server ADR parity).
        let connection = ledger.connection.lock().unwrap();
        connection
            .execute("DROP TRIGGER web_tools_audit_no_delete", [])
            .unwrap();
        connection
            .execute("DELETE FROM audit_events WHERE seq = 2", [])
            .unwrap();
        drop(connection);
        assert_eq!(ledger.verify_chain().unwrap(), 1);
        assert_eq!(
            ledger.verify_chain_against(&anchor).unwrap_err(),
            ToolError::Audit
        );
    }

    #[test]
    fn unknown_provider_is_refused_on_reload() {
        let mut event = sample_event(AuditDecision::Allowed, 1);
        let json = serde_json::to_string(&event)
            .unwrap()
            .replace("exa", "attacker");
        assert!(serde_json::from_str::<AuditEvent>(&json).is_err());
        event.provider = None;
        let json = serde_json::to_string(&event).unwrap();
        assert_eq!(
            serde_json::from_str::<AuditEvent>(&json).unwrap().provider,
            None
        );
    }

    #[tokio::test]
    async fn audit_has_no_content_fields() {
        let audit = RecordingAudit::default();
        audit
            .record(sample_event(AuditDecision::Allowed, 1))
            .await
            .unwrap();
        let event = audit.events.lock().await.remove(0);
        let rendered = format!("{event:?}");
        assert!(!rendered.contains("query text"));
        assert!(!rendered.contains("Authorization"));
        assert!(!rendered.contains("page body"));
    }
}
