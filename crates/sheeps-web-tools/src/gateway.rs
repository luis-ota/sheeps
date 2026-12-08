//! Coordinator-side gateway for Exa `search.*` and Firecrawl Local `web.*`.

mod search;
mod web;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use sheeps_core::hash::ContentHash;
use sheeps_core::ports::Clock;
use sheeps_core::time::Timestamp;
use ulid::Ulid;

use crate::artifact::ArtifactSink;
use crate::audit::{AuditDecision, AuditEvent, AuditLedger, CacheLayer, Provider};
use crate::authorization::{
    ApprovalLedger, ApprovalProof, ApprovalRequest, Confirmation, Principal, RequestMeta, ToolCall,
};
use sheeps_core::accounting::{
    AccountingError, AccountingIdentity, AccountingStore, PROVIDER_SECOND_CALLS, QuotaDebit,
    QuotaDimension, QuotaScope, SEARCH_DEEP_CALLS, SEARCH_MINUTE_CALLS, SEARCH_QUERY_CALLS,
    WEB_CRAWL_JOBS, WEB_MINUTE_REQUESTS, WEB_PAGES,
};

use crate::class::{ApprovalClass, Family, SearchTool, ToolDescriptor, WebTool};
use crate::error::{ToolError, ToolResult};
use crate::ports::{EgressProof, EgressVerifier, NotificationSink};
use crate::protocol::{CostSource, ToolOutcome, ToolRequest};
use crate::search::adapter::ExaClient;
use crate::search::cache::{L1SearchCache, SearchCacheStore};
use crate::web::adapter::FirecrawlClient;
use crate::web::jobs::JobRegistry;
use crate::web::url::AddressResolver;

/// Gateway limits. Grants may lower these values but never raise them.
#[derive(Debug, Clone)]
pub struct WebToolsLimits {
    /// Approval lifetime.
    pub approval_ttl_ms: u64,
    /// Gateway crawl handle lifetime, below Firecrawl's one hour.
    pub job_ttl_ms: u64,
    /// Short idempotency replay window for reads and maps.
    pub idempotency_ttl_ms: u64,
    /// Maximum retained idempotency entries.
    pub max_idempotency_entries: usize,
    /// Hard inline read cap.
    pub max_inline_bytes: usize,
    /// Hard artifact cap.
    pub max_artifact_bytes: usize,
    /// Hard link cap.
    pub max_links: u16,
    /// Hard batch URL cap.
    pub max_batch_urls: u8,
    /// Hard crawl page cap.
    pub max_crawl_pages: u16,
    /// Hard crawl depth cap.
    pub max_crawl_depth: u8,
    /// Hard query count per run.
    pub max_queries_per_run: u32,
    /// Hard deep count per run.
    pub max_deep_calls_per_run: u32,
    /// Maximum results per search call; grants may lower it.
    pub max_results: u8,
    /// Maximum top-level properties in a deep output schema.
    pub max_schema_properties: usize,
    /// Maximum JSON Schema nesting depth.
    pub max_schema_depth: usize,
    /// Batch status poll attempts.
    pub batch_poll_attempts: u32,
    /// Delay between batch status polls.
    pub batch_poll_delay_ms: u64,
    /// Total batch wait budget.
    pub batch_timeout_ms: u64,
}

impl Default for WebToolsLimits {
    fn default() -> Self {
        Self {
            approval_ttl_ms: 5 * 60 * 1_000,
            job_ttl_ms: 55 * 60 * 1_000,
            idempotency_ttl_ms: 5 * 60 * 1_000,
            max_idempotency_entries: 1_024,
            max_inline_bytes: 100 * 1024,
            max_artifact_bytes: 50 * 1024 * 1024,
            max_links: 500,
            max_batch_urls: 50,
            max_crawl_pages: 200,
            max_crawl_depth: 4,
            max_queries_per_run: 20,
            max_deep_calls_per_run: 1,
            max_results: 10,
            max_schema_properties: 10,
            max_schema_depth: 2,
            batch_poll_attempts: 120,
            batch_poll_delay_ms: 250,
            batch_timeout_ms: 30_000,
        }
    }
}

