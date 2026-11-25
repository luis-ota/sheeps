//! Typed `browser.*` requests and outcomes.
//!
//! These types are the bot-facing contract. They contain opaque handles,
//! artifact ids, and exact approvals; never a real tab id, a token, a profile
//! path, or a raw Browse primitive.

use sheeps_core::hash::ContentHash;

use crate::adapter::{
    ActAction, BrowseStatus, HandoffOutcome, ScreenshotFormat, SensitiveString, WaitCondition,
};
use crate::artifact::ArtifactReceipt;
use crate::authorization::{ApprovalProof, ApprovalRequest};
use crate::class::BrowserTool;
use crate::origin::Origin;
use crate::profile::{ProfileBinding, ProfileId};
use crate::session::TabHandle;
use crate::text::Provenance;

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

/// Request for `browser.download`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadRequest {
    /// Tab handle.
    pub handle: TabHandle,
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
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileBindRequest {
    /// Binding approved by a human.
    pub profile: ProfileBinding,
    /// Common metadata.
    pub meta: RequestMeta,
}

/// Request for `browser.pastor_lend`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PastorLendRequest {
    /// Borrowed tab handle.
    pub handle: TabHandle,
    /// The lending must be read-only.
    pub read_only: bool,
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
    /// Download.
    Download(DownloadRequest),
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
    /// Borrow the operator browser.
    PastorLend(PastorLendRequest),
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
            Self::Download(_) => BrowserTool::Download,
            Self::Handoff(_) => BrowserTool::Handoff,
            Self::CaptureNetwork(_) => BrowserTool::CaptureNetwork,
            Self::CaptureConsole(_) => BrowserTool::CaptureConsole,
            Self::Record(_) => BrowserTool::Record,
            Self::TabsClose(_) => BrowserTool::TabsClose,
            Self::ProfileBind(_) => BrowserTool::ProfileBind,
            Self::PastorLend(_) => BrowserTool::PastorLend,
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
            Self::Download(request) => request.meta.clone(),
            Self::Handoff(request) => request.meta.clone(),
            Self::CaptureNetwork(request) => request.meta.clone(),
            Self::CaptureConsole(request) => request.meta.clone(),
            Self::Record(request) => request.meta.clone(),
            Self::TabsClose(request) => request.meta.clone(),
            Self::ProfileBind(request) => request.meta.clone(),
            Self::PastorLend(request) => request.meta.clone(),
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
            Self::Download(request) => Some(&request.handle),
            Self::Handoff(request) => Some(&request.handle),
            Self::CaptureNetwork(request) => Some(&request.handle),
            Self::CaptureConsole(request) => Some(&request.handle),
            Self::Record(request) => Some(&request.handle),
            Self::TabsClose(request) => Some(&request.handle),
            Self::PastorLend(request) => Some(&request.handle),
        }
    }

    /// Profile explicitly named by the caller, if any.
    pub fn profile_hint(&self) -> Option<&ProfileId> {
        match self {
            Self::Open(request) => request.profile_id.as_ref(),
            Self::ProfileBind(request) => Some(&request.profile.id),
            _ => None,
        }
    }

    pub(crate) fn operation_material(&self) -> String {
        match self {
            Self::Status(_) => "status".to_owned(),
            Self::Open(request) => format!(
                "open:{}:{}:{}",
                request.url,
                request.read_only,
                request.group.as_deref().unwrap_or_default()
            ),
            Self::Read(_) => "read".to_owned(),
            Self::Find(request) => format!(
                "find:{}:{}",
                request.query.as_deref().unwrap_or_default(),
                request.max_items
            ),
            Self::Screenshot(request) => format!(
                "screenshot:{}:{}:{}",
                request.artifact_id,
                request.format.as_str(),
                request.full_page
            ),
            Self::Wait(request) => format!("wait:{:?}:{}", request.condition, request.timeout_ms),
            Self::Scroll(request) => format!("scroll:{}:{}", request.delta_x, request.delta_y),
            Self::Hover(request) => format!("hover:{}", request.reference),
            Self::Act(request) => format!(
                "act:{}:{}:{}:{}:{}:{}:{}",
                request.action.as_str(),
                request.reference,
                request.role.as_deref().unwrap_or_default(),
                request.name.as_deref().unwrap_or_default(),
                request
                    .value
                    .as_ref()
                    .map(|value| value.digest().to_string())
                    .unwrap_or_default(),
                request.key.as_deref().unwrap_or_default(),
                request.page_digest
            ),
            Self::Upload(request) => {
                format!("upload:{}:{}", request.reference, request.artifact_id)
            }
            Self::Download(request) => format!("download:{}", request.artifact_id),
            Self::Handoff(request) => {
                format!("handoff:{}:{}", request.reason, request.timeout_ms)
            }
            Self::CaptureNetwork(request) => {
                format!("capture_network:{}", request.duration_ms)
            }
            Self::CaptureConsole(_) => "capture_console".to_owned(),
            Self::Record(request) => {
                format!("record:{}:{}", request.artifact_id, request.duration_ms)
            }
            Self::TabsClose(_) => "tabs_close".to_owned(),
            Self::ProfileBind(request) => format!(
                "profile_bind:{}:{}:{}:{}:{}:{}",
                request.profile.id,
                request.profile.workspace_id,
                request.profile.class.as_str(),
                request.profile.read_only,
                request.profile.encrypted,
                request
                    .profile
                    .bot_id
                    .map(|bot| bot.to_string())
                    .unwrap_or_default()
            ),
            Self::PastorLend(request) => format!("pastor_lend:{}", request.read_only),
        }
    }
}

