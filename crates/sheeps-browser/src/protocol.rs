//! Typed `browser.*` requests and outcomes.
//!
//! These types are the bot-facing contract. They contain opaque handles,
//! artifact ids, and exact approvals; never a real tab id, a token, a profile
//! path, or a raw Browse primitive.

use serde_json::{Value, json};
use sheeps_core::hash::ContentHash;

use crate::adapter::{ActAction, ScreenshotFormat, SensitiveString, WaitCondition};
use crate::artifact::{ArtifactMetadata, ArtifactReceipt};
use crate::authorization::{ApprovalProof, ApprovalRequest, ApprovalSummary};
use crate::class::BrowserTool;
use crate::error::{BrowserError, BrowserResult};
use crate::origin::Origin;
use crate::profile::ProfileId;
use crate::session::TabHandle;
use crate::text::{OpaqueText, Provenance};

/// Hard caps on bot-supplied request fields. A value above a cap is refused,
/// never silently truncated, so what is approved is what runs.
pub mod caps {
    /// Longest URL.
    pub const URL: usize = 2_048;
    /// Longest element reference or selector.
    pub const REFERENCE: usize = 256;
    /// Longest role, accessible name, query, or key name.
    pub const LABEL: usize = 256;
    /// Longest typed value.
    pub const VALUE: usize = 8 * 1024;
    /// Longest handoff reason shown to a human.
    pub const REASON: usize = 512;
    /// Longest tab group name.
    pub const GROUP: usize = 64;
    /// Longest wait, in milliseconds.
    pub const WAIT_MS: u64 = 60_000;
    /// Longest handoff, in milliseconds.
    pub const HANDOFF_MS: u64 = 600_000;
    /// Longest capture or recording, in milliseconds.
    pub const CAPTURE_MS: u64 = 300_000;
    /// Largest scroll delta in either axis.
    pub const SCROLL: i32 = 100_000;
    /// Most outline items per snapshot.
    pub const ITEMS: u16 = 500;
}

/// Common request metadata.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RequestMeta {
    /// Caller key for an idempotent read/open.
    pub idempotency_key: Option<String>,
    /// Exact human approval, present only on the retry that follows a gate.
    pub approval: Option<ApprovalProof>,
}

impl RequestMeta {
    /// Empty metadata.
    pub fn new() -> Self {
        Self::default()
    }

    /// Attach an idempotency key.
    pub fn with_key(mut self, key: impl Into<String>) -> Self {
        self.idempotency_key = Some(key.into());
        self
    }

    /// Attach an approval proof.
    pub fn with_approval(mut self, approval: ApprovalProof) -> Self {
        self.approval = Some(approval);
        self
    }
}

/// Request for `browser.status`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StatusRequest {
    /// Common metadata.
    pub meta: RequestMeta,
}

/// Request for `browser.open`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRequest {
    /// Absolute page URL.
    pub url: String,
    /// Refuse write actions in the new tab.
    pub read_only: bool,
    /// Optional tab group; defaults to the run group.
    pub group: Option<String>,
    /// Optional profile hint, resolved against the grant.
    pub profile_id: Option<ProfileId>,
    /// Common metadata.
    pub meta: RequestMeta,
}

/// Request for `browser.read`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadRequest {
    /// Tab handle.
    pub handle: TabHandle,
    /// Common metadata.
    pub meta: RequestMeta,
}

/// Request for `browser.find`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FindRequest {
    /// Tab handle.
    pub handle: TabHandle,
    /// Optional text to locate in the outline.
    pub query: Option<String>,
    /// Outline item budget.
    pub max_items: u16,
    /// Common metadata.
    pub meta: RequestMeta,
}

/// Request for `browser.screenshot`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenshotRequest {
    /// Tab handle.
    pub handle: TabHandle,
    /// Gateway artifact id.
    pub artifact_id: String,
    /// Encoding.
    pub format: ScreenshotFormat,
    /// Full-page capture; viewport is the default.
    pub full_page: bool,
    /// Common metadata.
    pub meta: RequestMeta,
}