/// The public-web slice of the Sheeps `ToolGateway`.
#[async_trait]
pub trait ToolGateway {
    /// Authorize, budget, audit, and dispatch one model-facing call.
    async fn invoke(
        &mut self,
        principal: &Principal,
        call: ToolCall,
        meta: RequestMeta,
    ) -> ToolResult<ToolOutcome>;

    /// Tools visible to this principal after grant and class filtering.
    fn catalog(&self, principal: &Principal) -> Vec<ToolDescriptor>;
}

/// Gateway implementation. Provider clients and keys stay behind this boundary.
pub struct WebToolsGateway {
    exa: ExaClient,
    firecrawl: FirecrawlClient,
    clock: Arc<dyn Clock + Send + Sync>,
    ledger: Arc<dyn AuditLedger>,
    l1: L1SearchCache,
    l2: Box<dyn SearchCacheStore>,
    artifacts: Arc<dyn ArtifactSink>,
    resolver: Arc<dyn AddressResolver>,
    notifier: Arc<dyn NotificationSink>,
    egress: Arc<dyn EgressVerifier>,
    egress_proof: EgressProof,
    approvals: ApprovalLedger,
    accounting: Arc<dyn AccountingStore>,
    jobs: JobRegistry,
    idempotency: BTreeMap<String, IdempotentEntry>,
    policy_version: u64,
    limits: WebToolsLimits,
}

impl WebToolsGateway {
    /// Construct a gateway. Every dependency is injected explicitly, including
    /// the audit/pending ledger and the canonical accounting. Accounting is
    /// the only source of budget and quota state; there is no local fallback.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        exa: ExaClient,
        firecrawl: FirecrawlClient,
        clock: Arc<dyn Clock + Send + Sync>,
        ledger: Arc<dyn AuditLedger>,
        cache: Box<dyn SearchCacheStore>,
        artifacts: Arc<dyn ArtifactSink>,
        resolver: Arc<dyn AddressResolver>,
        notifier: Arc<dyn NotificationSink>,
        egress: Arc<dyn EgressVerifier>,
        egress_proof: EgressProof,
        accounting: Arc<dyn AccountingStore>,
    ) -> Self {
        Self {
            exa,
            firecrawl,
            clock,
            ledger,
            l1: L1SearchCache::new(),
            l2: cache,
            artifacts,
            resolver,
            notifier,
            egress,
            egress_proof,
            approvals: ApprovalLedger::default(),
            accounting,
            jobs: JobRegistry::default(),
            idempotency: BTreeMap::new(),
            policy_version: 1,
            limits: WebToolsLimits::default(),
        }
    }

    /// Replace hard limits.
    pub fn with_limits(mut self, limits: WebToolsLimits) -> Self {
        self.limits = limits;
        self
    }

    /// Set the policy version bound into approvals and audit.
    pub const fn with_policy_version(mut self, version: u64) -> Self {
        self.policy_version = version;
        self
    }

    /// Record one trusted human confirmation. Returns `Some(proof)` only once
    /// the full confirmation set for the class is satisfied.
    pub fn confirm(
        &mut self,
        principal: &Principal,
        request: &ApprovalRequest,
        confirmation: &Confirmation,
    ) -> ToolResult<Option<ApprovalProof>> {
        self.approvals
            .confirm(principal, request, confirmation, self.clock.now())
    }

    /// Single-confirmation shorthand for `a2` gates.
    pub fn approve(
        &mut self,
        principal: &Principal,
        request: &ApprovalRequest,
        step_up: bool,
    ) -> ToolResult<ApprovalProof> {
        self.confirm(principal, request, &Confirmation::new("pastor", step_up))?
            .ok_or(ToolError::SecondConfirmationRequired)
    }

    #[allow(clippy::too_many_arguments)]
    fn authorize(
        &mut self,
        principal: &Principal,
        request: &ToolRequest,
        class: ApprovalClass,
        grant_version: u64,
        details: Vec<(String, String)>,
        meta: RequestMeta,
        now: Timestamp,
    ) -> ToolResult<Authorization> {
        if !class.needs_human() {
            if meta.approval.is_some() {
                return Err(ToolError::InvalidRequest("approval"));
            }
            return Ok(Authorization::Proceed(false));
        }
        let op_hash = ContentHash::compute_json(&(
            request.name(),
            request,
            &principal.workspace_id,
            principal.bot_id,
            principal.run_id,
            self.policy_version,
            grant_version,
        ))
        .map_err(|_| ToolError::Internal("approval_hash"))?;
        let expires_at = meta
            .approval
            .as_ref()
            .map(|proof| proof.expires_at)
            .unwrap_or_else(|| {
                Timestamp::from_millis(now.as_millis().saturating_add(self.limits.approval_ttl_ms))
            });
        let approval = ApprovalRequest {
            tool: request.name().to_owned(),
            class,
            op_hash,
            workspace_id: principal.workspace_id.clone(),
            bot_id: principal.bot_id,
            run_id: principal.run_id,
            policy_version: self.policy_version,
            grant_version,
            expires_at,
            headline: format!(
                "Approve {} for workspace {}",
                request.name(),
                principal.workspace_id
            ),
            details,
        };
        if let Some(proof) = meta.approval {
            self.approvals.consume(principal, &approval, &proof, now)?;
            Ok(Authorization::Proceed(true))
        } else {
            self.approvals.issue(approval.clone());
            Ok(Authorization::NeedsApproval(approval))
        }
    }

    fn idempotent_get(&mut self, key: &str, now: Timestamp) -> Option<ToolOutcome> {
        idempotent_get_from(
            &mut self.idempotency,
            key,
            now,
            self.limits.idempotency_ttl_ms,
        )
    }

    fn idempotent_put(&mut self, key: String, outcome: ToolOutcome, now: Timestamp) {
        idempotent_put_into(
            &mut self.idempotency,
            key,
            outcome,
            now,
            self.limits.idempotency_ttl_ms,
            self.limits.max_idempotency_entries,
        );
    }
}