/// Successful `browser.open`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenResult {
    /// Opaque handle for the new tab.
    pub handle: TabHandle,
    /// Current URL.
    pub url: String,
    /// Current title.
    pub title: String,
    /// Bound profile.
    pub profile_id: ProfileId,
    /// Whether actions are refused.
    pub read_only: bool,
    /// Page digest used by the next approval.
    pub page_digest: ContentHash,
    /// Challenge text; if present, the run is `blocked_human`.
    pub challenge: Option<String>,
}

/// Snapshot outcome with provenance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotResult {
    /// Sanitized outline.
    pub outline: String,
    /// Whether the outline was truncated.
    pub truncated: bool,
    /// Page digest.
    pub page_digest: ContentHash,
    /// Page URL.
    pub url: String,
    /// Untrusted provenance.
    pub provenance: Provenance,
}

/// Text read outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadOutcome {
    /// Sanitized text.
    pub text: String,
    /// Whether the text was truncated.
    pub truncated: bool,
    /// Byte size.
    pub bytes: u64,
    /// Untrusted provenance.
    pub provenance: Provenance,
}

/// Wait outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitOutcome {
    /// Whether the condition matched.
    pub matched: bool,
    /// Page URL.
    pub url: String,
    /// Page digest.
    pub page_digest: ContentHash,
}

/// Input action outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionOutcome {
    /// Short action name.
    pub action: String,
    /// Page URL.
    pub url: String,
    /// New page digest.
    pub page_digest: ContentHash,
}

/// Handoff result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandoffReport {
    /// Adapter outcome.
    pub outcome: HandoffOutcome,
    /// Current page digest.
    pub page_digest: Option<ContentHash>,
}

/// Capture outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureOutcome {
    /// Sanitized text.
    pub text: String,
    /// Byte size.
    pub bytes: u64,
    /// Whether the capture was truncated.
    pub truncated: bool,
    /// Fields redacted by Browse.
    pub redactions: Vec<String>,
    /// Origin of the tab.
    pub origin: Option<Origin>,
}

/// Result of one gateway call.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolOutcome {
    /// Health snapshot.
    Status(BrowseStatus),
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
    /// Human handoff completed.
    Handoff(HandoffReport),
    /// Capture.
    Capture(CaptureOutcome),
    /// Recording receipt.
    Recording(ArtifactReceipt),
    /// Profile bound.
    ProfileBound(ProfileId),
    /// Borrowed tab.
    Lent(TabHandle),
    /// Human decision required.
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