/// Request for `browser.wait`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitRequest {
    /// Tab handle.
    pub handle: TabHandle,
    /// Condition.
    pub condition: WaitCondition,
    /// Timeout in milliseconds.
    pub timeout_ms: u64,
    /// Common metadata.
    pub meta: RequestMeta,
}

/// Request for `browser.scroll`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScrollRequest {
    /// Tab handle.
    pub handle: TabHandle,
    /// Horizontal delta.
    pub delta_x: i32,
    /// Vertical delta.
    pub delta_y: i32,
    /// Common metadata.
    pub meta: RequestMeta,
}

/// Request for `browser.hover`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HoverRequest {
    /// Tab handle.
    pub handle: TabHandle,
    /// Browse ref or selector.
    pub reference: String,
    /// Common metadata.
    pub meta: RequestMeta,
}

/// Request for `browser.act`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActRequest {
    /// Tab handle.
    pub handle: TabHandle,
    /// Kind of input action.
    pub action: ActAction,
    /// Browse ref or selector.
    pub reference: String,
    /// Accessible role, when known.
    pub role: Option<String>,
    /// Accessible name, when known.
    pub name: Option<String>,
    /// Value for fill/type/select/drag; redacted in debug output.
    pub value: Option<SensitiveString>,
    /// Key for press.
    pub key: Option<String>,
    /// Digest the caller saw; the action conflicts if the page changed.
    pub page_digest: ContentHash,
    /// Common metadata.
    pub meta: RequestMeta,
}

impl ActRequest {
    /// Whether a typed value looks like a password or a one-time code.
    ///
    /// The gateway never asks a human to route a credential through the bot:
    /// a login, 2FA, or OTP belongs in `browser.handoff`, where the operator
    /// types it into their own browser.
    fn looks_like_credential(&self) -> bool {
        if !matches!(self.action, ActAction::Fill | ActAction::Type) {
            return false;
        }
        let hint = format!(
            "{} {} {}",
            self.reference,
            self.role.as_deref().unwrap_or_default(),
            self.name.as_deref().unwrap_or_default()
        )
        .to_ascii_lowercase();
        const CREDENTIAL_HINTS: [&str; 10] = [
            "password",
            "passwd",
            "pwd",
            "otp",
            "one-time",
            "one_time",
            "2fa",
            "totp",
            "verification code",
            "security code",
        ];
        if CREDENTIAL_HINTS.iter().any(|token| hint.contains(token)) {
            return true;
        }
        self.value.as_ref().is_some_and(|value| {
            let raw = value.expose();
            (6..=8).contains(&raw.len()) && raw.bytes().all(|byte| byte.is_ascii_digit())
        })
    }
}

/// Request for `browser.upload`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadRequest {
    /// Tab handle.
    pub handle: TabHandle,
    /// File input ref.
    pub reference: String,
    /// Gateway artifact id.
    pub artifact_id: String,
    /// Common metadata.
    pub meta: RequestMeta,
}

/// Request for `browser.handoff`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandoffRequest {
    /// Tab handle.
    pub handle: TabHandle,
    /// Short reason shown to the human.
    pub reason: String,
    /// Timeout in milliseconds.
    pub timeout_ms: u64,
    /// Common metadata.
    pub meta: RequestMeta,
}

/// Request for `browser.capture_network`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureNetworkRequest {
    /// Tab handle.
    pub handle: TabHandle,
    /// Capture window in milliseconds.
    pub duration_ms: u64,
    /// Common metadata.
    pub meta: RequestMeta,
}

/// Request for `browser.capture_console`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureConsoleRequest {
    /// Tab handle.
    pub handle: TabHandle,
    /// Common metadata.
    pub meta: RequestMeta,
}

/// Request for `browser.record`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordRequest {
    /// Tab handle.
    pub handle: TabHandle,
    /// Gateway artifact id.
    pub artifact_id: String,
    /// Duration in milliseconds.
    pub duration_ms: u64,
    /// Common metadata.
    pub meta: RequestMeta,
}

