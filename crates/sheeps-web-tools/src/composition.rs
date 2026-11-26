//! Explicit production composition of the public-web tool families.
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
//!   through [`GrantBoundProxy::from_grant`], so a redirect or discovered link
//!   cannot turn a narrow grant into arbitrary public egress.

use std::fmt;
use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use secrecy::SecretString;
use sheeps_core::hash::ContentHash;
use sheeps_core::ports::Clock;
use sheeps_core::time::Timestamp;

use crate::artifact::LocalArtifactStore;
use crate::audit::{AuditEvent, AuditLedger, AuditSink, SqliteAuditLedger};
use crate::authorization::{Principal, SearchRegion, WebGrant};
use crate::egress::{Dialer, EgressProxy, OriginAllowlist, TcpDialer};
use crate::error::{ToolError, ToolResult};
use crate::gateway::{WebToolsGateway, WebToolsLimits};
use crate::ports::{EgressProof, EgressVerifier, NotificationSink};
use crate::search::{ExaClient, SqliteSearchCacheStore};
use crate::secrets::{
    EXA_API_KEY_ENV, FIRECRAWL_CLOUD_ENV, FIRECRAWL_TOKEN_ENV, load_secret,
    require_firecrawl_cloud_off,
};
use crate::web::FirecrawlClient;
use crate::web::url::AddressResolver;

