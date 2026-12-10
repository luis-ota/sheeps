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
//! - run budget and quota accounting through the injected
//!   [`sheeps_core::accounting::AccountingStore`], reserved before dispatch;
//! - content-free audit events for successes, gates, and denials;
//! - DLP on search queries and on every `web.*` URL (query and path included)
//!   and crawl pattern, plus authenticated-taint refusal and fixed US/EU
//!   endpoints;
//! - public URL canonicalization, exact origin grants, and DNS SSRF checks;
//! - Firecrawl cloud-fallback refusal and opaque crawl handles;
//! - bounded retries, response caps, sanitization, and artifact receipts;
//! - one transactional SQLite ledger for audit events and pending intents,
//!   append-only triggers, a head hash for external anchoring (the database
//!   alone cannot prove its tail was not truncated), and `E_INTERRUPTED`
//!   reconciliation on reopen;
//! - CONNECT egress proxy bound to one run's origins. The composed Exa
//!   transport uses it; Firecrawl worker routing is not proven;
//! - a production verifier that, on every `web.*` dispatch, checks that the
//!   proof's network namespace is the calling process's namespace and that the
//!   live proxy reports the same identity;
//! - credentials from env or a `0600` file, and `FIRECRAWL_CLOUD=off` required;
//! - production composition requires a runtime [`egress::VerifiedEgressCell`]
//!   proving local Firecrawl/Exa egress confinement before construction.
//!
//! Not provided by this crate:
//!
//! - wiring into the `sheeps` binary: the composition root does not construct
//!   [`composition::WebToolsComposition`];
//! - proxy routing for Firecrawl Local's own outbound traffic. The crate talks
//!   only to the loopback engine; the operator must confine the engine's public
//!   egress through the cell's netns and proxy configuration. The verifier
//!   proves the namespace and the proxy identity, not that configuration.
//! - the canonical Store adapter itself: [`accounting_port`] re-exports the core
//!   contract; `sheeps-store::accounting::StoreAccounting` implements it and
//!   must be injected by the composition root. Migration 0013 is registered.

pub mod accounting_port;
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

#[cfg(test)]
mod http_fake_tests;
#[cfg(test)]
mod test_accounting;

pub use artifact::{ArtifactReceipt, ArtifactSink, LocalArtifactStore};
pub use audit::{
    AuditDecision, AuditEvent, AuditLedger, AuditSink, CacheLayer, INTERRUPTED_CODE, PendingRecord,
    Provider, SqliteAuditLedger,
};
pub use authorization::{
    ApprovalProof, ApprovalRequest, Confirmation, ContentTaint, Principal, RequestMeta,
    SearchGrant, SearchRegion, ToolCall, WebGrant,
};
pub use budget::BudgetScope;
pub use class::{ApprovalClass, DataClass, Family, SearchTool, ToolDescriptor, WebTool};
pub use clock::SystemClock;
pub use composition::{
    CompositionBuilder, DurableAudit, GrantBoundProxy, LocalCellWiring, WebToolsComposition,
    WebToolsSecrets, execution_binding_digest,
};
pub use egress::{
    Dialer, EgressProxy, OriginAllowlist, ProxyEgressVerifier, TcpDialer, UpstreamStream,
    VerifiedEgressCell, is_local_or_private_ip, verify_local_endpoint,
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
