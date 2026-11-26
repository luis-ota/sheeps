//! Effective grants and exact human approvals for public-web tools.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};
use sheeps_core::hash::ContentHash;
use sheeps_core::ids::{BotId, RunId};
use sheeps_core::time::Timestamp;

use crate::class::{ApprovalClass, DataClass, SearchTool, WebTool};
use crate::error::{ToolError, ToolResult};

/// Search processing region. The endpoint is fixed by this value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SearchRegion {
    /// `api.exa.ai`.
    Us,
    /// `api.eu.exa.ai`; never falls back to the US.
    Eu,
}

impl SearchRegion {
    /// Stable name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Us => "us",
            Self::Eu => "eu",
        }
    }

    /// Fixed provider origin.
    pub const fn endpoint(self) -> &'static str {
        match self {
            Self::Us => "https://api.exa.ai",
            Self::Eu => "https://api.eu.exa.ai",
        }
    }
}

/// Provenance of text offered to the search family.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ContentTaint {
    /// Public text with no authenticated provenance.
    Public,
    /// Untrusted public page or search-result text.
    PublicUntrusted,
    /// Text derived from an authenticated browser read.
    Authenticated,
}

impl ContentTaint {
    /// Explicit default used when the coordinator supplies no provenance.
    /// Everything is treated as public until trusted evidence says otherwise.
    pub const DEFAULT: Self = Self::Public;
}

impl Default for ContentTaint {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Caller identity and effective family grants for one invocation.
#[derive(Debug, Clone)]
pub struct Principal {
    /// Bot making the call.
    pub bot_id: BotId,
    /// Active run.
    pub run_id: RunId,
    /// Bound workspace; exactly one per call.
    pub workspace_id: String,
    /// Effective search grant.
    pub search: SearchGrant,
    /// Effective web grant.
    pub web: WebGrant,
    /// Trusted provenance assigned by the coordinator, never by the model.
    pub search_taint: ContentTaint,
    /// Trusted provenance of URLs supplied to `web.*`; never model-supplied.
    /// A URL derived from an authenticated `browser.read` is `Authenticated`
    /// and must be denied before any egress.
    pub web_taint: ContentTaint,
}

impl Principal {
    /// Build a principal with empty family grants.
    pub fn new(bot_id: BotId, run_id: RunId, workspace_id: impl Into<String>) -> ToolResult<Self> {
        let workspace_id = workspace_id.into();
        if workspace_id.is_empty() || workspace_id.len() > 128 {
            return Err(ToolError::InvalidRequest("workspace_id"));
        }
        Ok(Self {
            bot_id,
            run_id,
            workspace_id,
            search: SearchGrant::empty(),
            web: WebGrant::empty(),
            search_taint: ContentTaint::DEFAULT,
            web_taint: ContentTaint::DEFAULT,
        })
    }

    /// Replace the search grant.
    pub fn with_search_grant(mut self, grant: SearchGrant) -> Self {
        self.search = grant;
        self
    }

    /// Replace the web grant.
    pub fn with_web_grant(mut self, grant: WebGrant) -> Self {
        self.web = grant;
        self
    }

    /// Set trusted search provenance.
    pub fn with_search_taint(mut self, taint: ContentTaint) -> Self {
        self.search_taint = taint;
        self
    }

    /// Set trusted provenance of URLs supplied to `web.*`.
    pub fn with_web_taint(mut self, taint: ContentTaint) -> Self {
        self.web_taint = taint;
        self
    }
}

/// Capability grant for `search.*`. No tool is implied.
#[derive(Debug, Clone)]
pub struct SearchGrant {
    /// Explicitly granted tools.
    pub tools: BTreeSet<SearchTool>,
    /// Maximum class the grant may exercise.
    pub max_class: ApprovalClass,
    /// Fixed provider region.
    pub region: SearchRegion,
    /// Workspace data class for search egress.
    pub data_class: DataClass,
    /// Query budget per run, in micro-dollars.
    pub run_budget_micros: u64,
    /// Deep-search budget per run, in micro-dollars.
    pub deep_run_budget_micros: u64,
    /// Search budget per bot per UTC day, in micro-dollars.
    pub daily_budget_micros: u64,
    /// Maximum provider-backed query calls per run.
    pub max_queries_per_run: u32,
    /// Maximum deep calls per run; zero denies deep even if granted.
    pub max_deep_calls_per_run: u32,
    /// Maximum results per call.
    pub max_results: u8,
    /// Whether wildcard subdomain filters are allowed.
    pub allow_wildcard_domains: bool,
    /// Whether `auto` may degrade once to `lite`.
    pub allow_auto_degrade: bool,
    /// Whether stale workspace cache may be served after provider failure.
    pub allow_stale: bool,
    /// Monotonic grant version bound into approvals.
    pub version: u64,
}

impl SearchGrant {
    /// Conservative empty grant.
    pub fn empty() -> Self {
        Self {
            tools: BTreeSet::new(),
            max_class: ApprovalClass::A0,
            region: SearchRegion::Us,
            data_class: DataClass::Public,
            run_budget_micros: 100_000,
            deep_run_budget_micros: 12_000,
            daily_budget_micros: 1_000_000,
            max_queries_per_run: 8,
            max_deep_calls_per_run: 0,
            max_results: 5,
            allow_wildcard_domains: false,
            allow_auto_degrade: false,
            allow_stale: true,
            version: 1,
        }
    }