/// Request for `browser.tabs.close`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabsCloseRequest {
    /// Tab handle.
    pub handle: TabHandle,
    /// Common metadata.
    pub meta: RequestMeta,
}

/// Request for `browser.profile.bind`.
///
/// The bot names an offered profile by id. Class, kind, ownership, encryption,
/// and browser id come from the binding the operator registered, never from
/// the request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileBindRequest {
    /// Profile the operator offered to this bot.
    pub profile_id: ProfileId,
    /// Common metadata.
    pub meta: RequestMeta,
}

/// Typed request for one `browser.*` tool.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrowserRequest {
    /// Health and tabs.
    Status(StatusRequest),
    /// Open a tab.
    Open(OpenRequest),
    /// Read text.
    Read(ReadRequest),
    /// Read the outline.
    Find(FindRequest),
    /// Capture an artifact.
    Screenshot(ScreenshotRequest),
    /// Wait.
    Wait(WaitRequest),
    /// Scroll.
    Scroll(ScrollRequest),
    /// Hover.
    Hover(HoverRequest),
    /// Input action.
    Act(ActRequest),
    /// Upload.
    Upload(UploadRequest),
    /// Handoff.
    Handoff(HandoffRequest),
    /// Network capture.
    CaptureNetwork(CaptureNetworkRequest),
    /// Console capture.
    CaptureConsole(CaptureConsoleRequest),
    /// Recording.
    Record(RecordRequest),
    /// Close.
    TabsClose(TabsCloseRequest),
    /// Bind a profile.
    ProfileBind(ProfileBindRequest),
}

impl BrowserRequest {
    /// Tool represented by this request.
    pub fn tool(&self) -> BrowserTool {
        match self {
            Self::Status(_) => BrowserTool::Status,
            Self::Open(_) => BrowserTool::Open,
            Self::Read(_) => BrowserTool::Read,
            Self::Find(_) => BrowserTool::Find,
            Self::Screenshot(_) => BrowserTool::Screenshot,
            Self::Wait(_) => BrowserTool::Wait,
            Self::Scroll(_) => BrowserTool::Scroll,
            Self::Hover(_) => BrowserTool::Hover,
            Self::Act(_) => BrowserTool::Act,
            Self::Upload(_) => BrowserTool::Upload,
            Self::Handoff(_) => BrowserTool::Handoff,
            Self::CaptureNetwork(_) => BrowserTool::CaptureNetwork,
            Self::CaptureConsole(_) => BrowserTool::CaptureConsole,
            Self::Record(_) => BrowserTool::Record,
            Self::TabsClose(_) => BrowserTool::TabsClose,
            Self::ProfileBind(_) => BrowserTool::ProfileBind,
        }
    }

    /// Common metadata, cloned so the caller can inspect it.
    pub fn meta(&self) -> RequestMeta {
        match self {
            Self::Status(request) => request.meta.clone(),
            Self::Open(request) => request.meta.clone(),
            Self::Read(request) => request.meta.clone(),
            Self::Find(request) => request.meta.clone(),
            Self::Screenshot(request) => request.meta.clone(),
            Self::Wait(request) => request.meta.clone(),
            Self::Scroll(request) => request.meta.clone(),
            Self::Hover(request) => request.meta.clone(),
            Self::Act(request) => request.meta.clone(),
            Self::Upload(request) => request.meta.clone(),
            Self::Handoff(request) => request.meta.clone(),
            Self::CaptureNetwork(request) => request.meta.clone(),
            Self::CaptureConsole(request) => request.meta.clone(),
            Self::Record(request) => request.meta.clone(),
            Self::TabsClose(request) => request.meta.clone(),
            Self::ProfileBind(request) => request.meta.clone(),
        }
    }