/// Provider credentials, loaded once from operator-controlled sources.
///
/// This type is deliberately not serializable and its `Debug` never renders
/// the values. Callers receive a [`SecretString`] reference only for adapter
/// construction; no raw key is stored in a gateway, audit event, or database.
pub struct WebToolsSecrets {
    exa_key: SecretString,
    firecrawl_token: SecretString,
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
    /// Bind a fresh proxy to one run's grant. An empty grant, an invalid
    /// origin, or an uncanonical host refuses construction.
    fn from_grant(
        grant: &WebGrant,
        cell_digest: ContentHash,
        execution_digest: ContentHash,
        resolver: Arc<dyn AddressResolver>,
        dialer: Arc<dyn Dialer>,
    ) -> ToolResult<Self> {
        let allowlist = OriginAllowlist::from_grant(grant)?;
        let proxy = Arc::new(EgressProxy::new(
            cell_digest,
            execution_digest,
            resolver,
            dialer,
            allowlist.clone(),
        ));
        Ok(Self { proxy, allowlist })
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
    /// builder; there is no implicit in-memory store or accepting verifier.
    pub fn new(builder: CompositionBuilder) -> ToolResult<Self> {
        let deps = builder.seal()?;
        // The proof names the live cell the gateway will verify on every web
        // dispatch. It must be the same cell the proxy advertises.
        if deps.proof.cell_digest != deps.cell_digest {
            return Err(ToolError::EgressCellUnverified);
        }
        let allowlist = OriginAllowlist::from_grant(&deps.grant)?;
        let execution_digest = execution_binding_digest(&deps.principal);
        if deps.proof.allowlist_digest != allowlist.digest()
            || deps.proof.execution_digest != execution_digest
        {
            return Err(ToolError::EgressCellUnverified);
        }
        let exa = ExaClient::new(deps.exa_region, deps.secrets.exa_key)?;
        let firecrawl =
            FirecrawlClient::new(deps.firecrawl_endpoint, deps.secrets.firecrawl_token)?;
        let grant_proxy = GrantBoundProxy::from_grant(
            &deps.grant,
            deps.cell_digest,
            execution_digest,
            Arc::clone(&deps.resolver),
            Arc::new(TcpDialer),
        )?;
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
        if principal.bot_id != self.execution.principal.bot_id
            || principal.run_id != self.execution.principal.run_id
            || principal.workspace_id != self.execution.principal.workspace_id
            || !same_web_grant(&principal.web, &self.execution.principal.web)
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
    grant: Option<WebGrant>,
    principal: Option<Principal>,
    cell_digest: Option<ContentHash>,
    exa_region: Option<SearchRegion>,
    firecrawl_endpoint: Option<String>,
    policy_version: Option<u64>,
    limits: Option<WebToolsLimits>,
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

    /// Inject the live web-cell egress verifier.
    pub fn egress_verifier(mut self, egress: Arc<dyn EgressVerifier>) -> Self {
        self.egress = Some(egress);
        self
    }

    /// Inject the loopback proxy/netns proof for this cell.
    pub fn egress_proof(mut self, proof: EgressProof) -> Self {
        self.proof = Some(proof);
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
        let egress = self.egress.ok_or(ToolError::EgressCellUnverified)?;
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
        Ok(Sealed {
            clock,
            secrets,
            ledger,
            cache,
            artifacts,
            resolver,
            notifier,
            egress,
            proof,
            grant,
            principal,
            cell_digest,
            exa_region,
            firecrawl_endpoint,
            policy_version: self.policy_version.unwrap_or(1),
            limits: self.limits.unwrap_or_default(),
        })
    }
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

/// Stable digest the egress-cell proof must carry for this exact caller and
/// effective web grant.
pub fn execution_binding_digest(principal: &Principal) -> ContentHash {
    let grant = &principal.web;
    ContentHash::compute_json(&serde_json::json!({
        "bot_id": format!("{:?}", principal.bot_id),
        "run_id": format!("{:?}", principal.run_id),
        "workspace_id": principal.workspace_id,
        "tools": grant.tools.iter().map(|tool| format!("{tool:?}")).collect::<Vec<_>>(),
        "max_class": format!("{:?}", grant.max_class),
        "origins": grant.origins,
        "allow_http": grant.allow_http,
        "max_pages_per_run": grant.max_pages_per_run,
        "max_batch_urls": grant.max_batch_urls,
        "max_crawl_pages": grant.max_crawl_pages,
        "max_crawl_depth": grant.max_crawl_depth,
        "max_inline_bytes": grant.max_inline_bytes,
        "max_artifact_bytes": grant.max_artifact_bytes,
        "max_requests_per_minute": grant.max_requests_per_minute,
        "version": grant.version,
    }))
    .unwrap_or_else(|_| ContentHash::compute_bytes(b"invalid-execution-binding"))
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
    grant: WebGrant,
    principal: Principal,
    cell_digest: ContentHash,
    exa_region: SearchRegion,
    firecrawl_endpoint: String,
    policy_version: u64,
    limits: WebToolsLimits,
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use serde_json::json;
    use sheeps_core::ids::{BotId, RunId};
    use ulid::Ulid;

    use super::*;
    use crate::authorization::{Principal, RequestMeta, ToolCall};
    use crate::clock::SystemClock;
    use crate::web::SystemResolver;

    const EXA_KEY: &str = "exa-composition-test-key";
    const FIRECRAWL_TOKEN: &str = "firecrawl-composition-test-token";

    fn private_tempdir() -> tempfile::TempDir {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().unwrap();
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        directory
    }

    fn cell() -> ContentHash {
        ContentHash::compute_bytes(b"composition-cell")
    }

    fn execution_principal(web: WebGrant) -> Principal {
        Principal::new(
            BotId::from_ulid(Ulid::from(1_u128)),
            RunId::from_ulid(Ulid::from(2_u128)),
            "workspace",
        )
        .unwrap()
        .with_web_grant(web)
    }

    fn secrets() -> WebToolsSecrets {
        WebToolsSecrets::load(
            |name| match name {
                EXA_API_KEY_ENV => Some(EXA_KEY.to_owned()),
                FIRECRAWL_TOKEN_ENV => Some(FIRECRAWL_TOKEN.to_owned()),
                FIRECRAWL_CLOUD_ENV => Some("off".to_owned()),
                _ => None,
            },
            None,
            None,
        )
        .unwrap()
    }

    #[derive(Default)]
    struct TestNotifier;

    #[async_trait]
    impl NotificationSink for TestNotifier {
        async fn notify(&self, _key: &str, _message: &str) -> ToolResult<()> {
            Ok(())
        }
    }

    #[derive(Default)]
    struct TestVerifier;

    #[async_trait]
    impl EgressVerifier for TestVerifier {
        async fn verify(&self, _proof: &EgressProof) -> ToolResult<()> {
            Ok(())
        }
    }

    fn full_builder(dir: &Path) -> CompositionBuilder {
        let grant = WebGrant::empty().allow_origin("https://example.com");
        CompositionBuilder::new()
            .clock(Arc::new(SystemClock))
            .secrets(secrets())
            .ledger(DurableAudit::open(dir.join("audit.sqlite3")).unwrap())
            .cache(SqliteSearchCacheStore::open(dir.join("cache.sqlite3")).unwrap())
            .artifacts(Arc::new(LocalArtifactStore::new(dir.join("artifacts"))))
            .resolver(Arc::new(SystemResolver))
            .notifier(Arc::new(TestNotifier))
            .egress_verifier(Arc::new(TestVerifier))
            .egress_proof({
                let principal = execution_principal(grant.clone());
                let allowlist = OriginAllowlist::from_grant(&grant).unwrap();
                EgressProof::new("web-cell", "http://127.0.0.1:3128", cell())
                    .unwrap()
                    .with_binding(allowlist.digest(), execution_binding_digest(&principal))
            })
            .grant(grant.clone())
            .principal(execution_principal(grant))
            .cell_digest(cell())
            .exa_region(SearchRegion::Us)
            .firecrawl_endpoint("http://127.0.0.1:3002")
    }

    #[test]
    fn every_mandatory_dependency_is_required() {
        let directory = private_tempdir();
        let dir = directory.path();
        // Each prefix stops at the next missing dependency; none falls back to
        // an in-memory or accepting implementation.
        let b0 = CompositionBuilder::new();
        assert_eq!(
            WebToolsComposition::new(b0).unwrap_err(),
            ToolError::InvalidRequest("composition.clock")
        );
        let b1 = || CompositionBuilder::new().clock(Arc::new(SystemClock));
        assert_eq!(
            WebToolsComposition::new(b1()).unwrap_err(),
            ToolError::SecretUnavailable
        );
        let b2 = || b1().secrets(secrets());
        assert_eq!(
            WebToolsComposition::new(b2()).unwrap_err(),
            ToolError::Audit
        );
        let b3 = || b2().ledger(DurableAudit::open(dir.join("audit.sqlite3")).unwrap());
        assert_eq!(
            WebToolsComposition::new(b3()).unwrap_err(),
            ToolError::Cache
        );
        let b4 = || {
            b3().cache(SqliteSearchCacheStore::open(dir.join("cache.sqlite3")).unwrap())
                .artifacts(Arc::new(LocalArtifactStore::new(dir.join("artifacts"))))
        };
        assert_eq!(
            WebToolsComposition::new(b4()).unwrap_err(),
            ToolError::InvalidRequest("composition.resolver")
        );
        let b5 = || {
            b4().resolver(Arc::new(SystemResolver))
                .notifier(Arc::new(TestNotifier))
        };
        assert_eq!(
            WebToolsComposition::new(b5()).unwrap_err(),
            ToolError::EgressCellUnverified
        );
        let b6 = || b5().egress_verifier(Arc::new(TestVerifier));
        assert_eq!(
            WebToolsComposition::new(b6()).unwrap_err(),
            ToolError::EgressCellUnverified
        );
        let b7 = || {
            b6().egress_proof(
                EgressProof::new("web-cell", "http://127.0.0.1:3128", cell()).unwrap(),
            )
        };
        assert_eq!(
            WebToolsComposition::new(b7()).unwrap_err(),
            ToolError::EgressDenied
        );
        let grant = WebGrant::empty().allow_origin("https://example.com");
        let b8 = || {
            b7().grant(grant.clone())
                .principal(execution_principal(grant.clone()))
                .cell_digest(cell())
        };
        assert_eq!(
            WebToolsComposition::new(b8()).unwrap_err(),
            ToolError::InvalidRequest("composition.exa_region")
        );
        assert_eq!(
            WebToolsComposition::new(b8().exa_region(SearchRegion::Us)).unwrap_err(),
            ToolError::InvalidRequest("composition.firecrawl_endpoint")
        );
    }

    #[test]
    fn each_missing_dependency_and_volatile_store_fails_closed() {
        let directory = private_tempdir();
        let dir = directory.path();
        let mut b = full_builder(dir);
        b.clock = None;
        assert_eq!(
            WebToolsComposition::new(b).unwrap_err(),
            ToolError::InvalidRequest("composition.clock")
        );
        let mut b = full_builder(dir);
        b.secrets = None;
        assert_eq!(
            WebToolsComposition::new(b).unwrap_err(),
            ToolError::SecretUnavailable
        );
        let mut b = full_builder(dir);
        b.ledger = None;
        assert_eq!(WebToolsComposition::new(b).unwrap_err(), ToolError::Audit);
        let mut b = full_builder(dir);
        b.cache = None;
        assert_eq!(WebToolsComposition::new(b).unwrap_err(), ToolError::Cache);
        let mut b = full_builder(dir);
        b.cache = Some(SqliteSearchCacheStore::in_memory().unwrap());
        assert_eq!(WebToolsComposition::new(b).unwrap_err(), ToolError::Cache);
        let mut b = full_builder(dir);
        b.artifacts = None;
        assert_eq!(
            WebToolsComposition::new(b).unwrap_err(),
            ToolError::Artifact("composition.artifacts")
        );
        let mut b = full_builder(dir);
        b.resolver = None;
        assert_eq!(
            WebToolsComposition::new(b).unwrap_err(),
            ToolError::InvalidRequest("composition.resolver")
        );
        let mut b = full_builder(dir);
        b.notifier = None;
        assert_eq!(
            WebToolsComposition::new(b).unwrap_err(),
            ToolError::Notification
        );
        let mut b = full_builder(dir);
        b.egress = None;
        assert_eq!(
            WebToolsComposition::new(b).unwrap_err(),
            ToolError::EgressCellUnverified
        );
        let mut b = full_builder(dir);
        b.proof = None;
        assert_eq!(
            WebToolsComposition::new(b).unwrap_err(),
            ToolError::EgressCellUnverified
        );
        let mut b = full_builder(dir);
        b.grant = None;
        assert_eq!(
            WebToolsComposition::new(b).unwrap_err(),
            ToolError::EgressDenied
        );
        let mut b = full_builder(dir);
        b.principal = None;
        assert_eq!(WebToolsComposition::new(b).unwrap_err(), ToolError::Scope);
        let mut b = full_builder(dir);
        b.cell_digest = None;
        assert_eq!(
            WebToolsComposition::new(b).unwrap_err(),
            ToolError::EgressCellUnverified
        );
        let mut b = full_builder(dir);
        b.exa_region = None;
        assert_eq!(
            WebToolsComposition::new(b).unwrap_err(),
            ToolError::InvalidRequest("composition.exa_region")
        );
        let mut b = full_builder(dir);
        b.firecrawl_endpoint = None;
        assert_eq!(
            WebToolsComposition::new(b).unwrap_err(),
            ToolError::InvalidRequest("composition.firecrawl_endpoint")
        );
    }

    #[test]
    fn cloud_fallback_and_missing_cloud_setting_are_refused() {
        assert_eq!(
            WebToolsSecrets::load(|_| Some("on".into()), None, None).unwrap_err(),
            ToolError::CloudFallback
        );
        assert_eq!(
            WebToolsSecrets::load(|_| None, None, None).unwrap_err(),
            ToolError::SecretUnavailable
        );
    }

    #[test]
    fn proof_cell_must_match_the_proxy_cell() {
        let directory = private_tempdir();
        let builder = full_builder(directory.path()).egress_proof(
            EgressProof::new(
                "web-cell",
                "http://127.0.0.1:3128",
                ContentHash::compute_bytes(b"another-cell"),
            )
            .unwrap(),
        );
        assert_eq!(
            WebToolsComposition::new(builder).unwrap_err(),
            ToolError::EgressCellUnverified
        );
    }

    #[test]
    fn grant_feeds_the_proxy_allowlist_and_empty_grants_fail_closed() {
        let directory = private_tempdir();
        let composition = WebToolsComposition::new(full_builder(directory.path())).unwrap();
        let allowlist = composition.grant_proxy().allowlist();
        assert!(allowlist.contains("https://example.com"));
        assert!(!allowlist.contains("https://other.example"));
        let narrow = WebGrant::empty().allow_origin("https://example.com");
        let principal = execution_principal(narrow.clone());
        let broad_allowlist = OriginAllowlist::new([
            "https://example.com".to_owned(),
            "https://redirected.example".to_owned(),
        ])
        .unwrap();
        let broad_proof = EgressProof::new("web-cell", "http://127.0.0.1:3128", cell())
            .unwrap()
            .with_binding(
                broad_allowlist.digest(),
                execution_binding_digest(&principal),
            );
        let rejected = full_builder(directory.path())
            .grant(narrow.clone())
            .principal(principal)
            .egress_proof(broad_proof);
        assert_eq!(
            WebToolsComposition::new(rejected).unwrap_err(),
            ToolError::EgressCellUnverified
        );
    }

    #[test]
    fn secrets_never_appear_in_debug_output() {
        let directory = private_tempdir();
        let rendered_secrets = format!("{:?}", secrets());
        assert!(!rendered_secrets.contains(EXA_KEY));
        assert!(!rendered_secrets.contains(FIRECRAWL_TOKEN));
        let composition = WebToolsComposition::new(full_builder(directory.path())).unwrap();
        let rendered = format!("{composition:?}");
        assert!(!rendered.contains(EXA_KEY));
        assert!(!rendered.contains(FIRECRAWL_TOKEN));
    }

    #[test]
    fn durable_audit_rejects_sqlite_memory_and_uri_paths() {
        let directory = private_tempdir();
        for path in [
            Path::new(":memory:").to_path_buf(),
            Path::new("").to_path_buf(),
            Path::new("file::memory:").to_path_buf(),
            Path::new("file:ledger.sqlite?mode=memory&cache=shared").to_path_buf(),
            directory.path().join("file:ledger.sqlite?mode=memory"),
        ] {
            assert!(DurableAudit::open(path).is_err());
        }
    }

    #[tokio::test]
    async fn reduced_principal_grant_is_rejected_before_redirect_dispatch() {
        let directory = private_tempdir();
        let wider = WebGrant::empty()
            .tools([crate::class::WebTool::Read])
            .allow_origin("https://example.com")
            .allow_origin("https://redirected.example");
        let principal = execution_principal(wider.clone());
        let allowlist = OriginAllowlist::from_grant(&wider).unwrap();
        let proof = EgressProof::new("web-cell", "http://127.0.0.1:3128", cell())
            .unwrap()
            .with_binding(allowlist.digest(), execution_binding_digest(&principal));
        let builder = full_builder(directory.path())
            .grant(wider.clone())
            .principal(principal)
            .egress_proof(proof);
        let mut composition = WebToolsComposition::new(builder).unwrap();
        let mut reduced = composition.execution.principal.clone();
        reduced.web = WebGrant::empty()
            .tools([crate::class::WebTool::Read])
            .allow_origin("https://example.com");
        assert!(
            composition
                .grant_proxy()
                .allowlist()
                .contains("https://redirected.example")
        );
        assert!(!reduced.web.origins.contains("https://redirected.example"));
        let error = composition
            .invoke(
                &reduced,
                ToolCall {
                    name: "web.read".into(),
                    arguments: json!({"url": "https://example.com/"}),
                },
                RequestMeta::default(),
            )
            .await
            .unwrap_err();
        assert_eq!(error, ToolError::Scope);
        // The request never reached gateway URL resolution or the wider proxy,
        // so a redirect to the still-proxy-allowed origin cannot be fetched.
        assert!(
            composition
                .grant_proxy()
                .allowlist()
                .contains("https://redirected.example")
        );
    }

    #[test]
    fn broad_proxy_proof_with_same_cell_is_rejected_before_egress_verification() {
        #[derive(Default)]
        struct VerifierSpy(AtomicUsize);

        #[async_trait]
        impl EgressVerifier for VerifierSpy {
            async fn verify(&self, _proof: &EgressProof) -> ToolResult<()> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
        }

        let directory = private_tempdir();
        let narrow = WebGrant::empty()
            .tools([crate::class::WebTool::Read])
            .allow_origin("https://example.com");
        let principal = execution_principal(narrow.clone());
        let broad = OriginAllowlist::new([
            "https://example.com".to_owned(),
            "https://other.example".to_owned(),
        ])
        .unwrap();
        let proof = EgressProof::new("web-cell", "http://127.0.0.1:3128", cell())
            .unwrap()
            .with_binding(broad.digest(), execution_binding_digest(&principal));
        let spy = Arc::new(VerifierSpy::default());
        let result = WebToolsComposition::new(
            full_builder(directory.path())
                .grant(narrow.clone())
                .principal(principal)
                .egress_verifier(spy.clone())
                .egress_proof(proof),
        );
        assert_eq!(result.unwrap_err(), ToolError::EgressCellUnverified);
        assert_eq!(spy.0.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn construction_rejects_principal_grant_mismatch_and_binds_execution_identity() {
        let directory = private_tempdir();
        let grant = WebGrant::empty().allow_origin("https://example.com");
        let incompatible = execution_principal(WebGrant::empty());
        assert_eq!(
            WebToolsComposition::new(
                full_builder(directory.path())
                    .grant(grant)
                    .principal(incompatible)
            )
            .unwrap_err(),
            ToolError::Scope
        );

        let mut composition = WebToolsComposition::new(full_builder(directory.path())).unwrap();
        let original = composition.execution.principal.clone();
        let mut divergent = original.clone();
        divergent.workspace_id = "other-workspace".to_owned();
        let error = composition
            .invoke(
                &divergent,
                ToolCall {
                    name: "web.read".into(),
                    arguments: json!({"url": "https://example.com/"}),
                },
                RequestMeta::default(),
            )
            .await
            .unwrap_err();
        assert_eq!(error, ToolError::Scope);
    }

    #[tokio::test]
    async fn composed_gateway_denies_ungranted_calls_without_network() {
        let directory = private_tempdir();
        let mut composition = WebToolsComposition::new(full_builder(directory.path())).unwrap();
        let principal = composition.execution.principal.clone();
        let call = ToolCall {
            name: "search.query".into(),
            arguments: json!({"query": "public research"}),
        };
        let error = composition
            .invoke(&principal, call, RequestMeta::default())
            .await
            .unwrap_err();
        assert_eq!(error, ToolError::Scope);
        // The audit database receives the denial, not the credentials.
        let bytes = std::fs::read(directory.path().join("audit.sqlite3")).unwrap();
        assert!(
            !bytes
                .windows(EXA_KEY.len())
                .any(|w| w == EXA_KEY.as_bytes())
        );
        assert!(
            !bytes
                .windows(FIRECRAWL_TOKEN.len())
                .any(|w| w == FIRECRAWL_TOKEN.as_bytes())
        );
    }
}
