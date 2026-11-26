//! Content-free audit events for `search.*` and `web.*`.

#[cfg(test)]
use std::sync::Arc;

use async_trait::async_trait;
use serde::Serialize;
use sheeps_core::hash::ContentHash;
use sheeps_core::ids::{BotId, RunId};
use sheeps_core::time::Timestamp;

use crate::authorization::SearchRegion;
use crate::class::{ApprovalClass, Family};
use crate::error::ToolResult;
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
