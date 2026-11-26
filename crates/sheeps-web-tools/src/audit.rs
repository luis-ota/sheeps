//! Content-free audit events for `search.*` and `web.*`.

use std::collections::BTreeMap;
#[cfg(test)]
use std::sync::Arc;

use async_trait::async_trait;
use serde::Serialize;
use sheeps_core::hash::ContentHash;
use sheeps_core::ids::{BotId, RunId};
use sheeps_core::time::Timestamp;

use crate::authorization::SearchRegion;
use crate::class::{ApprovalClass, Family};
use crate::error::{ToolError, ToolResult};
use crate::protocol::CostSource;

/// Gateway decision recorded for every invocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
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
    pub provider: Option<&'static str>,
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

/// Durable backing store for unresolved pending effects.
pub trait PendingStore: Send {
    /// Persist one pending effect.
    fn put(&mut self, key: &str, now: Timestamp) -> ToolResult<()>;
    /// Remove a reconciled effect.
    fn remove(&mut self, key: &str) -> ToolResult<()>;
    /// Every unresolved effect.
    fn all(&self) -> ToolResult<Vec<(String, Timestamp)>>;
}

#[derive(Debug, Default)]
struct InMemoryPendingStore {
    open: BTreeMap<String, Timestamp>,
}

impl PendingStore for InMemoryPendingStore {
    fn put(&mut self, key: &str, now: Timestamp) -> ToolResult<()> {
        self.open.insert(key.to_owned(), now);
        Ok(())
    }

    fn remove(&mut self, key: &str) -> ToolResult<()> {
        self.open.remove(key);
        Ok(())
    }

    fn all(&self) -> ToolResult<Vec<(String, Timestamp)>> {
        Ok(self
            .open
            .iter()
            .map(|(key, begun)| (key.clone(), *begun))
            .collect())
    }
}

/// SQLite-backed store for the workspace pending-effect ledger.
pub struct SqlitePendingStore {
    connection: rusqlite::Connection,
}

impl SqlitePendingStore {
    /// Open or create a persistent ledger.
    pub fn open(path: impl AsRef<std::path::Path>) -> ToolResult<Self> {
        let connection = rusqlite::Connection::open(path).map_err(|_| ToolError::Audit)?;
        Self::from_connection(connection)
    }

    /// In-memory ledger for tests and single-run compositions.
    pub fn in_memory() -> ToolResult<Self> {
        let connection = rusqlite::Connection::open_in_memory().map_err(|_| ToolError::Audit)?;
        Self::from_connection(connection)
    }

    fn from_connection(connection: rusqlite::Connection) -> ToolResult<Self> {
        connection
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS pending_effects (
                    effect_key TEXT PRIMARY KEY,
                    begun_at INTEGER NOT NULL
                );",
            )
            .map_err(|_| ToolError::Audit)?;
        Ok(Self { connection })
    }
}

impl PendingStore for SqlitePendingStore {
    fn put(&mut self, key: &str, now: Timestamp) -> ToolResult<()> {
        self.connection
            .execute(
                "INSERT OR REPLACE INTO pending_effects (effect_key, begun_at) VALUES (?1, ?2)",
                rusqlite::params![key, now.as_millis() as i64],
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

    fn all(&self) -> ToolResult<Vec<(String, Timestamp)>> {
        let mut statement = self
            .connection
            .prepare("SELECT effect_key, begun_at FROM pending_effects")
            .map_err(|_| ToolError::Audit)?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })
            .map_err(|_| ToolError::Audit)?;
        rows.map(|row| {
            let (key, begun) = row.map_err(|_| ToolError::Audit)?;
            Ok((key, Timestamp::from_millis(begun.max(0) as u64)))
        })
        .collect()
    }
}

/// Registry of effects whose `Pending` intent was durably recorded but has not
/// yet been reconciled by a final event.
pub struct PendingLedger {
    store: Box<dyn PendingStore>,
}

impl Default for PendingLedger {
    fn default() -> Self {
        Self {
            store: Box::new(InMemoryPendingStore::default()),
        }
    }
}