fn idempotent_get_from(
    entries: &mut BTreeMap<String, IdempotentEntry>,
    key: &str,
    now: Timestamp,
    ttl_ms: u64,
) -> Option<ToolOutcome> {
    let expired = entries
        .get(key)
        .is_some_and(|entry| now.duration_since(entry.created_at).unwrap_or(0) > ttl_ms);
    if expired {
        entries.remove(key);
        return None;
    }
    entries.get(key).map(|entry| entry.outcome.clone())
}

fn idempotent_put_into(
    entries: &mut BTreeMap<String, IdempotentEntry>,
    key: String,
    outcome: ToolOutcome,
    now: Timestamp,
    ttl_ms: u64,
    max_entries: usize,
) {
    entries.retain(|_, entry| now.duration_since(entry.created_at).unwrap_or(0) <= ttl_ms);
    if max_entries == 0 {
        entries.clear();
        return;
    }
    let limit = if entries.contains_key(&key) {
        max_entries
    } else {
        max_entries.saturating_sub(1)
    };
    while entries.len() > limit {
        let Some(oldest_key) = entries
            .iter()
            .filter(|(existing_key, _)| *existing_key != &key)
            .min_by_key(|(existing_key, entry)| (entry.created_at.as_millis(), *existing_key))
            .map(|(existing_key, _)| existing_key.clone())
        else {
            break;
        };
        entries.remove(&oldest_key);
    }
    entries.insert(
        key,
        IdempotentEntry {
            outcome,
            created_at: now,
        },
    );
}

#[derive(Debug)]
enum Authorization {
    Proceed(bool),
    NeedsApproval(ApprovalRequest),
}

#[derive(Debug, Clone)]
struct IdempotentEntry {
    outcome: ToolOutcome,
    created_at: Timestamp,
}

