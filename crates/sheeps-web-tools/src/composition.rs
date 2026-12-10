//! Fail-closed composition for the public-web tool families.
//!
//! Production construction requires a runtime [`VerifiedEgressCell`] proving
//! local Firecrawl/Exa egress confinement (network namespace, loopback proxy,
//! local/private Firecrawl endpoint, exact `OriginAllowlist` + execution
//! binding, and `FIRECRAWL_CLOUD=off`). Accounting is the canonical Store
//! adapter, injected through [`CompositionBuilder::accounting`].
//!
//! This module does **not** wire anything into the `sheeps` binary. It turns
//! the conventions documented in `docs/architecture/web-research.md` into
//! typed, fail-closed constructors that a composition root can call once it
//! has opened durable stores, loaded credentials, and verified the web cell.
//!
//! Every dependency is mandatory. [`CompositionBuilder`] starts empty and has
//! no in-memory defaults; [`WebToolsComposition::new`] refuses to build when a
//! dependency is missing or inconsistent. In particular:
//!
//! - the audit sink and the pending-intent store are the same durable SQLite
//!   ledger ([`DurableAudit`]), so a `Pending` event and its intent commit in
//!   one transaction;
//! - the L2/L3 cache, artifact store, resolver, and notification sink are
//!   explicitly injected production implementations, not test doubles;
//! - credentials are loaded once into [`WebToolsSecrets`] and never rendered
//!   into logs, audit events, or the database;
//! - the effective run's [`WebGrant`] feeds the proxy's [`OriginAllowlist`]
//!   through [`GrantBoundProxy::from_allowlist`], so a redirect or discovered
//!   link cannot turn a narrow grant into arbitrary public egress;
//! - Exa is reached only through the same proxy, and only when the run may call
//!   `search.*`; its origin is then the single provider entry in the allowlist.
//!   Firecrawl Local is reached only on its loopback endpoint.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use secrecy::SecretString;
use sheeps_core::hash::ContentHash;
use sheeps_core::ports::Clock;
use sheeps_core::time::Timestamp;

use crate::artifact::LocalArtifactStore;
use crate::audit::{AuditEvent, AuditLedger, AuditSink, SqliteAuditLedger};
use crate::authorization::{ContentTaint, Principal, SearchRegion, WebGrant};
use crate::clock::SystemClock;
use crate::egress::{
    Dialer, EgressProxy, OriginAllowlist, ProxyEgressVerifier, TcpDialer, VerifiedEgressCell,
};
use crate::error::{ToolError, ToolResult};
use crate::gateway::{WebToolsGateway, WebToolsLimits};
use crate::http::ReqwestTransport;
use crate::ports::{EgressProof, EgressVerifier, NotificationSink};
use crate::search::{ExaClient, RetryPolicy, SqliteSearchCacheStore};
use crate::secrets::{
    EXA_API_KEY_ENV, FIRECRAWL_CLOUD_ENV, FIRECRAWL_TOKEN_ENV, load_secret,
    require_firecrawl_cloud_off,
};
use crate::web::url::AddressResolver;
use crate::web::{FirecrawlClient, SystemResolver};
use sheeps_core::accounting::AccountingStore;

/// Provider credentials, loaded once from operator-controlled sources.
///
/// This type is deliberately not serializable and its `Debug` never renders
/// the values. Callers receive a [`SecretString`] reference only for adapter
/// construction; no raw key is stored in a gateway, audit event, or database.
pub struct WebToolsSecrets {
    exa_key: SecretString,
    firecrawl_token: SecretString,
    firecrawl_cloud_off: bool,
}

impl WebToolsSecrets {
    /// Load both credentials and require `FIRECRAWL_CLOUD=off`.
    ///
    /// `lookup` reads the environment; production passes
    /// `|name| std::env::var(name).ok()`, tests pass a closure so no
    /// process-global state is touched. Each credential comes from the named
    /// environment variable *or* one `0600` private file, never both. An
    /// absent cloud switch is refused: Firecrawl forwards unknown routes to
    /// its cloud unless the switch says otherwise.
    pub fn load(
        lookup: impl Fn(&str) -> Option<String>,
        exa_file: Option<&Path>,
        firecrawl_file: Option<&Path>,
    ) -> ToolResult<Self> {
        let exa_key = load_secret(EXA_API_KEY_ENV, exa_file, &lookup)?;
        let firecrawl_token = load_secret(FIRECRAWL_TOKEN_ENV, firecrawl_file, &lookup)?;
        require_firecrawl_cloud_off(lookup(FIRECRAWL_CLOUD_ENV).as_deref())?;
        Ok(Self {
            exa_key,
            firecrawl_token,
            firecrawl_cloud_off: true,
        })
    }