    /// Tab handle, when the tool uses one.
    pub fn handle(&self) -> Option<&TabHandle> {
        match self {
            Self::Status(_) | Self::Open(_) | Self::ProfileBind(_) => None,
            Self::Read(request) => Some(&request.handle),
            Self::Find(request) => Some(&request.handle),
            Self::Screenshot(request) => Some(&request.handle),
            Self::Wait(request) => Some(&request.handle),
            Self::Scroll(request) => Some(&request.handle),
            Self::Hover(request) => Some(&request.handle),
            Self::Act(request) => Some(&request.handle),
            Self::Upload(request) => Some(&request.handle),
            Self::Handoff(request) => Some(&request.handle),
            Self::CaptureNetwork(request) => Some(&request.handle),
            Self::CaptureConsole(request) => Some(&request.handle),
            Self::Record(request) => Some(&request.handle),
            Self::TabsClose(request) => Some(&request.handle),
        }
    }

    /// Profile explicitly named by the caller, if any.
    pub fn profile_hint(&self) -> Option<&ProfileId> {
        match self {
            Self::Open(request) => request.profile_id.as_ref(),
            Self::ProfileBind(request) => Some(&request.profile_id),
            _ => None,
        }
    }

    /// Reject any field above its hard cap before anything runs.
    pub fn validate(&self) -> BrowserResult<()> {
        match self {
            Self::Status(_)
            | Self::Read(_)
            | Self::TabsClose(_)
            | Self::CaptureConsole(_)
            | Self::ProfileBind(_) => Ok(()),
            Self::Open(request) => {
                text("url", &request.url, caps::URL)?;
                if let Some(group) = &request.group {
                    text("group", group, caps::GROUP)?;
                    if !group.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.')
                    }) {
                        return Err(BrowserError::InvalidRequest("group"));
                    }
                }
                Ok(())
            }
            Self::Find(request) => {
                if let Some(query) = &request.query {
                    text("query", query, caps::LABEL)?;
                }
                if request.max_items == 0 || request.max_items > caps::ITEMS {
                    return Err(BrowserError::InvalidRequest("max_items"));
                }
                Ok(())
            }
            Self::Screenshot(_) => Ok(()),
            Self::Wait(request) => {
                if request.timeout_ms == 0 || request.timeout_ms > caps::WAIT_MS {
                    return Err(BrowserError::InvalidRequest("timeout_ms"));
                }
                match &request.condition {
                    WaitCondition::Text(value)
                    | WaitCondition::UrlContains(value)
                    | WaitCondition::Selector(value) => text("condition", value, caps::LABEL),
                    WaitCondition::Load => Ok(()),
                }
            }
            Self::Scroll(request) => {
                if request.delta_x.unsigned_abs() > caps::SCROLL as u32
                    || request.delta_y.unsigned_abs() > caps::SCROLL as u32
                {
                    return Err(BrowserError::InvalidRequest("scroll"));
                }
                Ok(())
            }
            Self::Hover(request) => text("reference", &request.reference, caps::REFERENCE),
            Self::Act(request) => {
                text("reference", &request.reference, caps::REFERENCE)?;
                if let Some(role) = &request.role {
                    text("role", role, caps::LABEL)?;
                }
                if let Some(name) = &request.name {
                    text("name", name, caps::LABEL)?;
                }
                if let Some(key) = &request.key {
                    text("key", key, caps::LABEL)?;
                }
                if let Some(value) = &request.value {
                    if value.expose().len() > caps::VALUE {
                        return Err(BrowserError::InvalidRequest("value"));
                    }
                }
                if request.looks_like_credential() {
                    return Err(BrowserError::CredentialInPayload);
                }
                Ok(())
            }
            Self::Upload(request) => text("reference", &request.reference, caps::REFERENCE),
            Self::Handoff(request) => {
                text("reason", &request.reason, caps::REASON)?;
                if request.timeout_ms == 0 || request.timeout_ms > caps::HANDOFF_MS {
                    return Err(BrowserError::InvalidRequest("timeout_ms"));
                }
                Ok(())
            }
            Self::CaptureNetwork(request) => duration(request.duration_ms),
            Self::Record(request) => duration(request.duration_ms),
        }
    }

    /// Structured, canonical description of exactly what will run.
    ///
    /// Every field is its own JSON member, so no delimiter in a value can
    /// make two different operations hash alike. Typed values appear only as
    /// digests. `sealed` carries the content hash and size of an upload.
    pub(crate) fn operation_spec(&self, artifact: Option<&ArtifactMetadata>) -> Value {
        match self {
            Self::Status(_) => json!({ "op": "status" }),
            Self::Open(request) => json!({
                "op": "open",
                "url": request.url,
                "read_only": request.read_only,
                "group": request.group,
            }),
            Self::Read(_) => json!({ "op": "read" }),
            Self::Find(request) => json!({
                "op": "find",
                "query": request.query,
                "max_items": request.max_items,
            }),
            Self::Screenshot(request) => json!({
                "op": "screenshot",
                "artifact_id": request.artifact_id,
                "format": request.format.as_str(),
                "full_page": request.full_page,
            }),
            Self::Wait(request) => json!({
                "op": "wait",
                "condition": wait_value(&request.condition),
                "timeout_ms": request.timeout_ms,
            }),
            Self::Scroll(request) => json!({
                "op": "scroll",
                "delta_x": request.delta_x,
                "delta_y": request.delta_y,
            }),
            Self::Hover(request) => json!({ "op": "hover", "reference": request.reference }),
            Self::Act(request) => json!({
                "op": "act",
                "action": request.action.as_str(),
                "reference": request.reference,
                "role": request.role,
                "name": request.name,
                "value_digest": request.value.as_ref().map(|value| value.digest().to_string()),
                "key": request.key,
                "page_digest": request.page_digest.to_string(),
            }),
            Self::Upload(request) => json!({
                "op": "upload",
                "reference": request.reference,
                "artifact_id": request.artifact_id,
                "content_hash": artifact.map(|artifact| artifact.content_hash.to_string()),
                "size_bytes": artifact.map(|artifact| artifact.size_bytes),
                "classification": artifact.map(|artifact| artifact.classification.as_str()),
            }),
            Self::Handoff(request) => json!({
                "op": "handoff",
                "reason": request.reason,
                "timeout_ms": request.timeout_ms,
            }),
            Self::CaptureNetwork(request) => json!({
                "op": "capture_network",
                "duration_ms": request.duration_ms,
            }),
            Self::CaptureConsole(_) => json!({ "op": "capture_console" }),
            Self::Record(request) => json!({
                "op": "record",
                "artifact_id": request.artifact_id,
                "duration_ms": request.duration_ms,
            }),
            Self::TabsClose(_) => json!({ "op": "tabs_close" }),
            Self::ProfileBind(request) => json!({
                "op": "profile_bind",
                "profile_id": request.profile_id.as_str(),
            }),
        }
    }

    /// Sanitized text a human reads before approving.
    pub(crate) fn summary(&self, artifact: Option<&ArtifactMetadata>) -> ApprovalSummary {
        let tool = self.tool().as_str();
        match self {
            Self::Open(request) => ApprovalSummary::new(&format!("open {}", request.url))
                .detail("tool", tool)
                .detail("read_only", &request.read_only.to_string()),
            Self::Act(request) => {
                let target = request
                    .name
                    .as_deref()
                    .or(request.role.as_deref())
                    .unwrap_or(request.reference.as_str());
                let mut summary =
                    ApprovalSummary::new(&format!("{} \"{target}\"", request.action.as_str()))
                        .detail("tool", tool)
                        .detail("reference", &request.reference);
                if let Some(role) = &request.role {
                    summary = summary.detail("role", role);
                }
                if let Some(value) = &request.value {
                    // The value itself is never shown; a short digest lets a
                    // human confirm it matches what they typed elsewhere.
                    let digest = value.digest().to_string();
                    summary = summary.detail("value", &format!("sha256:{}", &digest[..12]));
                }
                summary
            }
            Self::Upload(request) => {
                let mut summary = ApprovalSummary::new(&format!(
                    "upload {} into {}",
                    request.artifact_id, request.reference
                ))
                .detail("tool", tool);
                if let Some(artifact) = artifact {
                    let digest = artifact.content_hash.to_string();
                    summary = summary
                        .detail("sha256", &digest)
                        .detail("size_bytes", &artifact.size_bytes.to_string())
                        .detail("classification", artifact.classification.as_str());
                }
                summary
            }
            Self::Handoff(request) => ApprovalSummary::new("hand the tab to a human")
                .detail("tool", tool)
                .detail("reason", &request.reason),
            Self::Record(request) => {
                ApprovalSummary::new(&format!("record {} ms", request.duration_ms))
                    .detail("tool", tool)
            }
            Self::CaptureNetwork(request) => {
                ApprovalSummary::new(&format!("capture network for {} ms", request.duration_ms))
                    .detail("tool", tool)
            }
            Self::ProfileBind(request) => {
                ApprovalSummary::new(&format!("bind profile {}", request.profile_id))
                    .detail("tool", tool)
            }
            _ => ApprovalSummary::new(tool),
        }
    }
}