#[derive(Debug, Default)]
pub(crate) struct AuditDraft {
    pub(crate) tool: String,
    pub(crate) family: Option<Family>,
    pub(crate) provider: Option<Provider>,
    pub(crate) region: Option<crate::authorization::SearchRegion>,
    pub(crate) query_hash: Option<ContentHash>,
    pub(crate) query_length: Option<u32>,
    pub(crate) query_redactions: Vec<String>,
    pub(crate) url_digests: Vec<ContentHash>,
    pub(crate) origins: Vec<String>,
    pub(crate) request_id: Option<String>,
    pub(crate) cost_estimated_usd_micros: u64,
    pub(crate) cost_actual_usd_micros: u64,
    pub(crate) cost_source: CostSource,
    pub(crate) cache_hit: Option<CacheLayer>,
    pub(crate) stale: bool,
    pub(crate) degraded: bool,
    pub(crate) pages_requested: u32,
    pub(crate) pages_done: u32,
    pub(crate) job_handle: Option<String>,
    pub(crate) artifact_id: Option<String>,
    pub(crate) egress_proof_digest: Option<ContentHash>,
    pub(crate) approval_proof_digest: Option<ContentHash>,
    pub(crate) input_digest: Option<ContentHash>,
    pub(crate) notification_key: Option<String>,
    pub(crate) pending_key: Option<String>,
    pub(crate) grant_version: u64,
    pub(crate) error_code: Option<String>,
}

impl AuditDraft {
    fn for_call(call: &ToolCall) -> Self {
        let family = if call.name.starts_with("search.") {
            Some(Family::Search)
        } else if call.name.starts_with("web.") {
            Some(Family::Web)
        } else {
            None
        };
        Self {
            tool: call.name.clone(),
            family,
            cost_source: CostSource::NotBilled,
            ..Self::default()
        }
    }
}

#[async_trait]
impl ToolGateway for WebToolsGateway {
    async fn invoke(
        &mut self,
        principal: &Principal,
        call: ToolCall,
        meta: RequestMeta,
    ) -> ToolResult<ToolOutcome> {
        let now = self.clock.now();
        // The ledger owns the recovery flag and closes intents left open by a
        // previous process before anything new is dispatched.
        self.ledger.recover(now)?;
        // The name is validated before any audit event is emitted. An unknown
        // name never reaches the audit sink with an attacker-controlled tool
        // string.
        if !call.name.starts_with("search.") && !call.name.starts_with("web.") {
            return Err(ToolError::InvalidToolName);
        }
        if SearchTool::parse(&call.name).is_err() && WebTool::parse(&call.name).is_err() {
            return Err(ToolError::InvalidToolName);
        }
        let mut draft = AuditDraft::for_call(&call);
        let request = match ToolRequest::parse(&call) {
            Ok(request) => request,
            Err(error) => {
                draft.error_code = Some(error.code().to_owned());
                return self
                    .settle(principal, draft, ApprovalClass::A0, Err(error))
                    .await;
            }
        };
        draft.tool = request.name().to_owned();
        // Prune expired approvals on every call so stale gates cannot be replayed.
        self.approvals.prune(now);
        let (family, grant_version, base_class, granted) = match &request {
            ToolRequest::SearchQuery(_)
            | ToolRequest::SearchDeep(_)
            | ToolRequest::SearchStatus(_)
            | ToolRequest::SearchCachePurge(_) => {
                let tool = SearchTool::parse(request.name())?;
                let class = tool.class_for(principal.search.data_class);
                (
                    Family::Search,
                    principal.search.version,
                    class,
                    principal.search.tools.contains(&tool),
                )
            }
            _ => {
                let tool = WebTool::parse(request.name())?;
                (
                    Family::Web,
                    principal.web.version,
                    tool.base_class(),
                    principal.web.tools.contains(&tool),
                )
            }
        };
        draft.family = Some(family);
        draft.grant_version = grant_version;
        if !granted {
            let error = ToolError::Scope;
            draft.error_code = Some(error.code().to_owned());
            return self.settle(principal, draft, base_class, Err(error)).await;
        }
        let ceiling = match family {
            Family::Search => principal.search.max_class,
            Family::Web => principal.web.max_class,
        };
        if !base_class.fits(ceiling) {
            let error = ToolError::Scope;
            draft.error_code = Some(error.code().to_owned());
            return self.settle(principal, draft, base_class, Err(error)).await;
        }
        let result = match family {
            Family::Search => {
                self.invoke_search(principal, request, meta, &mut draft, now)
                    .await
            }
            Family::Web => {
                self.invoke_web(principal, request, meta, &mut draft, now)
                    .await
            }
        };
        let class = match &result {
            Ok((_, class, _)) => *class,
            Err(_) => base_class,
        };
        let result = result.map(|(outcome, _, approved)| (outcome, approved));
        self.settle(principal, draft, class, result).await
    }