    /// Load from the real process environment with no file sources.
    pub fn from_environment() -> ToolResult<Self> {
        Self::load(|name| std::env::var(name).ok(), None, None)
    }

    /// Exa key, wrapped so that formatting never reveals it.
    pub fn exa_key(&self) -> &SecretString {
        &self.exa_key
    }

    /// Firecrawl Local token, wrapped so that formatting never reveals it.
    pub fn firecrawl_token(&self) -> &SecretString {
        &self.firecrawl_token
    }

    /// Whether `FIRECRAWL_CLOUD=off` was verified when loading these secrets.
    pub fn is_firecrawl_cloud_off(&self) -> bool {
        self.firecrawl_cloud_off
    }
}

impl fmt::Debug for WebToolsSecrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebToolsSecrets")
            .field("exa_key", &"<redacted>")
            .field("firecrawl_token", &"<redacted>")
            .finish()
    }
}

/// One durable store serving both the audit sink and the pending-intent store.
///
/// Splitting these roles into two stores would allow an orphan `Pending` event
/// or a final event without its intent removal, so composition accepts one
/// object that implements [`AuditLedger`] and [`AuditSink`]. The ledger itself
/// stores pending intents transactionally; no second pending-store port exists.
#[derive(Clone)]
pub struct DurableAudit {
    ledger: Arc<SqliteAuditLedger>,
}

impl DurableAudit {
    /// Open or create the durable ledger at `path`. There is no in-memory
    /// constructor here: production audit must survive a process restart.
    pub fn open(path: impl AsRef<Path>) -> ToolResult<Self> {
        let path = crate::sqlite_path::private_file(path.as_ref()).map_err(|_| ToolError::Audit)?;
        Ok(Self {
            ledger: Arc::new(SqliteAuditLedger::open(path)?),
        })
    }

    /// Shared ledger, for chain verification and external anchor checks.
    pub fn ledger(&self) -> Arc<SqliteAuditLedger> {
        Arc::clone(&self.ledger)
    }
}

impl AuditLedger for DurableAudit {
    fn record(&self, event: AuditEvent) -> ToolResult<()> {
        self.ledger.record(event)
    }

    fn begin(&self, key: &str, event: &AuditEvent, now: Timestamp) -> ToolResult<()> {
        self.ledger.begin(key, event, now)
    }

    fn finish(&self, key: &str, event: &AuditEvent) -> ToolResult<()> {
        self.ledger.finish(key, event)
    }

    fn recover(&self, now: Timestamp) -> ToolResult<usize> {
        self.ledger.recover(now)
    }

    fn invalidate_recovery(&self) {
        self.ledger.invalidate_recovery();
    }
}

#[async_trait]
impl AuditSink for DurableAudit {
    async fn record(&self, event: AuditEvent) -> ToolResult<()> {
        AuditLedger::record(self.ledger.as_ref(), event)
    }
}

/// A CONNECT proxy bound to the exact origins of one effective `WebGrant`.
///
/// This is the production caller of [`OriginAllowlist::from_grant`]. The
/// gateway validates each URL against the same grant; the proxy rechecks the
/// origin at connect time, so a provider redirect cannot escape it.
pub struct GrantBoundProxy {
    proxy: Arc<EgressProxy>,
    allowlist: OriginAllowlist,
}

impl GrantBoundProxy {
    /// Bind a fresh proxy to one run's already validated allowlist. The
    /// allowlist itself refuses empty sets and invalid origins, so this step
    /// cannot widen it.
    fn from_allowlist(
        allowlist: OriginAllowlist,
        cell_digest: ContentHash,
        execution_digest: ContentHash,
        resolver: Arc<dyn AddressResolver>,
        dialer: Arc<dyn Dialer>,
    ) -> Self {
        let proxy = Arc::new(EgressProxy::new(
            cell_digest,
            execution_digest,
            resolver,
            dialer,
            allowlist.clone(),
        ));
        Self { proxy, allowlist }
    }