fn text(field: &'static str, value: &str, max: usize) -> BrowserResult<()> {
    if value.is_empty() || value.len() > max || value.chars().any(char::is_control) {
        return Err(BrowserError::InvalidRequest(field));
    }
    Ok(())
}

fn duration(duration_ms: u64) -> BrowserResult<()> {
    if duration_ms == 0 || duration_ms > caps::CAPTURE_MS {
        return Err(BrowserError::InvalidRequest("duration_ms"));
    }
    Ok(())
}

fn wait_value(condition: &WaitCondition) -> Value {
    match condition {
        WaitCondition::Text(value) => json!({ "text": value }),
        WaitCondition::UrlContains(value) => json!({ "url_contains": value }),
        WaitCondition::Selector(value) => json!({ "selector": value }),
        WaitCondition::Load => json!({ "load": true }),
    }
}

/// Successful `browser.open`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenResult {
    /// Opaque handle for the new tab.
    pub handle: TabHandle,
    /// Current URL, opaque page data.
    pub url: OpaqueText,
    /// Current title, sanitized and opaque.
    pub title: OpaqueText,
    /// Bound profile.
    pub profile_id: ProfileId,
    /// Whether actions are refused.
    pub read_only: bool,
    /// Snapshot digest used by the next approval.
    pub page_digest: ContentHash,
    /// Challenge text, sanitized; if present, the run is `blocked_human`.
    pub challenge: Option<String>,
}

