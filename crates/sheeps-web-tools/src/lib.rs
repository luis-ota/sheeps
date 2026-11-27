//! `sheeps-web-tools`: Exa `search.*` and Firecrawl Local `web.*` behind a
//! coordinator-side [`gateway::ToolGateway`].
//!
//! The sheep sees only typed JSON calls and [`protocol::ToolOutcome`] values.
//! Provider keys, the Firecrawl token, raw job ids, HTTP responses, and page
//! bodies stay behind the gateway. No Browse surface is used or exposed.
//!
//! Implemented controls:
//!
//! - `a0`–`a3` classes, exact single-use approvals, and `a3` step-up;
//! - workspace-scoped L1/L2/L3 search cache with explicit stale results;
//! - pre-dispatch cost reservation and provider-cost settlement;
//! - content-free audit events for successes, gates, and denials;
//! - query DLP, authenticated-taint refusal, and fixed US/EU endpoints;
//! - public URL canonicalization, exact origin grants, and DNS SSRF checks;
//! - Firecrawl cloud-fallback refusal and opaque crawl handles;
//! - bounded retries, response caps, sanitization, and artifact receipts;
//! - one transactional SQLite ledger for audit events and pending intents,
//!   append-only triggers, external head anchor for tail integrity, and
//!   `E_INTERRUPTED` reconciliation on reopen;
//! - pinned-address CONNECT egress proxy and a live cell-identity verifier;
//! - credentials from env or a `0600` file, and `FIRECRAWL_CLOUD=off` required;
//! - explicit, fail-closed production composition with a grant-bound proxy.
//!
//! **Not wired.** The `sheeps` binary does not depend on this crate and no
//! composition root serves `search.*` or `web.*` to a sheep today. Production
//! deployment still requires the isolated web cell that routes Firecrawl Local
//! through [`egress::EgressProxy`], and persisted run budget/quota records.

pub mod artifact;
pub mod audit;
pub mod authorization;
pub mod budget;
mod canonical;
pub mod class;
pub mod clock;
pub mod composition;
pub mod egress;
pub mod error;
pub mod gateway;
pub mod http;
pub mod ports;
pub mod protocol;
pub mod search;
pub mod secrets;
mod sqlite_path;
pub mod web;

pub use artifact::{ArtifactReceipt, ArtifactSink, LocalArtifactStore};
pub use audit::{
    AuditDecision, AuditEvent, AuditLedger, AuditSink, CacheLayer, INTERRUPTED_CODE, PendingRecord,
    Provider, SqliteAuditLedger,
};
pub use authorization::{
    ApprovalProof, ApprovalRequest, Confirmation, ContentTaint, Principal, RequestMeta,
    SearchGrant, SearchRegion, ToolCall, WebGrant,
};
pub use budget::{BudgetLedger, BudgetScope, QuotaLedger};
pub use class::{ApprovalClass, DataClass, Family, SearchTool, ToolDescriptor, WebTool};
pub use clock::SystemClock;
pub use composition::{
    CompositionBuilder, DurableAudit, GrantBoundProxy, WebToolsComposition, WebToolsSecrets,
    execution_binding_digest,
};
pub use egress::{
    Dialer, EgressProxy, OriginAllowlist, ProxyEgressVerifier, TcpDialer, UpstreamStream,
};
pub use error::{ToolError, ToolResult};
pub use gateway::{ToolGateway, WebToolsGateway, WebToolsLimits};
pub use http::{HttpRequest, HttpResponse, HttpTransport, ReqwestTransport};
pub use ports::{EgressProof, EgressVerifier, NotificationSink};
pub use protocol::{
    CacheInfo, CostInfo, CostSource, DeepOutput, Provenance, SearchOutcome, SearchResult,
    SearchStatusOutcome, ToolOutcome, ToolRequest,
};
pub use search::{ExaClient, RetryPolicy, SqliteSearchCacheStore};
pub use web::{FirecrawlClient, SystemResolver};