    /// Exact canonical origins this proxy may tunnel to.
    pub fn allowlist(&self) -> &OriginAllowlist {
        &self.allowlist
    }

    /// The proxy instance the cell serves on its loopback endpoint.
    pub fn proxy(&self) -> Arc<EgressProxy> {
        Arc::clone(&self.proxy)
    }
}

impl fmt::Debug for GrantBoundProxy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GrantBoundProxy")
            .field("allowlist", &self.allowlist)
            .finish()
    }
}

/// Fully constructed gateway plus the grant-bound proxy for this run.
///
/// Instances are per cell/run: a proxy bound to one grant must not be shared
/// with a different grant, because that would widen its egress allowlist.
pub struct WebToolsComposition {
    gateway: WebToolsGateway,
    grant_proxy: GrantBoundProxy,
    proof: EgressProof,
    execution: ExecutionBinding,
}

#[derive(Clone)]
struct ExecutionBinding {
    principal: Principal,
}

impl WebToolsComposition {
    /// Fail-closed constructor. Every production dependency comes from the
    /// builder, including a runtime [`VerifiedEgressCell`]; there is no implicit
    /// in-memory store or accepting verifier.
    pub fn new(builder: CompositionBuilder) -> ToolResult<Self> {
        let deps = builder.seal()?;
        if !deps.secrets.is_firecrawl_cloud_off() {
            return Err(ToolError::CloudFallback);
        }
        // The proof names the live cell the gateway will verify on every web
        // dispatch. It must be the same cell the proxy advertises.
        if deps.proof.cell_digest != deps.cell_digest {
            return Err(ToolError::EgressCellUnverified);
        }
        let allowlist = egress_allowlist(&deps.grant, &deps.principal, deps.exa_region)?;
        let execution_digest = execution_binding_digest(&deps.principal);
        if deps.proof.allowlist_digest != allowlist.digest()
            || deps.proof.execution_digest != execution_digest
        {
            return Err(ToolError::EgressCellUnverified);
        }
        if !deps.verified_cell.matches(
            &deps.proof,
            deps.cell_digest,
            allowlist.digest(),
            execution_digest,
            &deps.firecrawl_endpoint,
        ) {
            return Err(ToolError::EgressCellUnverified);
        }
        // Both provider clients are built from the proof's proxy or loopback
        // endpoint. No constructor in this path opens a direct public route.
        let exa = match deps.exa_endpoint {
            Some(endpoint) => ExaClient::with_endpoint(
                deps.exa_region,
                endpoint,
                deps.secrets.exa_key,
                Arc::new(ReqwestTransport::loopback_engine()?),
                RetryPolicy::default(),
            )?,
            None => {
                ExaClient::via_egress_proxy(deps.exa_region, deps.secrets.exa_key, &deps.proof)?
            }
        };
        let firecrawl =
            FirecrawlClient::new(deps.firecrawl_endpoint, deps.secrets.firecrawl_token)?;
        let grant_proxy = GrantBoundProxy::from_allowlist(
            allowlist,
            deps.cell_digest,
            execution_digest,
            Arc::clone(&deps.resolver),
            Arc::new(TcpDialer),
        );
        let gateway = WebToolsGateway::new(
            exa,
            firecrawl,
            deps.clock,
            Arc::new(deps.ledger),
            Box::new(deps.cache),
            deps.artifacts,
            Arc::clone(&deps.resolver),
            deps.notifier,
            deps.egress,
            deps.proof.clone(),
            deps.accounting,
        )
        .with_policy_version(deps.policy_version)
        .with_limits(deps.limits);
        Ok(Self {
            gateway,
            grant_proxy,
            proof: deps.proof,
            execution: ExecutionBinding {
                principal: deps.principal,
            },
        })
    }

    /// Authorized gateway. Provider keys and cells stay behind it.
    pub fn gateway(&self) -> &WebToolsGateway {
        &self.gateway
    }

    /// Invoke only for the exact bot/run/workspace and web grant bound at
    /// composition time. Divergent identities or grants are refused before
    /// the gateway can verify or dispatch any request.
    pub async fn invoke(
        &mut self,
        principal: &Principal,
        call: crate::authorization::ToolCall,
        meta: crate::authorization::RequestMeta,
    ) -> ToolResult<crate::protocol::ToolOutcome> {
        self.ensure_execution(principal)?;
        crate::gateway::ToolGateway::invoke(&mut self.gateway, principal, call, meta).await
    }