/// Snapshot outcome with provenance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotResult {
    /// Sanitized outline.
    pub outline: OpaqueText,
    /// Whether the outline was truncated.
    pub truncated: bool,
    /// Snapshot digest of the whole page, before any query filter.
    pub page_digest: ContentHash,
    /// Page URL, opaque page data.
    pub url: OpaqueText,
    /// Untrusted provenance.
    pub provenance: Provenance,
}

/// Text read outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadOutcome {
    /// Sanitized text.
    pub text: OpaqueText,
    /// Whether the text was truncated.
    pub truncated: bool,
    /// Byte size.
    pub bytes: u64,
    /// Live snapshot digest of the page the text came from.
    pub page_digest: ContentHash,
    /// Untrusted provenance.
    pub provenance: Provenance,
}

/// Wait outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitOutcome {
    /// Whether the condition matched.
    pub matched: bool,
    /// Page URL, opaque page data.
    pub url: OpaqueText,
    /// Snapshot digest after the wait.
    pub page_digest: ContentHash,
}

/// Input action outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionOutcome {
    /// Short action name.
    pub action: String,
    /// Page URL, opaque page data.
    pub url: OpaqueText,
    /// Snapshot digest after the action.
    pub page_digest: ContentHash,
}

/// Whether a handoff is still waiting for a human.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandoffState {
    /// A human has not decided yet; call `browser.handoff` again to poll.
    Pending,
    /// The human continued and the tab is running again.
    Continued,
}