    fn catalog(&self, principal: &Principal) -> Vec<ToolDescriptor> {
        let mut tools = Vec::new();
        for tool in SearchTool::ALL {
            if !principal.search.tools.contains(&tool) {
                continue;
            }
            let class = tool.class_for(principal.search.data_class);
            if class.fits(principal.search.max_class) {
                tools.push(ToolDescriptor::search(tool, class));
            }
        }
        for tool in WebTool::ALL {
            if principal.web.tools.contains(&tool)
                && tool.base_class().fits(principal.web.max_class)
            {
                tools.push(ToolDescriptor::web(tool));
            }
        }
        tools
    }
}

impl WebToolsGateway {
    /// Durably record the intent for every class that has an external effect.
    /// The final event recorded by `settle` reconciles this entry.
    async fn begin_pending(
        &mut self,
        principal: &Principal,
        draft: &mut AuditDraft,
        class: ApprovalClass,
    ) -> ToolResult<()> {
        // A random ULID is persisted with the intent, so keys never collide
        // across restarts or across runs sharing one ledger. The event and the
        // intent commit in one transaction: neither can exist without the other.
        let key = format!("pend_{}", Ulid::new());
        let pending = self.audit_event(principal, draft, class, AuditDecision::Pending, None, 0);
        self.ledger.begin(&key, &pending, self.clock.now())?;
        draft.pending_key = Some(key);
        Ok(())
    }

    fn audit_event(
        &self,
        principal: &Principal,
        draft: &AuditDraft,
        class: ApprovalClass,
        decision: AuditDecision,
        error_code: Option<String>,
        result_bytes: u64,
    ) -> AuditEvent {
        AuditEvent {
            occurred_at: self.clock.now(),
            tool: draft.tool.clone(),
            family: draft.family.unwrap_or(Family::Search),
            class,
            decision,
            error_code,
            bot_id: principal.bot_id,
            run_id: principal.run_id,
            workspace_id: principal.workspace_id.clone(),
            provider: draft.provider,
            region: draft.region,
            query_hash: draft.query_hash,
            query_length: draft.query_length,
            query_redactions: draft.query_redactions.clone(),
            url_digests: draft.url_digests.clone(),
            origins: draft.origins.clone(),
            request_id: draft.request_id.clone(),
            cost_estimated_usd_micros: draft.cost_estimated_usd_micros,
            cost_actual_usd_micros: draft.cost_actual_usd_micros,
            cost_source: draft.cost_source,
            cache_hit: draft.cache_hit,
            stale: draft.stale,
            degraded: draft.degraded,
            pages_requested: draft.pages_requested,
            pages_done: draft.pages_done,
            job_handle: draft.job_handle.clone(),
            artifact_id: draft.artifact_id.clone(),
            result_bytes,
            egress_proof_digest: draft.egress_proof_digest,
            approval_proof_digest: draft.approval_proof_digest,
            input_digest: draft.input_digest,
            notification_key: draft.notification_key.clone(),
            policy_version: self.policy_version,
            grant_version: draft.grant_version,
        }
    }