    /// Grant tools.
    pub fn tools(mut self, tools: impl IntoIterator<Item = SearchTool>) -> Self {
        self.tools.extend(tools);
        self
    }

    /// Set the class ceiling.
    pub const fn max_class(mut self, class: ApprovalClass) -> Self {
        self.max_class = class;
        self
    }

    /// Set the region.
    pub const fn region(mut self, region: SearchRegion) -> Self {
        self.region = region;
        self
    }

    /// Set the workspace data class.
    pub const fn data_class(mut self, data_class: DataClass) -> Self {
        self.data_class = data_class;
        self
    }

    /// Set the query run budget in micro-dollars.
    pub const fn run_budget_micros(mut self, value: u64) -> Self {
        self.run_budget_micros = value;
        self
    }

    /// Set the deep run budget in micro-dollars.
    pub const fn deep_run_budget_micros(mut self, value: u64) -> Self {
        self.deep_run_budget_micros = value;
        self
    }

    /// Set the daily budget in micro-dollars.
    pub const fn daily_budget_micros(mut self, value: u64) -> Self {
        self.daily_budget_micros = value;
        self
    }

    /// Set provider-backed query and deep call caps.
    pub const fn call_caps(mut self, queries: u32, deep: u32) -> Self {
        self.max_queries_per_run = queries;
        self.max_deep_calls_per_run = deep;
        self
    }

    /// Set the per-call result cap.
    pub const fn max_results(mut self, results: u8) -> Self {
        self.max_results = results;
        self
    }

    /// Allow wildcard subdomain filters.
    pub const fn allow_wildcard_domains(mut self, allowed: bool) -> Self {
        self.allow_wildcard_domains = allowed;
        self
    }

    /// Allow one explicit `auto` to `lite` degradation.
    pub const fn allow_auto_degrade(mut self, allowed: bool) -> Self {
        self.allow_auto_degrade = allowed;
        self
    }

    /// Allow stale cache after provider failure.
    pub const fn allow_stale(mut self, allowed: bool) -> Self {
        self.allow_stale = allowed;
        self
    }

    /// Set the grant version.
    pub const fn version(mut self, version: u64) -> Self {
        self.version = version;
        self
    }
}

/// Capability grant for `web.*`. There is no session or credential term.
#[derive(Debug, Clone)]
pub struct WebGrant {
    /// Explicitly granted tools.
    pub tools: BTreeSet<WebTool>,
    /// Maximum class the grant may exercise.
    pub max_class: ApprovalClass,
    /// Exact canonical origins already declared by the workspace or run.
    pub origins: BTreeSet<String>,
    /// Whether plain HTTP is allowed for granted origins.
    pub allow_http: bool,
    /// Maximum pages consumed by all web tools in the run.
    pub max_pages_per_run: u32,
    /// Standing batch URL cap. A larger one-call request is `a3`.
    pub max_batch_urls: u8,
    /// Standing crawl page cap. A larger one-call request is `a3`.
    pub max_crawl_pages: u16,
    /// Standing crawl depth cap. A larger one-call request is `a3`.
    pub max_crawl_depth: u8,
    /// Inline read cap in bytes.
    pub max_inline_bytes: usize,
    /// Artifact cap in bytes.
    pub max_artifact_bytes: usize,
    /// Maximum web requests per bot per minute.
    pub max_requests_per_minute: u32,
    /// Monotonic grant version bound into approvals.
    pub version: u64,
}

impl WebGrant {
    /// Conservative empty grant.
    pub fn empty() -> Self {
        Self {
            tools: BTreeSet::new(),
            max_class: ApprovalClass::A0,
            origins: BTreeSet::new(),
            allow_http: false,
            max_pages_per_run: 50,
            max_batch_urls: 10,
            max_crawl_pages: 50,
            max_crawl_depth: 2,
            max_inline_bytes: 64 * 1024,
            max_artifact_bytes: 10 * 1024 * 1024,
            max_requests_per_minute: 30,
            version: 1,
        }
    }

