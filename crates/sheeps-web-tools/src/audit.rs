//! Content-free audit events for `search.*` and `web.*`.
//!
//! Production composes [`SqliteAuditSink`] (hash-chained, append-only) and
//! [`SqlitePendingStore`] (durable intents). In-memory SQLite handles exist for
//! tests only. A pending intent that survives a restart is reconciled into a
//! final `E_INTERRUPTED` event by [`PendingLedger::recover`].

#[cfg(test)]
use std::sync::Arc;
use std::sync::Mutex;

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

/// Audit provider label. Providers are a closed set: reload refuses any other
/// text, so a tampered row cannot smuggle an unknown provider into the trail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Provider(pub &'static str);

impl<'de> Deserialize<'de> for Provider {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        match String::deserialize(deserializer)?.as_str() {
            "exa" => Ok(Self("exa")),
            "firecrawl-local" => Ok(Self("firecrawl-local")),
            _ => Err(serde::de::Error::custom("unknown audit provider")),
        }
    }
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

/// Durable backing store for unresolved pending effects.
pub trait PendingStore: Send {
    /// Persist one pending effect together with its intent event.
    fn put(&mut self, key: &str, event: &AuditEvent, now: Timestamp) -> ToolResult<()>;
    /// Remove a reconciled effect.
    fn remove(&mut self, key: &str) -> ToolResult<()>;
    /// Every unresolved effect, oldest first.
    fn all(&self) -> ToolResult<Vec<PendingRecord>>;
}

/// SQLite-backed pending-effect store. Production uses a file; `in_memory`
/// exists only for tests.
pub struct SqlitePendingStore {
    connection: rusqlite::Connection,
}

impl SqlitePendingStore {
    /// Open or create a persistent ledger.
    pub fn open(path: impl AsRef<std::path::Path>) -> ToolResult<Self> {
        let connection = rusqlite::Connection::open(path).map_err(|_| ToolError::Audit)?;
        Self::from_connection(connection)
    }

    /// In-memory ledger for tests only; nothing survives the process.
    pub fn in_memory() -> ToolResult<Self> {
        let connection = rusqlite::Connection::open_in_memory().map_err(|_| ToolError::Audit)?;
        Self::from_connection(connection)
    }

    fn from_connection(connection: rusqlite::Connection) -> ToolResult<Self> {
        connection
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS pending_effects (
                    effect_key TEXT PRIMARY KEY,
                    begun_at INTEGER NOT NULL,
                    event_json TEXT NOT NULL
                );",
            )
            .map_err(|_| ToolError::Audit)?;
        Ok(Self { connection })
    }
}

impl PendingStore for SqlitePendingStore {
    fn put(&mut self, key: &str, event: &AuditEvent, now: Timestamp) -> ToolResult<()> {
        let event_json = serde_json::to_string(event).map_err(|_| ToolError::Audit)?;
        self.connection
            .execute(
                "INSERT OR REPLACE INTO pending_effects (effect_key, begun_at, event_json)
                 VALUES (?1, ?2, ?3)",
                rusqlite::params![key, now.as_millis() as i64, event_json],
            )
            .map_err(|_| ToolError::Audit)?;
        Ok(())
    }

    fn remove(&mut self, key: &str) -> ToolResult<()> {
        self.connection
            .execute(
                "DELETE FROM pending_effects WHERE effect_key = ?1",
                rusqlite::params![key],
            )
            .map_err(|_| ToolError::Audit)?;
        Ok(())
    }

    fn all(&self) -> ToolResult<Vec<PendingRecord>> {
        let mut statement = self
            .connection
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
}

/// Registry of effects whose `Pending` intent was durably recorded but has not
/// yet been reconciled by a final event.
pub struct PendingLedger {
    store: Box<dyn PendingStore>,
}

impl std::fmt::Debug for PendingLedger {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PendingLedger")
            .finish_non_exhaustive()
    }
}

impl PendingLedger {
    /// Use an operator-provided durable store.
    pub fn with_store(store: Box<dyn PendingStore>) -> Self {
        Self { store }
    }

    /// Register a durable pending effect.
    pub fn begin(&mut self, key: &str, event: &AuditEvent, now: Timestamp) -> ToolResult<()> {
        self.store.put(key, event, now)
    }