    async fn settle(
        &mut self,
        principal: &Principal,
        mut draft: AuditDraft,
        class: ApprovalClass,
        result: ToolResult<(ToolOutcome, bool)>,
    ) -> ToolResult<ToolOutcome> {
        let (decision, error_code, result_bytes) = match &result {
            Ok((ToolOutcome::NeedsApproval(_), _)) => (
                AuditDecision::NeedsApproval,
                draft.error_code.clone(),
                outcome_bytes(&result),
            ),
            Ok((_outcome, approved)) => {
                let decision = if *approved {
                    AuditDecision::Approved
                } else if class == ApprovalClass::A1 {
                    AuditDecision::Notified
                } else {
                    AuditDecision::Allowed
                };
                (decision, draft.error_code.clone(), outcome_bytes(&result))
            }
            Err(error) => {
                draft.error_code = Some(error.code().to_owned());
                (AuditDecision::Denied, draft.error_code.clone(), 0)
            }
        };
        let event = self.audit_event(principal, &draft, class, decision, error_code, result_bytes);
        // The final event and the removal of its intent are one transaction:
        // a failure here cannot leave a duplicate final event on restart.
        if let Some(key) = draft.pending_key.take() {
            if let Err(error) = self.ledger.finish(&key, &event) {
                // The effect may already have happened and the intent is still
                // open: force the next invocation to close it as interrupted.
                self.ledger.invalidate_recovery();
                return Err(error);
            }
        } else {
            self.ledger.record(event)?;
        }
        match result {
            Ok((outcome, _)) => Ok(outcome),
            Err(error) => Err(error),
        }
    }
}

fn outcome_bytes(result: &ToolResult<(ToolOutcome, bool)>) -> u64 {
    result
        .as_ref()
        .ok()
        .and_then(|(outcome, _)| serde_json::to_vec(outcome).ok())
        .map_or(0, |bytes| bytes.len() as u64)
}

pub(crate) fn age_secs(now: Timestamp, then: Timestamp) -> u64 {
    now.duration_since(then).unwrap_or(0) / 1_000
}

pub(crate) fn search_timeout(lite: bool, deep: bool) -> Duration {
    if deep {
        Duration::from_secs(30)
    } else if lite {
        Duration::from_secs(5)
    } else {
        Duration::from_secs(12)
    }
}

/// Length of a per-minute sliding window, in milliseconds.
const MINUTE_MS: u64 = 60_000;
/// Length of the store-wide provider window, in milliseconds.
const SECOND_MS: u64 = 1_000;
/// Search calls one bot may make per minute.
pub(crate) const SEARCH_MINUTE_LIMIT: u64 = 20;
/// Exa team calls per second across every bot in the store.
pub(crate) const PROVIDER_SECOND_LIMIT: u64 = 25;

/// Accounting identity of the trusted execution. Never taken from arguments.
pub(crate) fn accounting_identity(principal: &Principal) -> AccountingIdentity {
    AccountingIdentity {
        workspace_id: principal.workspace_id.clone(),
        bot_id: principal.bot_id,
        run_id: principal.run_id,
    }
}

/// UTC day, in days since the Unix epoch.
pub(crate) fn utc_day(now: Timestamp) -> u64 {
    now.as_millis() / 86_400_000
}

/// A fresh coordinator-generated operation ID. It is persisted before any
/// dispatch and never reused, so a repeated ID is a collision, not a retry.
pub(crate) fn new_operation_id() -> String {
    format!("op_{}", Ulid::new())
}

/// Start of the one-minute window ending at `now`.
pub(crate) fn minute_window(now: Timestamp) -> u64 {
    now.as_millis().saturating_sub(MINUTE_MS)
}

/// Start of the one-second window ending at `now`.
pub(crate) fn second_window(now: Timestamp) -> u64 {
    now.as_millis().saturating_sub(SECOND_MS)
}

/// One quota counter increment with its scope, window and limit.
pub(crate) fn quota_dimension(
    counter: &str,
    scope: QuotaScope,
    window_start_ms: u64,
    amount: u64,
    limit: u64,
) -> QuotaDimension {
    QuotaDimension {
        counter: counter.to_owned(),
        scope,
        window_start_ms,
        amount,
        limit,
    }
}

/// Saturating narrowing for counters that outcomes expose as `u32`.
pub(crate) fn saturating_u32(value: u64) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

/// Maps accounting refusals to the gateway's stable error codes. Every one of
/// them is returned before any provider dispatch.
pub(crate) fn accounting_error(error: AccountingError) -> ToolError {
    match error {
        AccountingError::RunLimit => ToolError::Budget("run"),
        AccountingError::DailyLimit => ToolError::Budget("day"),
        AccountingError::QuotaLimit(counter) => quota_error(&counter),
        _ => ToolError::Budget("accounting"),
    }
}