    /// Grant tools.
    pub fn tools(mut self, tools: impl IntoIterator<Item = WebTool>) -> Self {
        self.tools.extend(tools);
        self
    }

    /// Set the class ceiling.
    pub const fn max_class(mut self, class: ApprovalClass) -> Self {
        self.max_class = class;
        self
    }

    /// Allow one exact canonical origin.
    pub fn allow_origin(mut self, origin: impl Into<String>) -> Self {
        self.origins.insert(origin.into());
        self
    }

    /// Allow HTTP for granted origins.
    pub const fn allow_http(mut self, allowed: bool) -> Self {
        self.allow_http = allowed;
        self
    }

    /// Set run page and standing job caps.
    pub const fn caps(
        mut self,
        pages_per_run: u32,
        batch_urls: u8,
        crawl_pages: u16,
        crawl_depth: u8,
    ) -> Self {
        self.max_pages_per_run = pages_per_run;
        self.max_batch_urls = batch_urls;
        self.max_crawl_pages = crawl_pages;
        self.max_crawl_depth = crawl_depth;
        self
    }

    /// Set inline and artifact byte caps.
    pub const fn byte_caps(mut self, inline: usize, artifact: usize) -> Self {
        self.max_inline_bytes = inline;
        self.max_artifact_bytes = artifact;
        self
    }

    /// Set the per-minute request cap.
    pub const fn requests_per_minute(mut self, requests: u32) -> Self {
        self.max_requests_per_minute = requests;
        self
    }

    /// Set the grant version.
    pub const fn version(mut self, version: u64) -> Self {
        self.version = version;
        self
    }
}

/// Coordinator-controlled metadata; never parsed from model arguments.
#[derive(Debug, Clone, Default)]
pub struct RequestMeta {
    /// Optional caller idempotency key for safe reads.
    pub idempotency_key: Option<String>,
    /// Exact approval proof for the retry following a gate.
    pub approval: Option<ApprovalProof>,
    /// Coordinator key that makes an `a1` notification idempotent.
    pub notification_key: Option<String>,
}

/// One model-facing tool call. Debug output redacts all arguments.
#[derive(Clone)]
pub struct ToolCall {
    /// Canonical requested name.
    pub name: String,
    /// Raw JSON arguments, parsed and screened by the gateway.
    pub arguments: serde_json::Value,
}

impl fmt::Debug for ToolCall {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ToolCall")
            .field("name", &self.name)
            .field("arguments", &"<redacted>")
            .finish()
    }
}

/// A single trusted human confirmation of a pending gate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Confirmation {
    /// Stable human identity that confirmed; distinct identities are required for `a3`.
    pub human_id: String,
    /// Whether local step-up (TUI/CLI gesture outside the channel) completed.
    pub step_up: bool,
}

impl Confirmation {
    /// Build one confirmation.
    pub fn new(human_id: impl Into<String>, step_up: bool) -> Self {
        Self {
            human_id: human_id.into(),
            step_up,
        }
    }
}

/// Exact human approval for one canonical operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalProof {
    /// Hash of the exact typed operation and policy binding.
    pub op_hash: ContentHash,
    /// Policy version in force.
    pub policy_version: u64,
    /// Grant version in force.
    pub grant_version: u64,
    /// Fixed expiry of the decision.
    pub expires_at: Timestamp,
    /// Whether a human made the decision.
    pub approved_by_human: bool,
    /// Whether local step-up completed.
    pub step_up: bool,
    /// Distinct human identities that confirmed; two are required for `a3`.
    pub confirmed_by: Vec<String>,
}

impl ApprovalProof {
    /// Whether the proof is still live.
    pub fn is_live(&self, now: Timestamp) -> bool {
        now <= self.expires_at
    }