    /// Reconcile a pending effect with its final event.
    pub fn reconcile(&mut self, key: &str) -> ToolResult<()> {
        self.store.remove(key)
    }

    /// Number of effects still awaiting reconciliation.
    pub fn open_count(&self) -> ToolResult<usize> {
        Ok(self.store.all()?.len())
    }

    /// Close every intent left open by a previous process. Each one becomes a
    /// final `Denied` event with [`INTERRUPTED_CODE`], so a crash never leaves
    /// an effect unaccounted for. The event is written before the intent is
    /// removed; a crash in between records the interruption again on the next
    /// reopen (at-least-once, never silent loss).
    pub async fn recover(&mut self, audit: &dyn AuditSink, now: Timestamp) -> ToolResult<usize> {
        let open = self.store.all()?;
        for record in &open {
            let mut interrupted = record.event.clone();
            interrupted.occurred_at = now;
            interrupted.decision = AuditDecision::Denied;
            interrupted.error_code = Some(INTERRUPTED_CODE.to_owned());
            interrupted.result_bytes = 0;
            audit.record(interrupted).await?;
            self.store.remove(&record.key)?;
        }
        Ok(open.len())
    }
}

/// Durable audit destination. Production writes the workspace chain.
#[async_trait]
pub trait AuditSink: Send + Sync {
    /// Append one event. Failure is surfaced to the coordinator.
    async fn record(&self, event: AuditEvent) -> ToolResult<()>;
}

/// Genesis value for the first row's `prev_hash`.
const AUDIT_GENESIS: &str = "sheeps-web-tools/audit/v1";

fn chain_hash(prev: &str, body: &str) -> String {
    ContentHash::compute_bytes(format!("{prev}\n{body}").as_bytes()).to_string()
}

/// Durable, append-only audit log in SQLite. Each row commits to the previous
/// row's hash, so an edited, deleted, or reordered row fails `verify_chain`.
pub struct SqliteAuditSink {
    connection: Mutex<rusqlite::Connection>,
}

impl SqliteAuditSink {
    /// Open or create the audit database.
    pub fn open(path: impl AsRef<std::path::Path>) -> ToolResult<Self> {
        let connection = rusqlite::Connection::open(path).map_err(|_| ToolError::Audit)?;
        Self::from_connection(connection)
    }

    /// In-memory audit log for tests only.
    pub fn in_memory() -> ToolResult<Self> {
        let connection = rusqlite::Connection::open_in_memory().map_err(|_| ToolError::Audit)?;
        Self::from_connection(connection)
    }

    fn from_connection(connection: rusqlite::Connection) -> ToolResult<Self> {
        connection
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS audit_events (
                    seq INTEGER PRIMARY KEY AUTOINCREMENT,
                    body TEXT NOT NULL,
                    prev_hash TEXT NOT NULL,
                    hash TEXT NOT NULL
                );",
            )
            .map_err(|_| ToolError::Audit)?;
        Ok(Self {
            connection: Mutex::new(connection),
        })
    }

    fn locked(&self) -> ToolResult<std::sync::MutexGuard<'_, rusqlite::Connection>> {
        self.connection.lock().map_err(|_| ToolError::Audit)
    }

    /// Re-hash every row in order and return how many events the chain holds.
    /// Any edited, deleted, or reordered row fails with `E_AUDIT`.
    pub fn verify_chain(&self) -> ToolResult<usize> {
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
        Ok(count)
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
}

