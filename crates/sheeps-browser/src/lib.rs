//! `sheeps-browser`: Browse behind the Sheeps `ToolGateway`.
//!
//! **Status: adapter ready for composition, not production and not wired.**
//! This branch touches only this crate; it does not change `crates/sheeps`,
//! which never constructs a [`gateway::BrowserGateway`] or a
//! [`runtime::BrowserRuntime`]. The binary must still inject the durable audit
//! sink, session grant port, profile files, and approval key. See
//! `RUNTIME.md` and the severity register in `GAPS.md`.
//!
//! **F6 (fixed):** the diagnostic CLI refuses `open` URLs with a query,
//! fragment, userinfo, or encoded `?` before spawning a process, so a token
//! never reaches argv. Product traffic uses the MCP wire.
//!
//! Handoff authentication is per profile but kept in memory: it is lost on
//! restart, a persistent profile comes back unauthenticated, and it does not
//! isolate profiles that share one browser (F1 residual).
//!
//! The crate owns the browser slice of the coordinator:
//!
//! - typed `browser.*` requests and outcomes, never raw Browse primitives;
//! - permission classes `a0` through `a3` and exact approval binding;
//! - opaque `bh_` tab handles and gateway-owned sessions;
//! - a per-run ephemeral profile by default, with persistent and borrowed
//!   profiles registered only after a human decision;
//! - origin canonicalization, DNS-answer classification, egress policy,
//!   quotas, and audit;
//! - one generic `WireAdapter` over a CLI or MCP wire, owned by the gateway.
//!
//! Scope is a **partial** F0 (public read-only) and F1 (login by human
//! handoff). The typed catalog, policy checks, and offline tests exist; the
//! real Browse wire, group close, and handoff/cancel contracts are not verified
//! end-to-end. The explicit [`runtime::SessionGrant`] is supplied by an
//! injected [`runtime::BrowserSessionPort`]; the audit port is fallible and
//! must be backed by a durable store in production, and the ephemeral profile
//! directory is not yet passed to Browse, so browser-level profile isolation
//! is **not** enforced.
//! See `GAPS.md` for these and subresource egress, which needs an
//! operator-enforced browser proxy.
//!
//! A bot never receives the relay token, the MCP server, a real tab id, a
//! browser id, a profile path, or arbitrary `eval`. Page text is `untrusted`,
//! opaque to formatting, and never becomes policy.

pub mod adapter;
pub mod approval;
pub mod artifact;
pub mod audit;
pub mod authorization;
pub mod capture;
pub mod class;
pub mod detect;
pub mod error;
pub mod gateway;
pub mod limits;
pub mod origin;
pub mod profile;
pub mod protocol;
pub mod runtime;
pub mod session;
pub mod text;

pub use adapter::cli::{CliBrowseAdapter, CliWire, CommandOutput, CommandRunner};
pub use adapter::mcp::{McpBrowseAdapter, McpTransport, McpWire, StdioMcpTransport};
pub use adapter::wire::{Wire, WireAdapter, WireFailure};
pub use adapter::{
    ActAction, AdapterAction, AdapterCapture, AdapterOpen, AdapterPage, AdapterSnapshot,
    AdapterText, BrowseAdapter, BrowseStatus, BrowserSummary, HandoffOutcome, HandoffStatus,
    HandoffTicket, ScreenshotFormat, SensitiveString, WaitCondition,
};
pub use approval::{ApprovalKey, ApprovalLedger, SignedStepUpVerifier};
pub use artifact::{
    ArtifactLimits, ArtifactMetadata, ArtifactReceipt, ArtifactSink, ArtifactSource, ArtifactStore,
    LocalArtifacts, SealedUpload,
};
pub use audit::{AuditDecision, AuditEvent, AuditSink, StoreAuditSink};
pub use authorization::{
    ApprovalProof, ApprovalRequest, ApprovalSummary, BrowserGrant, ContentTaint, Principal,
};
pub use capture::{SanitizedCapture, sanitize_capture, validate_capture_egress};
pub use class::{ApprovalClass, BrowserFamily, BrowserTool, ToolDescriptor};
pub use detect::{
    BrowseDetector, DetectedBrowse, MINIMUM_VERSION, PINNED_VERSION, VersionVerdict, check_version,
    parse_version_output,
};
pub use error::{BrowserError, BrowserResult};
pub use gateway::{BrowserGateway, RunEnd, StepUpVerifier, SystemClock, TestClock, ToolGateway};
pub use limits::{BrowserLimits, QuotaLedger};
pub use origin::{AddressResolver, Origin, OriginPolicy, PageUrl, SystemResolver};
pub use profile::{
    DataClass, EphemeralProfile, MemoryProfileAuthStore, ProfileAuthStore, ProfileBinding,
    ProfileFiles, ProfileId, ProfileKind, ProfileRegistry, StoreProfileAuthStore, close_ephemeral,
    open_ephemeral,
};
pub use protocol::{
    ActRequest, ActionOutcome, BrowserRequest, CaptureConsoleRequest, CaptureNetworkRequest,
    CaptureOutcome, FindRequest, HandoffReport, HandoffRequest, HandoffState, HoverRequest,
    OpenRequest, OpenResult, ProfileBindRequest, ReadOutcome, ReadRequest, RecordRequest,
    RequestMeta, ScreenshotRequest, ScrollRequest, SnapshotResult, StatusReport, StatusRequest,
    TabsCloseRequest, ToolOutcome, UploadRequest, WaitOutcome, WaitRequest,
};
pub use runtime::{
    BrowserRuntime, BrowserSessionPort, GrantSessionPort, SessionGrant, SessionGrantRepository,
    SessionVerb, StoreGrantRepository, ToolCall, parse_call,
};
pub use session::{
    BrowseTab, BrowserSession, HandleGenerator, SequenceHandleGenerator, SessionDraft,
    SessionRegistry, SessionState, TabHandle, UlidHandleGenerator,
};
pub use text::{OpaqueText, Provenance, SanitizedText, Trust, sanitize_text};