fn quota_error(counter: &str) -> ToolError {
    match counter {
        SEARCH_QUERY_CALLS => ToolError::Quota("query_calls"),
        SEARCH_DEEP_CALLS => ToolError::Quota("deep_calls"),
        SEARCH_MINUTE_CALLS => ToolError::RateLimit("sheep_search_minute"),
        PROVIDER_SECOND_CALLS => ToolError::RateLimit("exa_team_second"),
        WEB_PAGES => ToolError::Quota("web_pages"),
        WEB_CRAWL_JOBS => ToolError::Quota("crawl_jobs"),
        WEB_MINUTE_REQUESTS => ToolError::RateLimit("sheep_web_minute"),
        _ => ToolError::Quota("accounting"),
    }
}

impl WebToolsGateway {
    /// Debit quota counters in one atomic accounting operation. Nothing is
    /// dispatched unless this returns `Ok`.
    pub(crate) fn debit_quota(
        &self,
        principal: &Principal,
        operation_id: &str,
        now: Timestamp,
        dimensions: Vec<QuotaDimension>,
    ) -> ToolResult<()> {
        self.accounting
            .debit(&QuotaDebit {
                identity: accounting_identity(principal),
                operation_id: operation_id.to_owned(),
                occurred_at_ms: now.as_millis(),
                dimensions,
            })
            .map_err(accounting_error)
    }

    /// Release a reservation only when its provider charge is known to be
    /// absent. A failed release leaves the reservation in place, which can
    /// only over-count spend; the original error is what the caller reports.
    pub(crate) fn release_if_uncharged(
        &self,
        identity: &AccountingIdentity,
        operation_id: &str,
        may_have_charged: bool,
    ) {
        if !may_have_charged {
            let _ = self.accounting.release(identity, operation_id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::CachePurgeOutcome;

    fn sample_outcome(purged_entries: u64) -> ToolOutcome {
        ToolOutcome::CachePurged(CachePurgeOutcome {
            workspace_id: "ws".into(),
            purged_entries,
        })
    }

    #[test]
    fn idempotency_ttl_respects_subsecond_precision() {
        let mut entries = BTreeMap::new();
        let created_at = Timestamp::from_millis(1_000);
        idempotent_put_into(
            &mut entries,
            "k1".into(),
            sample_outcome(1),
            created_at,
            500,
            8,
        );

        assert!(
            idempotent_get_from(&mut entries, "k1", Timestamp::from_millis(1_500), 500).is_some(),
            "entry must remain valid at exact sub-second TTL boundary"
        );
        assert!(
            idempotent_get_from(&mut entries, "k1", Timestamp::from_millis(1_501), 500).is_none(),
            "entry must expire 1ms after sub-second TTL without waiting for a full second"
        );
        assert!(!entries.contains_key("k1"));
    }

    #[test]
    fn idempotency_evicts_oldest_entries_at_capacity() {
        let mut entries = BTreeMap::new();
        idempotent_put_into(
            &mut entries,
            "k1".into(),
            sample_outcome(1),
            Timestamp::from_millis(100),
            5_000,
            2,
        );
        idempotent_put_into(
            &mut entries,
            "k2".into(),
            sample_outcome(2),
            Timestamp::from_millis(200),
            5_000,
            2,
        );
        idempotent_put_into(
            &mut entries,
            "k3".into(),
            sample_outcome(3),
            Timestamp::from_millis(300),
            5_000,
            2,
        );

        assert_eq!(entries.len(), 2);
        assert!(!entries.contains_key("k1"), "oldest entry must be evicted");
        assert!(entries.contains_key("k2"));
        assert!(entries.contains_key("k3"));

        // Updating an existing key at capacity must not evict the other entry.
        idempotent_put_into(
            &mut entries,
            "k2".into(),
            sample_outcome(20),
            Timestamp::from_millis(400),
            5_000,
            2,
        );
        assert_eq!(entries.len(), 2);
        assert!(entries.contains_key("k2"));
        assert!(entries.contains_key("k3"));

        // Zero capacity retains nothing.
        idempotent_put_into(
            &mut entries,
            "k4".into(),
            sample_outcome(4),
            Timestamp::from_millis(500),
            5_000,
            0,
        );
        assert!(entries.is_empty());
    }
}