#[async_trait]
impl AuditSink for SqliteAuditSink {
    async fn record(&self, event: AuditEvent) -> ToolResult<()> {
        let body = serde_json::to_string(&event).map_err(|_| ToolError::Audit)?;
        let connection = self.locked()?;
        let previous: Option<String> = connection
            .query_row(
                "SELECT hash FROM audit_events ORDER BY seq DESC LIMIT 1",
                [],
                |row| row.get(0),
            )
            .optional()
            .map_err(|_| ToolError::Audit)?;
        let prev = previous.unwrap_or_else(|| AUDIT_GENESIS.to_owned());
        let hash = chain_hash(&prev, &body);
        connection
            .execute(
                "INSERT INTO audit_events (body, prev_hash, hash) VALUES (?1, ?2, ?3)",
                rusqlite::params![body, prev, hash],
            )
            .map_err(|_| ToolError::Audit)?;
        Ok(())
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
            provider: Some(Provider("exa")),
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
        let path = directory.path().join("pending.sqlite3");
        {
            let mut ledger =
                PendingLedger::with_store(Box::new(SqlitePendingStore::open(&path).unwrap()));
            ledger
                .begin(
                    "pend_1",
                    &sample_event(AuditDecision::Pending, 10),
                    Timestamp::from_millis(10),
                )
                .unwrap();
            assert_eq!(ledger.open_count().unwrap(), 1);
        }
        let mut ledger =
            PendingLedger::with_store(Box::new(SqlitePendingStore::open(&path).unwrap()));
        assert_eq!(ledger.open_count().unwrap(), 1);
        ledger.reconcile("pend_1").unwrap();
        assert_eq!(ledger.open_count().unwrap(), 0);
    }

    #[test]
    fn pending_effects_are_reconciled_idempotently() {
        let mut ledger =
            PendingLedger::with_store(Box::new(SqlitePendingStore::in_memory().unwrap()));
        let event = sample_event(AuditDecision::Pending, 10);
        ledger
            .begin("pend_1", &event, Timestamp::from_millis(10))
            .unwrap();
        ledger
            .begin("pend_2", &event, Timestamp::from_millis(10))
            .unwrap();
        assert_eq!(ledger.open_count().unwrap(), 2);
        ledger.reconcile("pend_1").unwrap();
        ledger.reconcile("pend_1").unwrap();
        assert_eq!(ledger.open_count().unwrap(), 1);
    }

    #[tokio::test]
    async fn reopen_reconciles_orphaned_intents_as_interrupted() {
        let directory = tempfile::tempdir().unwrap();
        let pending_path = directory.path().join("pending.sqlite3");
        let audit_path = directory.path().join("audit.sqlite3");
        {
            // Simulated crash: the intent is durable, no final event follows.
            let store = SqlitePendingStore::open(&pending_path).unwrap();
            let mut ledger = PendingLedger::with_store(Box::new(store));
            ledger
                .begin(
                    "pend_1",
                    &sample_event(AuditDecision::Pending, 10),
                    Timestamp::from_millis(10),
                )
                .unwrap();
        }
        let audit = SqliteAuditSink::open(&audit_path).unwrap();
        let mut ledger =
            PendingLedger::with_store(Box::new(SqlitePendingStore::open(&pending_path).unwrap()));
        let recovered = ledger
            .recover(&audit, Timestamp::from_millis(99))
            .await
            .unwrap();
        assert_eq!(recovered, 1);
        assert_eq!(ledger.open_count().unwrap(), 0);
        let events = audit.events().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].decision, AuditDecision::Denied);
        assert_eq!(events[0].error_code.as_deref(), Some(INTERRUPTED_CODE));
        assert_eq!(events[0].occurred_at, Timestamp::from_millis(99));
        assert_eq!(audit.verify_chain().unwrap(), 1);
    }

    #[tokio::test]
    async fn sqlite_audit_chain_survives_reopen_and_detects_tampering() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("audit.sqlite3");
        {
            let audit = SqliteAuditSink::open(&path).unwrap();
            audit
                .record(sample_event(AuditDecision::Pending, 1))
                .await
                .unwrap();
            audit
                .record(sample_event(AuditDecision::Allowed, 2))
                .await
                .unwrap();
        }
        let audit = SqliteAuditSink::open(&path).unwrap();
        assert_eq!(audit.verify_chain().unwrap(), 2);
        audit
            .connection
            .lock()
            .unwrap()
            .execute("UPDATE audit_events SET body = '{}' WHERE seq = 1", [])
            .unwrap();
        assert_eq!(audit.verify_chain().unwrap_err(), ToolError::Audit);
    }

    #[test]
    fn unknown_provider_is_refused_on_reload() {
        let mut event = sample_event(AuditDecision::Allowed, 1);
        let json = serde_json::to_string(&event)
            .unwrap()
            .replace("\"exa\"", "\"attacker\"");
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