    /// Deliberate test mutant: dispatch through the gateway without the
    /// composition's execution-identity guard, to prove the no-dispatch test
    /// detects removal of that guard. Never compiled into production builds.
    #[cfg(test)]
    async fn invoke_without_execution_guard_for_test(
        &mut self,
        principal: &Principal,
        call: crate::authorization::ToolCall,
        meta: crate::authorization::RequestMeta,
    ) -> ToolResult<crate::protocol::ToolOutcome> {
        crate::gateway::ToolGateway::invoke(&mut self.gateway, principal, call, meta).await
    }

    /// Record a trusted human confirmation for an approval issued by this
    /// execution. Divergent principals cannot confirm another run's request.
    pub fn confirm(
        &mut self,
        principal: &Principal,
        request: &crate::authorization::ApprovalRequest,
        confirmation: &crate::authorization::Confirmation,
    ) -> ToolResult<Option<crate::authorization::ApprovalProof>> {
        self.ensure_execution(principal)?;
        self.gateway.confirm(principal, request, confirmation)
    }

    /// Single-confirmation shorthand for `a2` approval gates.
    pub fn approve(
        &mut self,
        principal: &Principal,
        request: &crate::authorization::ApprovalRequest,
        step_up: bool,
    ) -> ToolResult<crate::authorization::ApprovalProof> {
        self.ensure_execution(principal)?;
        self.gateway.approve(principal, request, step_up)
    }

    fn ensure_execution(&self, principal: &Principal) -> ToolResult<()> {
        let expected = &self.execution.principal;
        // The binding digest covers web and search taint and both effective
        // grants, so any divergence in the execution identity is refused here.
        if principal.bot_id != expected.bot_id
            || principal.run_id != expected.run_id
            || principal.workspace_id != expected.workspace_id
            || execution_binding_digest(principal) != execution_binding_digest(expected)
        {
            return Err(ToolError::Scope);
        }
        Ok(())
    }

    /// Proxy bound to the grant supplied at composition time.
    pub fn grant_proxy(&self) -> &GrantBoundProxy {
        &self.grant_proxy
    }

    /// The proxy instance to serve on the cell's loopback endpoint.
    pub fn proxy(&self) -> Arc<EgressProxy> {
        self.grant_proxy.proxy()
    }

    /// Egress proof the gateway verifies before every web dispatch.
    pub fn egress_proof(&self) -> &EgressProof {
        &self.proof
    }

    /// Construct a production composition directly from a [`LocalCellWiring`]
    /// specification after verifying egress confinement.
    pub fn wire_local_cell(wiring: LocalCellWiring) -> ToolResult<Self> {
        let builder = CompositionBuilder::wire_local_cell(wiring)?;
        Self::new(builder)
    }
}

/// Complete operator wiring inputs for constructing [`CompositionBuilder`] and
/// [`WebToolsComposition`] in `crates/sheeps` with verified local egress.
pub struct LocalCellWiring {
    /// Path to the durable SQLite audit & pending-intent ledger.
    pub audit_path: PathBuf,
    /// Path to the durable SQLite workspace-scoped search cache.
    pub cache_path: PathBuf,
    /// Directory for oversized artifact storage.
    pub artifacts_dir: PathBuf,
    /// Loaded provider credentials (`FIRECRAWL_CLOUD=off` enforced).
    pub secrets: WebToolsSecrets,
    /// Canonical accounting store (`StoreAccounting`).
    pub accounting: Arc<dyn AccountingStore>,
    /// Durable, idempotent notification sink for `a1` operations.
    pub notifier: Arc<dyn NotificationSink>,
    /// Effective run web grant.
    pub grant: WebGrant,
    /// Bound execution principal (bot, run, workspace, taints, grants).
    pub principal: Principal,
    /// Fixed Exa region.
    pub exa_region: SearchRegion,
    /// Optional operator-only loopback Exa endpoint (for local cell/fake servers).
    pub exa_endpoint: Option<String>,
    /// Local loopback or private-range Firecrawl Local endpoint.
    pub firecrawl_endpoint: String,
    /// Dedicated network namespace name for the web cell.
    pub netns: String,
    /// Loopback CONNECT proxy endpoint.
    pub proxy_endpoint: String,
    /// Cell identity digest advertised by the proxy.
    pub cell_digest: ContentHash,
    /// Optional netns root override (`None` uses `/var/run/netns`).
    pub netns_root: Option<PathBuf>,
    /// Explicit `FIRECRAWL_CLOUD` setting (must be `"off"`).
    pub firecrawl_cloud_setting: Option<String>,
    /// Optional policy version (`None` defaults to `1`).
    pub policy_version: Option<u64>,
    /// Optional operator policy limits (`None` uses conservative defaults).
    pub limits: Option<WebToolsLimits>,
}

