//! Audit events for `browser.*`.
//!
//! Events carry ids, classes, origins, and digests; never page text, cookies,
//! credentials, artifact bytes, or raw adapter messages.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use sheeps_core::hash::ContentHash;
use sheeps_core::ids::{BotId, RunId};
use sheeps_core::time::Timestamp;
use sheeps_store::{SetSetting, Store};

use crate::class::{ApprovalClass, BrowserTool};
use crate::error::{BrowserError, BrowserResult};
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

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredAuditEvent {
    call_id: String,
    occurred_at_ms: u64,
    tool: String,
    class: String,
    decision: String,
    bot_id: String,
    run_id: String,
    workspace_id: String,
    profile_id: Option<String>,
    tab_handle: Option<String>,
    origin_digest: Option<String>,
    page_digest: Option<String>,
    op_hash: Option<String>,
    action: Option<String>,
    error_code: Option<String>,
    bytes_out: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct AuditHead {
    seq: u64,
    head_hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ChainedAuditEntry {
    seq: u64,
    prev_hash: String,
    entry_hash: String,
    event: StoredAuditEvent,
}

fn encode_decision(decision: AuditDecision) -> &'static str {
    match decision {
        AuditDecision::Pending => "pending",
        AuditDecision::Allowed => "allowed",
        AuditDecision::Notified => "notified",
        AuditDecision::Approved => "approved",
        AuditDecision::NeedsApproval => "needs_approval",
        AuditDecision::Denied => "denied",
        AuditDecision::Unknown => "unknown",
    }
}

fn decode_decision(raw: &str) -> BrowserResult<AuditDecision> {
    match raw {
        "pending" => Ok(AuditDecision::Pending),
        "allowed" => Ok(AuditDecision::Allowed),
        "notified" => Ok(AuditDecision::Notified),
        "approved" => Ok(AuditDecision::Approved),
        "needs_approval" => Ok(AuditDecision::NeedsApproval),
        "denied" => Ok(AuditDecision::Denied),
        "unknown" => Ok(AuditDecision::Unknown),
        _ => Err(BrowserError::Unavailable("audit_decode")),
    }
}

fn decode_class(raw: &str) -> BrowserResult<ApprovalClass> {
    match raw {
        "a0" => Ok(ApprovalClass::A0),
        "a1" => Ok(ApprovalClass::A1),
        "a2" => Ok(ApprovalClass::A2),
        "a3" => Ok(ApprovalClass::A3),
        _ => Err(BrowserError::Unavailable("audit_decode")),
    }
}

fn encode_event(event: &AuditEvent) -> StoredAuditEvent {
    StoredAuditEvent {
        call_id: event.call_id.clone(),
        occurred_at_ms: event.occurred_at.as_millis(),
        tool: event.tool.as_str().to_owned(),
        class: event.class.as_str().to_owned(),
        decision: encode_decision(event.decision).to_owned(),
        bot_id: event.bot_id.as_ulid().to_string(),
        run_id: event.run_id.as_ulid().to_string(),
        workspace_id: event.workspace_id.clone(),
        profile_id: event.profile_id.as_ref().map(|id| id.as_str().to_owned()),
        tab_handle: event
            .tab_handle
            .as_ref()
            .map(|handle| handle.as_str().to_owned()),
        origin_digest: event.origin_digest.map(|hash| hash.to_string()),
        page_digest: event.page_digest.map(|hash| hash.to_string()),
        op_hash: event.op_hash.map(|hash| hash.to_string()),
        action: event.action.clone(),
        error_code: event.error_code.map(str::to_owned),
        bytes_out: event.bytes_out,
    }
}

fn decode_event(raw: StoredAuditEvent) -> BrowserResult<AuditEvent> {
    let tool = BrowserTool::parse(&raw.tool)?;
    let class = decode_class(&raw.class)?;
    let decision = decode_decision(&raw.decision)?;
    let bot_id =
        BotId::parse(&raw.bot_id).map_err(|_| BrowserError::Unavailable("audit_decode"))?;
    let run_id =
        RunId::parse(&raw.run_id).map_err(|_| BrowserError::Unavailable("audit_decode"))?;
    let profile_id = raw
        .profile_id
        .as_deref()
        .map(ProfileId::parse)
        .transpose()?;
    let tab_handle = raw
        .tab_handle
        .as_deref()
        .map(TabHandle::parse)
        .transpose()?;
    let origin_digest = raw
        .origin_digest
        .as_deref()
        .map(|hex| {
            ContentHash::from_hex(hex).map_err(|_| BrowserError::Unavailable("audit_decode"))
        })
        .transpose()?;
    let page_digest = raw
        .page_digest
        .as_deref()
        .map(|hex| {
            ContentHash::from_hex(hex).map_err(|_| BrowserError::Unavailable("audit_decode"))
        })
        .transpose()?;
    let op_hash = raw
        .op_hash
        .as_deref()
        .map(|hex| {
            ContentHash::from_hex(hex).map_err(|_| BrowserError::Unavailable("audit_decode"))
        })
        .transpose()?;
    Ok(AuditEvent {
        call_id: raw.call_id,
        occurred_at: Timestamp::from_millis(raw.occurred_at_ms),
        tool,
        class,
        decision,
        bot_id,
        run_id,
        workspace_id: raw.workspace_id,
        profile_id,
        tab_handle,
        origin_digest,
        page_digest,
        op_hash,
        action: raw.action,
        error_code: raw.error_code.map(|_| "E_UNKNOWN_EFFECT"),
        bytes_out: raw.bytes_out,
    })
}

fn compute_entry_hash(
    seq: u64,
    prev_hash: &str,
    event: &StoredAuditEvent,
) -> BrowserResult<String> {
    let payload = serde_json::json!({
        "seq": seq,
        "prev_hash": prev_hash,
        "event": event,
    });
    let hash =
        ContentHash::compute_json(&payload).map_err(|_| BrowserError::Unavailable("audit_hash"))?;
    Ok(hash.to_string())
}

/// Durable, hash-chained `AuditSink` backed by `sheeps_store::Store`.
///
/// Persists every `AuditEvent` in a SHA-256 hash chain and maintains a durable
/// index of unfinalized `Pending` intents so crash recovery can finalize them as
/// `Unknown` across restarts.
pub struct StoreAuditSink {
    store: Arc<Mutex<Store>>,
}

impl StoreAuditSink {
    const HEAD_KEY: &'static str = "browser.audit.head";
    const PENDING_KEY: &'static str = "browser.audit.pending";

    /// Wrap the coordinator's canonical store.
    pub fn new(store: Arc<Mutex<Store>>) -> Self {
        Self { store }
    }

    fn entry_key(seq: u64) -> String {
        format!("browser.audit.entry.{seq}")
    }

    /// Verify the integrity of the persisted audit hash chain and return the
    /// number of verified entries.
    pub fn verify_chain(&self) -> BrowserResult<u64> {
        let store = self
            .store
            .lock()
            .map_err(|_| BrowserError::Unavailable("audit_storage"))?;
        let Some(head_record) = store
            .get_setting(Self::HEAD_KEY)
            .map_err(|_| BrowserError::Unavailable("audit_storage"))?
        else {
            return Ok(0);
        };
        let head: AuditHead = serde_json::from_value(head_record.value)
            .map_err(|_| BrowserError::Unavailable("audit_corrupt"))?;
        let mut expected_prev =
            ContentHash::compute_bytes(b"sheeps-browser-audit-genesis").to_string();
        for seq in 1..=head.seq {
            let record = store
                .get_setting(&Self::entry_key(seq))
                .map_err(|_| BrowserError::Unavailable("audit_storage"))?
                .ok_or(BrowserError::Unavailable("audit_corrupt"))?;
            let entry: ChainedAuditEntry = serde_json::from_value(record.value)
                .map_err(|_| BrowserError::Unavailable("audit_corrupt"))?;
            if entry.seq != seq || entry.prev_hash != expected_prev {
                return Err(BrowserError::Unavailable("audit_corrupt"));
            }
            let recomputed = compute_entry_hash(seq, &entry.prev_hash, &entry.event)?;
            if recomputed != entry.entry_hash {
                return Err(BrowserError::Unavailable("audit_corrupt"));
            }
            expected_prev = entry.entry_hash;
        }
        if expected_prev != head.head_hash {
            return Err(BrowserError::Unavailable("audit_corrupt"));
        }
        Ok(head.seq)
    }
}

impl AuditSink for StoreAuditSink {
    fn record(&mut self, event: AuditEvent) -> BrowserResult<()> {
        let mut store = self
            .store
            .lock()
            .map_err(|_| BrowserError::Unavailable("audit_storage"))?;
        let head = match store
            .get_setting(Self::HEAD_KEY)
            .map_err(|_| BrowserError::Unavailable("audit_storage"))?
        {
            Some(record) => serde_json::from_value::<AuditHead>(record.value)
                .map_err(|_| BrowserError::Unavailable("audit_corrupt"))?,
            None => AuditHead {
                seq: 0,
                head_hash: ContentHash::compute_bytes(b"sheeps-browser-audit-genesis").to_string(),
            },
        };
        let next_seq = head.seq + 1;
        let stored_event = encode_event(&event);
        let entry_hash = compute_entry_hash(next_seq, &head.head_hash, &stored_event)?;
        let entry = ChainedAuditEntry {
            seq: next_seq,
            prev_hash: head.head_hash,
            entry_hash: entry_hash.clone(),
            event: stored_event.clone(),
        };
        store
            .set_setting(SetSetting {
                key: Self::entry_key(next_seq),
                value: serde_json::to_value(&entry)
                    .map_err(|_| BrowserError::Unavailable("audit_storage"))?,
                updated_at_ms: 0,
            })
            .map_err(|_| BrowserError::Unavailable("audit_storage"))?;
        let new_head = AuditHead {
            seq: next_seq,
            head_hash: entry_hash,
        };
        store
            .set_setting(SetSetting {
                key: Self::HEAD_KEY.to_owned(),
                value: serde_json::to_value(&new_head)
                    .map_err(|_| BrowserError::Unavailable("audit_storage"))?,
                updated_at_ms: 0,
            })
            .map_err(|_| BrowserError::Unavailable("audit_storage"))?;

        let mut pending: BTreeMap<String, StoredAuditEvent> = match store
            .get_setting(Self::PENDING_KEY)
            .map_err(|_| BrowserError::Unavailable("audit_storage"))?
        {
            Some(record) => serde_json::from_value(record.value)
                .map_err(|_| BrowserError::Unavailable("audit_corrupt"))?,
            None => BTreeMap::new(),
        };
        if event.decision == AuditDecision::Pending {
            pending.insert(event.call_id.clone(), stored_event);
        } else {
            pending.remove(&event.call_id);
        }
        store
            .set_setting(SetSetting {
                key: Self::PENDING_KEY.to_owned(),
                value: serde_json::to_value(&pending)
                    .map_err(|_| BrowserError::Unavailable("audit_storage"))?,
                updated_at_ms: 0,
            })
            .map_err(|_| BrowserError::Unavailable("audit_storage"))?;
        Ok(())
    }

    fn pending_intents(&mut self) -> BrowserResult<Vec<AuditEvent>> {
        let store = self
            .store
            .lock()
            .map_err(|_| BrowserError::Unavailable("audit_storage"))?;
        let Some(record) = store
            .get_setting(Self::PENDING_KEY)
            .map_err(|_| BrowserError::Unavailable("audit_storage"))?
        else {
            return Ok(Vec::new());
        };
        let pending: BTreeMap<String, StoredAuditEvent> = serde_json::from_value(record.value)
            .map_err(|_| BrowserError::Unavailable("audit_corrupt"))?;
        pending.into_values().map(decode_event).collect()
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