    /// Content-free digest of a consumed proof for the audit chain. Human
    /// identities and approval values are hashed, never recorded verbatim.
    pub fn digest(&self) -> ContentHash {
        ContentHash::compute_json(&(
            self.op_hash,
            self.policy_version,
            self.grant_version,
            self.expires_at,
            self.approved_by_human,
            self.step_up,
            &self.confirmed_by,
        ))
        .unwrap_or(self.op_hash)
    }
}

/// Sanitized gate returned to the coordinator; contains no query or page body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ApprovalRequest {
    /// Tool that needs a decision.
    pub tool: String,
    /// Effective class that triggered the gate.
    pub class: ApprovalClass,
    /// Exact operation hash.
    pub op_hash: ContentHash,
    /// Workspace.
    pub workspace_id: String,
    /// Bot.
    pub bot_id: BotId,
    /// Run.
    pub run_id: RunId,
    /// Policy version.
    pub policy_version: u64,
    /// Grant version.
    pub grant_version: u64,
    /// Fixed expiry.
    pub expires_at: Timestamp,
    /// Safe headline for the human.
    pub headline: String,
    /// Safe label/value details; values are hashes, counts, classes, or origins.
    pub details: Vec<(String, String)>,
}

impl ApprovalRequest {
    /// Verify a proof against this exact request.
    pub fn verify(&self, proof: &ApprovalProof, now: Timestamp) -> ToolResult<()> {
        if !proof.is_live(now) {
            return Err(ToolError::ApprovalExpired);
        }
        if proof.op_hash != self.op_hash
            || proof.policy_version != self.policy_version
            || proof.grant_version != self.grant_version
            || proof.expires_at != self.expires_at
            || !proof.approved_by_human
        {
            return Err(ToolError::ApprovalMismatch);
        }
        if self.class.needs_step_up() && !proof.step_up {
            return Err(ToolError::StepUpRequired);
        }
        if self.class == ApprovalClass::A3
            && proof.confirmed_by.iter().collect::<BTreeSet<_>>().len() < 2
        {
            return Err(ToolError::SecondConfirmationRequired);
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
struct PendingApproval {
    request: ApprovalRequest,
    /// Distinct human identities that have confirmed so far.
    confirmations: BTreeSet<String>,
    /// Whether local step-up completed for any confirmation.
    step_up: bool,
}

/// Gateway-owned pending and consumed approvals.
#[derive(Debug, Default)]
pub struct ApprovalLedger {
    pending: BTreeMap<(BotId, RunId, ContentHash), PendingApproval>,
}

impl ApprovalLedger {
    /// Issue a gate. Reissuing the same live operation keeps its fixed expiry.
    pub fn issue(&mut self, request: ApprovalRequest) {
        self.pending
            .entry((request.bot_id, request.run_id, request.op_hash))
            .or_insert_with(|| PendingApproval {
                request,
                confirmations: BTreeSet::new(),
                step_up: false,
            });
    }

    /// Drop every pending gate whose fixed expiry has passed. Callers invoke
    /// this on the approval clock so stale gates cannot be replayed later.
    pub fn prune(&mut self, now: Timestamp) -> usize {
        let before = self.pending.len();
        self.pending
            .retain(|_, pending| now <= pending.request.expires_at);
        before - self.pending.len()
    }

    /// Record one trusted human confirmation. Returns `Ok(Some(proof))` only
    /// once the class's full confirmation set is satisfied: `a2` needs one
    /// human; `a3` needs two **distinct** humans plus local step-up.
    pub fn confirm(
        &mut self,
        principal: &Principal,
        request: &ApprovalRequest,
        confirmation: &Confirmation,
        now: Timestamp,
    ) -> ToolResult<Option<ApprovalProof>> {
        let key = (request.bot_id, request.run_id, request.op_hash);
        let pending = self
            .pending
            .get_mut(&key)
            .ok_or(ToolError::ApprovalExpired)?;
        if pending.request != *request || now > request.expires_at {
            return Err(ToolError::ApprovalExpired);
        }
        if principal.bot_id != request.bot_id
            || principal.run_id != request.run_id
            || principal.workspace_id != request.workspace_id
        {
            return Err(ToolError::ApprovalMismatch);
        }
        if confirmation.human_id.is_empty() || confirmation.human_id.len() > 128 {
            return Err(ToolError::ApprovalMismatch);
        }
        if request.class.needs_step_up() && !confirmation.step_up {
            return Err(ToolError::StepUpRequired);
        }
        pending.confirmations.insert(confirmation.human_id.clone());
        pending.step_up |= confirmation.step_up;
        let satisfied = if request.class == ApprovalClass::A3 {
            pending.confirmations.len() >= 2 && pending.step_up
        } else {
            !pending.confirmations.is_empty()
        };
        if !satisfied {
            return Ok(None);
        }
        Ok(Some(ApprovalProof {
            op_hash: request.op_hash,
            policy_version: request.policy_version,
            grant_version: request.grant_version,
            expires_at: request.expires_at,
            approved_by_human: true,
            step_up: pending.step_up,
            confirmed_by: pending.confirmations.iter().cloned().collect(),
        }))
    }

    /// Verify and consume a proof before dispatch.
    pub fn consume(
        &mut self,
        principal: &Principal,
        request: &ApprovalRequest,
        proof: &ApprovalProof,
        now: Timestamp,
    ) -> ToolResult<()> {
        request.verify(proof, now)?;
        let key = (request.bot_id, request.run_id, request.op_hash);
        if principal.bot_id != request.bot_id
            || principal.run_id != request.run_id
            || principal.workspace_id != request.workspace_id
            || !self
                .pending
                .get(&key)
                .is_some_and(|pending| pending.request == *request)
        {
            return Err(ToolError::ApprovalMismatch);
        }
        self.pending.remove(&key);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ulid::Ulid;

    #[test]
    fn taint_default_is_explicitly_public() {
        assert_eq!(ContentTaint::default(), ContentTaint::Public);
        let principal = principal();
        assert_eq!(principal.search_taint, ContentTaint::DEFAULT);
        assert_eq!(principal.web_taint, ContentTaint::DEFAULT);
    }

    fn principal() -> Principal {
        Principal::new(
            BotId::from_ulid(Ulid::new()),
            RunId::from_ulid(Ulid::new()),
            "workspace-a",
        )
        .unwrap()
    }

    fn request(principal: &Principal, now: Timestamp) -> ApprovalRequest {
        ApprovalRequest {
            tool: "search.cache.purge".into(),
            class: ApprovalClass::A2,
            op_hash: ContentHash::compute_bytes(b"purge"),
            workspace_id: principal.workspace_id.clone(),
            bot_id: principal.bot_id,
            run_id: principal.run_id,
            policy_version: 1,
            grant_version: 1,
            expires_at: Timestamp::from_millis(now.as_millis() + 1_000),
            headline: "Purge workspace search cache".into(),
            details: vec![],
        }
    }

    #[test]
    fn a3_requires_two_distinct_humans_step_up_and_single_use() {
        let principal = principal();
        let now = Timestamp::from_millis(10);
        let mut request = request(&principal, now);
        request.class = ApprovalClass::A3;
        let mut ledger = ApprovalLedger::default();
        ledger.issue(request.clone());
        assert_eq!(
            ledger
                .confirm(
                    &principal,
                    &request,
                    &Confirmation::new("pastor", false),
                    now
                )
                .unwrap_err()
                .code(),
            "E_STEP_UP_REQUIRED"
        );
        assert!(
            ledger
                .confirm(
                    &principal,
                    &request,
                    &Confirmation::new("pastor", true),
                    now
                )
                .unwrap()
                .is_none()
        );
        // A second confirmation from the same human does not satisfy a3.
        assert!(
            ledger
                .confirm(
                    &principal,
                    &request,
                    &Confirmation::new("pastor", true),
                    now
                )
                .unwrap()
                .is_none()
        );
        let proof = ledger
            .confirm(
                &principal,
                &request,
                &Confirmation::new("second-human", true),
                now,
            )
            .unwrap()
            .unwrap();
        assert_eq!(proof.confirmed_by.len(), 2);
        ledger.consume(&principal, &request, &proof, now).unwrap();
        assert_eq!(
            ledger
                .consume(&principal, &request, &proof, now)
                .unwrap_err()
                .code(),
            "E_APPROVAL_MISMATCH"
        );
    }

    #[test]
    fn expired_gates_are_pruned() {
        let principal = principal();
        let now = Timestamp::from_millis(10);
        let request = request(&principal, now);
        let mut ledger = ApprovalLedger::default();
        ledger.issue(request.clone());
        assert_eq!(ledger.prune(now), 0);
        assert_eq!(ledger.prune(Timestamp::from_millis(2_000)), 1);
        assert_eq!(
            ledger
                .confirm(
                    &principal,
                    &request,
                    &Confirmation::new("pastor", true),
                    now
                )
                .unwrap_err()
                .code(),
            "E_APPROVAL_EXPIRED"
        );
    }
}