impl fmt::Debug for WebToolsComposition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebToolsComposition")
            .field("egress_proof", &"<redacted>")
            .field("gateway", &"<configured>")
            .finish()
    }
}

/// All dependencies the composition root must supply.
///
/// `new()` starts empty. Every field used for production state is mandatory;
/// only the hard-cap values have conservative defaults, and those are policy
/// limits rather than in-memory stores.
#[derive(Default)]
pub struct CompositionBuilder {
    clock: Option<Arc<dyn Clock + Send + Sync>>,
    secrets: Option<WebToolsSecrets>,
    ledger: Option<DurableAudit>,
    cache: Option<SqliteSearchCacheStore>,
    artifacts: Option<Arc<LocalArtifactStore>>,
    resolver: Option<Arc<dyn AddressResolver>>,
    notifier: Option<Arc<dyn NotificationSink>>,
    egress: Option<Arc<dyn EgressVerifier>>,
    proof: Option<EgressProof>,
    verified_cell: Option<VerifiedEgressCell>,
    grant: Option<WebGrant>,
    principal: Option<Principal>,
    cell_digest: Option<ContentHash>,
    exa_region: Option<SearchRegion>,
    exa_endpoint: Option<String>,
    firecrawl_endpoint: Option<String>,
    policy_version: Option<u64>,
    limits: Option<WebToolsLimits>,
    accounting: Option<Arc<dyn AccountingStore>>,
}

impl CompositionBuilder {
    /// Start with no dependencies at all.
    pub fn new() -> Self {
        Self::default()
    }

    /// Inject the clock used for budgets, approvals, and audit timestamps.
    pub fn clock(mut self, clock: Arc<dyn Clock + Send + Sync>) -> Self {
        self.clock = Some(clock);
        self
    }

    /// Inject credentials loaded through [`WebToolsSecrets`].
    pub fn secrets(mut self, secrets: WebToolsSecrets) -> Self {
        self.secrets = Some(secrets);
        self
    }

    /// Inject the single durable audit sink and pending-intent store.
    pub fn ledger(mut self, ledger: DurableAudit) -> Self {
        self.ledger = Some(ledger);
        self
    }

    /// Inject the durable workspace-scoped L2/L3 search cache.
    pub fn cache(mut self, cache: SqliteSearchCacheStore) -> Self {
        self.cache = Some(cache);
        self
    }

    /// Inject the durable artifact store for oversized content.
    pub fn artifacts(mut self, artifacts: Arc<LocalArtifactStore>) -> Self {
        self.artifacts = Some(artifacts);
        self
    }

    /// Inject the resolver used for validation and connect-time rechecking.
    pub fn resolver(mut self, resolver: Arc<dyn AddressResolver>) -> Self {
        self.resolver = Some(resolver);
        self
    }

    /// Inject the operator's durable, idempotent notification sink.
    pub fn notifier(mut self, notifier: Arc<dyn NotificationSink>) -> Self {
        self.notifier = Some(notifier);
        self
    }

    /// Test-only seam. Production composition always verifies the live cell
    /// with [`crate::egress::ProxyEgressVerifier`]; no caller can substitute
    /// an accepting verifier outside test builds.
    #[cfg(test)]
    pub fn egress_verifier(mut self, egress: Arc<dyn EgressVerifier>) -> Self {
        self.egress = Some(egress);
        self
    }

    /// Inject the loopback proxy/netns proof for this cell.
    pub fn egress_proof(mut self, proof: EgressProof) -> Self {
        self.proof = Some(proof);
        self
    }