impl std::fmt::Debug for PendingLedger {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PendingLedger")
            .finish_non_exhaustive()
    }
}

impl PendingLedger {
    /// Use an operator-provided durable ledger (e.g. `SqlitePendingStore`).
    pub fn with_store(store: Box<dyn PendingStore>) -> Self {
        Self { store }
    }

    /// Register a durable pending effect.
    pub fn begin(&mut self, key: String, now: Timestamp) -> ToolResult<()> {
        self.store.put(&key, now)
    }

    /// Reconcile a pending effect with its final event.
    pub fn reconcile(&mut self, key: &str) -> ToolResult<()> {
        self.store.remove(key)
    }

    /// Number of effects still awaiting reconciliation.
    pub fn open_count(&self) -> ToolResult<usize> {
        Ok(self.store.all()?.len())
    }

    /// Drop entries older than the fixed ceiling so a crashed dispatch does
    /// not block the gateway forever.
    pub fn prune(&mut self, ttl_ms: u64, now: Timestamp) -> ToolResult<usize> {
        let stale = self
            .store
            .all()?
            .into_iter()
            .filter(|(_, begun)| now.as_millis().saturating_sub(begun.as_millis()) > ttl_ms)
            .map(|(key, _)| key)
            .collect::<Vec<_>>();
        for key in &stale {
            self.store.remove(key)?;
        }
        Ok(stale.len())
    }
}

/// Durable audit destination. Production writes the workspace chain.
#[async_trait]
pub trait AuditSink: Send + Sync {
    /// Append one event. Failure is surfaced to the coordinator.
    async fn record(&self, event: AuditEvent) -> ToolResult<()>;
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

    #[test]
    fn sqlite_pending_ledger_survives_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("pending.sqlite3");
        {
            let mut ledger =
                PendingLedger::with_store(Box::new(SqlitePendingStore::open(&path).unwrap()));
            ledger
                .begin("run:1".into(), Timestamp::from_millis(10))
                .unwrap();
            assert_eq!(ledger.open_count().unwrap(), 1);
        }
        let mut ledger =
            PendingLedger::with_store(Box::new(SqlitePendingStore::open(&path).unwrap()));
        assert_eq!(ledger.open_count().unwrap(), 1);
        ledger.reconcile("run:1").unwrap();
        assert_eq!(ledger.open_count().unwrap(), 0);
    }

    #[test]
    fn pending_effects_are_reconciled_or_pruned() {
        let mut ledger = PendingLedger::default();
        ledger
            .begin("run:1".into(), Timestamp::from_millis(10))
            .unwrap();
        ledger
            .begin("run:2".into(), Timestamp::from_millis(10))
            .unwrap();
        assert_eq!(ledger.open_count().unwrap(), 2);
        ledger.reconcile("run:1").unwrap();
        ledger.reconcile("run:1").unwrap();
        assert_eq!(ledger.open_count().unwrap(), 1);
        assert_eq!(ledger.prune(5, Timestamp::from_millis(20)).unwrap(), 1);
        assert_eq!(ledger.open_count().unwrap(), 0);
    }

    #[tokio::test]
    async fn audit_has_no_content_fields() {
        let audit = RecordingAudit::default();
        let event = AuditEvent {
            occurred_at: Timestamp::from_millis(1),
            tool: "search.query".into(),
            family: Family::Search,
            class: ApprovalClass::A0,
            decision: AuditDecision::Allowed,
            error_code: None,
            bot_id: BotId::from_ulid(Ulid::new()),
            run_id: RunId::from_ulid(Ulid::new()),
            workspace_id: "workspace".into(),
            provider: Some("exa"),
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
        };
        audit.record(event).await.unwrap();
        let event = audit.events.lock().await.remove(0);
        let rendered = format!("{event:?}");
        assert!(!rendered.contains("query text"));
        assert!(!rendered.contains("Authorization"));
        assert!(!rendered.contains("page body"));
    }
}
