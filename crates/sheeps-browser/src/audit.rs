//! Audit events for `browser.*`.
//!
//! Events carry ids, classes, origins, and digests; never page text, cookies,
//! credentials, artifact bytes, or raw adapter messages.

use sheeps_core::hash::ContentHash;
use sheeps_core::ids::{BotId, RunId};
use sheeps_core::time::Timestamp;

use crate::class::{ApprovalClass, BrowserTool};
#[cfg(test)]
use crate::error::BrowserError;
use crate::error::BrowserResult;
use crate::profile::ProfileId;
use crate::session::TabHandle;

/// Gateway decision recorded on every call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditDecision {
    /// Durable intent written before adapter dispatch.
    Pending,
    /// Allowed without notification.
    Allowed,
    /// Allowed and notified (`a1`).
    Notified,
    /// A human approval was consumed for this call.
    Approved,
    /// Returned a gate to the caller.
    NeedsApproval,
    /// Refused before dispatch.
    Denied,
    /// The operation may have happened but could not be durably finalized.
    Unknown,
}

/// One audit record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditEvent {
    /// Opaque id shared by the `Pending` intent and its terminal event.
    pub call_id: String,
    /// Event time.
    pub occurred_at: Timestamp,
    /// Tool name.
    pub tool: BrowserTool,
    /// Effective class.
    pub class: ApprovalClass,
    /// Gateway decision.
    pub decision: AuditDecision,
    /// Bot.
    pub bot_id: BotId,
    /// Run.
    pub run_id: RunId,
    /// Workspace.
    pub workspace_id: String,
    /// Bound profile, when known.
    pub profile_id: Option<ProfileId>,
    /// Opaque tab handle, when known.
    pub tab_handle: Option<TabHandle>,
    /// Opaque HMAC of the operation origin; never contains a URL or host.
    pub origin_digest: Option<ContentHash>,
    /// Page digest at decision time.
    pub page_digest: Option<ContentHash>,
    /// HMAC of the exact operation, when an approval was consumed.
    pub op_hash: Option<ContentHash>,
    /// Effect or input action, when the tool has one.
    pub action: Option<String>,
    /// Stable error code for a denial.
    pub error_code: Option<&'static str>,
    /// Bytes returned to the caller.
    pub bytes_out: u64,
}

/// Durable audit port of the browser family. The composition root injects a
/// sink backed by the workspace hash chain; an in-memory sink is test-only.
///
/// Recording is fallible and fails the call closed: a browser effect without
/// its audit record must never be reported as a clean success. A sink that
/// buffers in memory is not a valid production implementation.
pub trait AuditSink: Send {
    /// Append one event, returning only after the record is durable. A
    /// `Pending` intent is recorded before any adapter effect and a terminal
    /// event follows it; implementations must preserve both across restart.
    fn record(&mut self, event: AuditEvent) -> BrowserResult<()>;

    /// Return durable `Pending` intents that have no terminal event with the
    /// same `call_id`. A production sink must implement this from its own
    /// durable index; the default is only for sinks that cannot recover.
    fn pending_intents(&mut self) -> BrowserResult<Vec<AuditEvent>> {
        Ok(Vec::new())
    }
}

/// Audit sink that refuses every record. Compiled only for tests: production
/// code cannot name it, so the composition root cannot fall back to it.
#[cfg(test)]
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopAudit;

#[cfg(test)]
impl AuditSink for NoopAudit {
    fn record(&mut self, _event: AuditEvent) -> BrowserResult<()> {
        Err(BrowserError::Internal("durable_audit_required"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ulid::Ulid;

    #[test]
    fn event_renders_without_content_fields() {
        let event = AuditEvent {
            call_id: "call-1".into(),
            occurred_at: Timestamp::from_millis(1),
            tool: BrowserTool::Read,
            class: ApprovalClass::A0,
            decision: AuditDecision::Allowed,
            bot_id: BotId::from_ulid(Ulid::new()),
            run_id: RunId::from_ulid(Ulid::new()),
            workspace_id: "ws".into(),
            profile_id: None,
            tab_handle: None,
            origin_digest: None,
            page_digest: Some(ContentHash::compute_bytes(b"page")),
            op_hash: None,
            action: None,
            error_code: None,
            bytes_out: 42,
        };
        let rendered = format!("{event:?}");
        assert!(!rendered.contains("example.com"));
        assert!(!rendered.contains("cookie"));
        assert!(!rendered.contains("token"));
    }
}