    /// Inject the runtime-verified egress confinement proof for this cell.
    pub fn verified_egress_cell(mut self, cell: VerifiedEgressCell) -> Self {
        self.verified_cell = Some(cell);
        self
    }

    /// Fix an operator-controlled loopback Exa endpoint (for local cell or
    /// fake-server wiring). When unset, Exa goes through the egress proxy.
    pub fn exa_endpoint(mut self, endpoint: impl Into<String>) -> Self {
        self.exa_endpoint = Some(endpoint.into());
        self
    }

    /// Inject the effective run grant that bounds both gateway and proxy.
    pub fn grant(mut self, grant: WebGrant) -> Self {
        self.grant = Some(grant);
        self
    }

    /// Bind the exact execution identity and its effective grants. Its web
    /// grant must match `grant(...)` exactly.
    pub fn principal(mut self, principal: Principal) -> Self {
        self.principal = Some(principal);
        self
    }

    /// Inject the cell identity digest advertised by the proxy.
    pub fn cell_digest(mut self, cell_digest: ContentHash) -> Self {
        self.cell_digest = Some(cell_digest);
        self
    }

    /// Fix the Exa region. The endpoint is derived from this value and never
    /// falls back to another region.
    pub fn exa_region(mut self, region: SearchRegion) -> Self {
        self.exa_region = Some(region);
        self
    }

    /// Fix the loopback Firecrawl Local endpoint. A remote endpoint is refused
    /// by the adapter constructor.
    pub fn firecrawl_endpoint(mut self, endpoint: impl Into<String>) -> Self {
        self.firecrawl_endpoint = Some(endpoint.into());
        self
    }

    /// Bind the policy version into approvals and audit.
    pub fn policy_version(mut self, version: u64) -> Self {
        self.policy_version = Some(version);
        self
    }

    /// Replace the hard limits with operator policy values.
    pub fn limits(mut self, limits: WebToolsLimits) -> Self {
        self.limits = Some(limits);
        self
    }

    /// Inject the canonical accounting for run budgets and quotas. The gateway
    /// reserves and debits through it before any provider dispatch.
    pub fn accounting(mut self, accounting: Arc<dyn AccountingStore>) -> Self {
        self.accounting = Some(accounting);
        self
    }

    fn seal(self) -> ToolResult<Sealed> {
        let clock = self
            .clock
            .ok_or(ToolError::InvalidRequest("composition.clock"))?;
        let secrets = self.secrets.ok_or(ToolError::SecretUnavailable)?;
        let ledger = self.ledger.ok_or(ToolError::Audit)?;
        let cache = self.cache.ok_or(ToolError::Cache)?;
        if !cache.is_durable() {
            return Err(ToolError::Cache);
        }
        let artifacts = self
            .artifacts
            .ok_or(ToolError::Artifact("composition.artifacts"))?;
        let resolver = self
            .resolver
            .ok_or(ToolError::InvalidRequest("composition.resolver"))?;
        let notifier = self.notifier.ok_or(ToolError::Notification)?;
        let proof = self.proof.ok_or(ToolError::EgressCellUnverified)?;
        let grant = self.grant.ok_or(ToolError::EgressDenied)?;
        let principal = self.principal.ok_or(ToolError::Scope)?;
        if !same_web_grant(&principal.web, &grant) {
            return Err(ToolError::Scope);
        }
        let cell_digest = self.cell_digest.ok_or(ToolError::EgressCellUnverified)?;
        let exa_region = self
            .exa_region
            .ok_or(ToolError::InvalidRequest("composition.exa_region"))?;
        let firecrawl_endpoint = self
            .firecrawl_endpoint
            .ok_or(ToolError::InvalidRequest("composition.firecrawl_endpoint"))?;
        let accounting = self
            .accounting
            .ok_or(ToolError::InvalidRequest("composition.accounting"))?;
        let verified_cell = self.verified_cell.ok_or(ToolError::EgressCellUnverified)?;
        let egress: Arc<dyn EgressVerifier> = match self.egress {
            Some(egress) => egress,
            None => Arc::new(ProxyEgressVerifier::with_netns_root(
                verified_cell.netns_root(),
            )),
        };
        Ok(Sealed {
            accounting,
            clock,
            secrets,
            ledger,
            cache,
            artifacts,
            resolver,
            notifier,
            egress,
            proof,
            verified_cell,
            grant,
            principal,
            cell_digest,
            exa_region,
            exa_endpoint: self.exa_endpoint,
            firecrawl_endpoint,
            policy_version: self.policy_version.unwrap_or(1),
            limits: self.limits.unwrap_or_default(),
        })
    }

