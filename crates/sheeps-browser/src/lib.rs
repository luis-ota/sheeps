//! `sheeps-browser`: Browse behind the Sheeps `ToolGateway`.
//!
//! The crate owns the browser slice of the coordinator:
//!
//! - typed `browser.*` requests and outcomes, never raw Browse primitives;
//! - permission classes `a0` through `a3` and exact approval binding;
//! - opaque `bh_` tab handles and gateway-owned sessions;
//! - a per-run ephemeral profile by default, with persistent and borrowed
//!   profiles registered only after a human decision;
//! - origin canonicalization, egress policy, quotas, and audit;
//! - long-lived MCP and CLI adapters to Browse, both owned by the gateway.
//!
//! A bot never receives the relay token, the MCP server, a real tab id, a
//! browser id, a profile path, or arbitrary `eval`. Page text is `untrusted`
//! and never becomes policy.

pub mod adapter;
pub mod artifact;
pub mod audit;
pub mod authorization;
pub mod class;
pub mod detect;
pub mod error;
pub mod gateway;
pub mod limits;
pub mod origin;
pub mod profile;
pub mod protocol;
pub mod session;
pub mod text;

pub use adapter::{
    ActAction, AdapterAction, AdapterCapture, AdapterOpen, AdapterPage, AdapterSnapshot,
    AdapterText, BrowseAdapter, BrowseStatus, BrowserSummary, HandoffOutcome, ScreenshotFormat,
    SensitiveString, WaitCondition,
};
pub use artifact::{ArtifactReceipt, ArtifactSink, ArtifactSource, ArtifactStore, LocalArtifacts};
pub use audit::{AuditDecision, AuditEvent, AuditSink, NoopAudit};
pub use authorization::{ApprovalProof, ApprovalRequest, BrowserGrant, Principal};
pub use class::{ApprovalClass, BrowserTool, ToolDescriptor};
pub use detect::{
    BrowseDetector, DetectedBrowse, MINIMUM_VERSION, PINNED_VERSION, VersionVerdict, check_version,
    parse_version_output,
};
pub use error::{BrowserError, BrowserResult};
pub use gateway::{BrowserGateway, SystemClock, TestClock, ToolGateway};
pub use limits::{BrowserLimits, QuotaLedger};
pub use origin::{Origin, OriginPolicy, PageUrl};
pub use profile::{
    DataClass, EphemeralProfile, ProfileBinding, ProfileFiles, ProfileId, ProfileKind,
    ProfileRegistry, close_ephemeral, open_ephemeral,
};
pub use protocol::{
    ActRequest, ActionOutcome, BrowserRequest, CaptureConsoleRequest, CaptureNetworkRequest,
    CaptureOutcome, DownloadRequest, FindRequest, HandoffReport, HandoffRequest, HoverRequest,
    OpenRequest, OpenResult, PastorLendRequest, ProfileBindRequest, ReadOutcome, ReadRequest,
    RecordRequest, RequestMeta, ScreenshotRequest, ScrollRequest, SnapshotResult, StatusRequest,
    TabsCloseRequest, ToolOutcome, UploadRequest, WaitOutcome, WaitRequest,
};
pub use session::{
    BrowseTab, BrowserSession, HandleGenerator, SequenceHandleGenerator, SessionDraft,
    SessionRegistry, SessionState, TabHandle, UlidHandleGenerator,
};
pub use text::{Provenance, SanitizedText, Trust, sanitize_text};