/// Handoff result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandoffReport {
    /// Pending or continued.
    pub state: HandoffState,
    /// Snapshot digest after the human continued.
    pub page_digest: Option<ContentHash>,
}

/// Capture outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureOutcome {
    /// Sanitized text.
    pub text: OpaqueText,
    /// Byte size.
    pub bytes: u64,
    /// Whether the capture was truncated.
    pub truncated: bool,
    /// Fields redacted by Browse.
    pub redactions: Vec<String>,
    /// Origin of the tab.
    pub origin: Option<Origin>,
    /// Live snapshot digest after the capture.
    pub page_digest: ContentHash,
}

/// Health report for `browser.status`. It never names a browser id and never
/// carries Browse's free-form operator guidance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusReport {
    /// Browse version, sanitized.
    pub version: String,
    /// Whether the relay reports a connected browser.
    pub connected: bool,
    /// How many browsers are connected.
    pub connected_browsers: usize,
    /// Extension protocol, when reported.
    pub extension_protocol: Option<String>,
}

/// Result of one gateway call. No adapter type appears here.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolOutcome {
    /// Health snapshot.
    Status(StatusReport),
    /// New tab.
    Opened(OpenResult),
    /// Snapshot.
    Snapshot(SnapshotResult),
    /// Text.
    Text(ReadOutcome),
    /// Artifact receipt.
    Screenshot(ArtifactReceipt),
    /// Wait.
    Wait(WaitOutcome),
    /// Action.
    Action(ActionOutcome),
    /// Tab closed.
    Closed(TabHandle),
    /// Human handoff pending or completed.
    Handoff(HandoffReport),
    /// Capture.
    Capture(CaptureOutcome),
    /// Recording receipt.
    Recording(ArtifactReceipt),
    /// Profile bound.
    ProfileBound(ProfileId),
    /// Human decision required. This is an outcome, not an error: the request
    /// carries the exact approval the coordinator must have a human decide.
    NeedsApproval(ApprovalRequest),
}