    /// Build a fully populated [`CompositionBuilder`] for `crates/sheeps` from
    /// [`LocalCellWiring`], verifying local egress confinement up front.
    pub fn wire_local_cell(wiring: LocalCellWiring) -> ToolResult<Self> {
        let allowlist = egress_allowlist(&wiring.grant, &wiring.principal, wiring.exa_region)?;
        let execution_digest = execution_binding_digest(&wiring.principal);
        let proof = EgressProof::new(&wiring.netns, &wiring.proxy_endpoint, wiring.cell_digest)?
            .with_binding(allowlist.digest(), execution_digest);
        let cloud_setting = wiring.firecrawl_cloud_setting.as_deref();
        let verified_cell = match wiring.netns_root {
            Some(ref root) => VerifiedEgressCell::verify_with_netns_root(
                proof.clone(),
                allowlist,
                wiring.cell_digest,
                execution_digest,
                &wiring.firecrawl_endpoint,
                cloud_setting,
                root,
            )?,
            None => VerifiedEgressCell::verify(
                proof.clone(),
                allowlist,
                wiring.cell_digest,
                execution_digest,
                &wiring.firecrawl_endpoint,
                cloud_setting,
            )?,
        };
        let mut builder = Self::new()
            .clock(Arc::new(SystemClock))
            .secrets(wiring.secrets)
            .ledger(DurableAudit::open(&wiring.audit_path)?)
            .cache(SqliteSearchCacheStore::open(&wiring.cache_path)?)
            .artifacts(Arc::new(LocalArtifactStore::new(&wiring.artifacts_dir)))
            .resolver(Arc::new(SystemResolver))
            .notifier(wiring.notifier)
            .egress_proof(proof)
            .verified_egress_cell(verified_cell)
            .grant(wiring.grant)
            .principal(wiring.principal)
            .cell_digest(wiring.cell_digest)
            .exa_region(wiring.exa_region)
            .firecrawl_endpoint(wiring.firecrawl_endpoint)
            .accounting(wiring.accounting);
        if let Some(exa_endpoint) = wiring.exa_endpoint {
            builder = builder.exa_endpoint(exa_endpoint);
        }
        if let Some(version) = wiring.policy_version {
            builder = builder.policy_version(version);
        }
        if let Some(limits) = wiring.limits {
            builder = builder.limits(limits);
        }
        Ok(builder)
    }
}

/// Origins the cell's proxy may tunnel to for one run: the effective web grant,
/// plus the regional Exa origin when the run may call `search.*`. Exa requests
/// share this proxy, so its origin must be listed or the tunnel is refused. A
/// run with no search tools gets no Exa entry.
fn egress_allowlist(
    grant: &WebGrant,
    principal: &Principal,
    region: SearchRegion,
) -> ToolResult<OriginAllowlist> {
    let mut origins: Vec<String> = grant.origins.iter().cloned().collect();
    if !principal.search.tools.is_empty() {
        origins.push(region.endpoint().to_owned());
    }
    OriginAllowlist::new(origins)
}

fn same_web_grant(left: &WebGrant, right: &WebGrant) -> bool {
    left.tools == right.tools
        && left.max_class == right.max_class
        && left.origins == right.origins
        && left.allow_http == right.allow_http
        && left.max_pages_per_run == right.max_pages_per_run
        && left.max_batch_urls == right.max_batch_urls
        && left.max_crawl_pages == right.max_crawl_pages
        && left.max_crawl_depth == right.max_crawl_depth
        && left.max_inline_bytes == right.max_inline_bytes
        && left.max_artifact_bytes == right.max_artifact_bytes
        && left.max_requests_per_minute == right.max_requests_per_minute
        && left.version == right.version
}

/// Explicit stable names for enums without an `as_str` helper. These labels
/// are part of the v2 binding format and never change.
const fn taint_name(taint: ContentTaint) -> &'static str {
    match taint {
        ContentTaint::Public => "public",
        ContentTaint::PublicUntrusted => "public-untrusted",
        ContentTaint::Authenticated => "authenticated",
    }
}

const fn data_class_name(class: crate::class::DataClass) -> &'static str {
    match class {
        crate::class::DataClass::Public => "public",
        crate::class::DataClass::Internal => "internal",
        crate::class::DataClass::Confidential => "confidential",
        crate::class::DataClass::Restricted => "restricted",
    }
}

/// Stable digest the egress-cell proof must carry for this exact caller: the
/// bot, run and workspace identity, both taints, and both effective grants.
/// Every field is encoded explicitly; no serializer or fallback constant runs.
pub fn execution_binding_digest(principal: &Principal) -> ContentHash {
    let web = &principal.web;
    let search = &principal.search;
    let mut canonical = crate::canonical::Canonical::new("sheeps-web-tools/execution-binding/v2");
    canonical
        .text("bot_id", &principal.bot_id.to_string())
        .text("run_id", &principal.run_id.to_string())
        .text("workspace_id", &principal.workspace_id)
        .text("web_taint", taint_name(principal.web_taint))
        .text("search_taint", taint_name(principal.search_taint))
        .list(
            "web.tools",
            web.tools
                .iter()
                .map(|tool| tool.as_str().to_owned())
                .collect(),
        )
        .text("web.max_class", web.max_class.as_str())
        .list("web.origins", web.origins.iter().cloned().collect())
        .text("web.allow_http", &web.allow_http.to_string())
        .text("web.max_pages_per_run", &web.max_pages_per_run.to_string())
        .text("web.max_batch_urls", &web.max_batch_urls.to_string())
        .text("web.max_crawl_pages", &web.max_crawl_pages.to_string())
        .text("web.max_crawl_depth", &web.max_crawl_depth.to_string())
        .text("web.max_inline_bytes", &web.max_inline_bytes.to_string())
        .text(
            "web.max_artifact_bytes",
            &web.max_artifact_bytes.to_string(),
        )
        .text(
            "web.max_requests_per_minute",
            &web.max_requests_per_minute.to_string(),
        )
        .text("web.version", &web.version.to_string())
        .list(
            "search.tools",
            search
                .tools
                .iter()
                .map(|tool| tool.as_str().to_owned())
                .collect(),
        )
        .text("search.max_class", search.max_class.as_str())
        .text("search.region", search.region.as_str())
        .text("search.data_class", data_class_name(search.data_class))
        .text(
            "search.run_budget_micros",
            &search.run_budget_micros.to_string(),
        )
        .text(
            "search.deep_run_budget_micros",
            &search.deep_run_budget_micros.to_string(),
        )
        .text(
            "search.daily_budget_micros",
            &search.daily_budget_micros.to_string(),
        )
        .text(
            "search.max_queries_per_run",
            &search.max_queries_per_run.to_string(),
        )
        .text(
            "search.max_deep_calls_per_run",
            &search.max_deep_calls_per_run.to_string(),
        )
        .text("search.max_results", &search.max_results.to_string())
        .text(
            "search.allow_wildcard_domains",
            &search.allow_wildcard_domains.to_string(),
        )
        .text(
            "search.allow_auto_degrade",
            &search.allow_auto_degrade.to_string(),
        )
        .text("search.allow_stale", &search.allow_stale.to_string())
        .text("search.version", &search.version.to_string());
    canonical.finish()
}

struct Sealed {
    clock: Arc<dyn Clock + Send + Sync>,
    secrets: WebToolsSecrets,
    ledger: DurableAudit,
    cache: SqliteSearchCacheStore,
    artifacts: Arc<LocalArtifactStore>,
    resolver: Arc<dyn AddressResolver>,
    notifier: Arc<dyn NotificationSink>,
    egress: Arc<dyn EgressVerifier>,
    proof: EgressProof,
    verified_cell: VerifiedEgressCell,
    grant: WebGrant,
    principal: Principal,
    cell_digest: ContentHash,
    exa_region: SearchRegion,
    exa_endpoint: Option<String>,
    firecrawl_endpoint: String,
    policy_version: u64,
    limits: WebToolsLimits,
    accounting: Arc<dyn AccountingStore>,
}

#[cfg(test)]
#[path = "composition/tests.rs"]
mod tests;