impl ToolOutcome {
    pub(crate) fn bytes_out(&self) -> u64 {
        match self {
            Self::Text(outcome) => outcome.bytes,
            Self::Snapshot(outcome) => outcome.outline.len() as u64,
            Self::Screenshot(receipt) | Self::Recording(receipt) => receipt.size_bytes,
            Self::Capture(outcome) => outcome.bytes,
            _ => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::DataClass;

    fn act(reference: &str, name: Option<&str>, value: Option<&str>) -> BrowserRequest {
        BrowserRequest::Act(ActRequest {
            handle: TabHandle::from_u128(1),
            action: ActAction::Fill,
            reference: reference.into(),
            role: None,
            name: name.map(str::to_owned),
            value: value.map(SensitiveString::new),
            key: None,
            page_digest: ContentHash::compute_bytes(b"page"),
            meta: RequestMeta::new(),
        })
    }

    fn hash(request: &BrowserRequest) -> ContentHash {
        ContentHash::compute_json(&request.operation_spec(None)).unwrap()
    }

    #[test]
    fn delimiters_in_values_cannot_make_two_operations_collide() {
        // With `a:b:c`-style concatenation these two collapse to one string.
        let left = act("e1:Send", Some("x"), None);
        let right = act("e1", Some("Send:x"), None);
        assert_ne!(hash(&left), hash(&right));
        let left = act("a", Some("b"), Some("c:d"));
        let right = act("a", Some("b:c"), Some("d"));
        assert_ne!(hash(&left), hash(&right));
    }

    #[test]
    fn spec_never_contains_the_typed_value() {
        let request = act("e1", None, Some("hunter2"));
        let rendered = request.operation_spec(None).to_string();
        assert!(!rendered.contains("hunter2"));
        let summary = format!("{:?}", request.summary(None));
        assert!(!summary.contains("hunter2"));
        assert!(summary.contains("sha256:"));
    }

    #[test]
    fn upload_spec_binds_the_content_hash_and_size() {
        let request = BrowserRequest::Upload(UploadRequest {
            handle: TabHandle::from_u128(1),
            reference: "input".into(),
            artifact_id: "doc".into(),
            meta: RequestMeta::new(),
        });
        let sealed = |bytes: &[u8]| ArtifactMetadata {
            content_hash: ContentHash::compute_bytes(bytes),
            size_bytes: bytes.len() as u64,
            classification: DataClass::Public,
        };
        let first =
            ContentHash::compute_json(&request.operation_spec(Some(&sealed(b"one")))).unwrap();
        let second =
            ContentHash::compute_json(&request.operation_spec(Some(&sealed(b"two")))).unwrap();
        assert_ne!(first, second);
        let summary = request.summary(Some(&sealed(b"one")));
        assert!(summary.details.iter().any(|(label, _)| label == "sha256"));
        assert!(
            summary
                .details
                .iter()
                .any(|(label, _)| label == "size_bytes")
        );
    }

    #[test]
    fn summary_is_sanitized_and_readable() {
        let request = act("e1", Some("Send\u{1b}[31m invoice\u{202e}"), None);
        let summary = request.summary(None);
        assert_eq!(summary.headline, "fill \"Send invoice\"");
    }

    #[test]
    fn hard_caps_are_refused_not_truncated() {
        let long = "x".repeat(caps::REFERENCE + 1);
        assert_eq!(
            act(&long, None, None).validate(),
            Err(BrowserError::InvalidRequest("reference"))
        );
        let big = "v".repeat(caps::VALUE + 1);
        assert_eq!(
            act("e1", None, Some(&big)).validate(),
            Err(BrowserError::InvalidRequest("value"))
        );
        let wait = |timeout_ms| {
            BrowserRequest::Wait(WaitRequest {
                handle: TabHandle::from_u128(1),
                condition: WaitCondition::Load,
                timeout_ms,
                meta: RequestMeta::new(),
            })
        };
        assert!(wait(caps::WAIT_MS).validate().is_ok());
        assert!(wait(caps::WAIT_MS + 1).validate().is_err());
        assert!(wait(0).validate().is_err());
        let scroll = BrowserRequest::Scroll(ScrollRequest {
            handle: TabHandle::from_u128(1),
            delta_x: caps::SCROLL + 1,
            delta_y: 0,
            meta: RequestMeta::new(),
        });
        assert!(scroll.validate().is_err());
        let handoff = |timeout_ms, reason: &str| {
            BrowserRequest::Handoff(HandoffRequest {
                handle: TabHandle::from_u128(1),
                reason: reason.into(),
                timeout_ms,
                meta: RequestMeta::new(),
            })
        };
        assert!(handoff(caps::HANDOFF_MS, "login").validate().is_ok());
        assert!(handoff(caps::HANDOFF_MS + 1, "login").validate().is_err());
        assert!(handoff(1_000, "bad\u{7}reason").validate().is_err());
    }

    #[test]
    fn credentials_are_refused_in_fill_and_type() {
        assert_eq!(
            act("#password", None, Some("hunter2")).validate(),
            Err(BrowserError::CredentialInPayload)
        );
        assert_eq!(
            act("#otp", None, Some("123456")).validate(),
            Err(BrowserError::CredentialInPayload)
        );
        assert_eq!(
            act("e1", None, Some("654321")).validate(),
            Err(BrowserError::CredentialInPayload)
        );
        assert!(
            act("#email", Some("Email"), Some("a@example.com"))
                .validate()
                .is_ok()
        );
    }

    #[test]
    fn control_characters_are_refused_in_every_text_field() {
        assert!(text("field", "ok", 8).is_ok());
        assert!(text("field", "a\nb", 8).is_err());
        assert!(text("field", "", 8).is_err());
    }
}
