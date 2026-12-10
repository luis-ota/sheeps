use std::net::IpAddr;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::json;
use sheeps_core::ids::{BotId, RunId};
use ulid::Ulid;

use super::*;
use crate::authorization::{ContentTaint, Principal, RequestMeta, SearchGrant, ToolCall};
use crate::clock::SystemClock;
use crate::egress::{Dialer, EgressProxy, ProxyEgressVerifier, UpstreamStream};
use crate::web::SystemResolver;
use crate::web::url::AddressResolver;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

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
    let principal = execution_principal(grant.clone());
    let allowlist = OriginAllowlist::from_grant(&grant).unwrap();
    let execution = execution_binding_digest(&principal);
    let proof = EgressProof::new("web-cell", "http://127.0.0.1:3128", cell())
        .unwrap()
        .with_binding(allowlist.digest(), execution);
    let netns_dir = dir.join("netns");
    std::fs::create_dir_all(&netns_dir).unwrap();
    #[cfg(unix)]
    {
        let link = netns_dir.join("web-cell");
        if !link.exists() {
            std::os::unix::fs::symlink("/proc/self/ns/net", link).unwrap();
        }
    }
    let verified = VerifiedEgressCell::verify_with_netns_root(
        proof.clone(),
        allowlist,
        cell(),
        execution,
        "http://127.0.0.1:3002",
        Some("off"),
        &netns_dir,
    )
    .unwrap();
    CompositionBuilder::new()
        .clock(Arc::new(SystemClock))
        .secrets(secrets())
        .ledger(DurableAudit::open(dir.join("audit.sqlite3")).unwrap())
        .cache(SqliteSearchCacheStore::open(dir.join("cache.sqlite3")).unwrap())
        .artifacts(Arc::new(LocalArtifactStore::new(dir.join("artifacts"))))
        .resolver(Arc::new(SystemResolver))
        .notifier(Arc::new(TestNotifier))
        .egress_verifier(Arc::new(TestVerifier))
        .egress_proof(proof)
        .verified_egress_cell(verified)
        .grant(grant)
        .principal(principal)
        .cell_digest(cell())
        .exa_region(SearchRegion::Us)
        .firecrawl_endpoint("http://127.0.0.1:3002")
        .accounting(crate::test_accounting::owned_accounting())
}

/// Netns root in which the `web-cell` name used by these tests is this
/// process's own network namespace, so the production verifier's namespace
/// check passes for the live test process only.
fn test_netns_root() -> tempfile::TempDir {
    let root = private_tempdir();
    std::os::unix::fs::symlink("/proc/self/ns/net", root.path().join("web-cell")).unwrap();
    root
}

#[derive(Default)]
struct DispatchSpies {
    verifier: AtomicUsize,
    resolver: AtomicUsize,
    connect_verifier: AtomicUsize,
    dialer: AtomicUsize,
}

struct SpyResolver(Arc<DispatchSpies>);

#[async_trait]
impl AddressResolver for SpyResolver {
    async fn resolve(&self, _host: &str, _port: u16) -> ToolResult<Vec<IpAddr>> {
        self.0.resolver.fetch_add(1, Ordering::SeqCst);
        Ok(vec!["93.184.216.34".parse().unwrap()])
    }
}

struct SpyDialer(Arc<DispatchSpies>);

#[async_trait]
impl Dialer for SpyDialer {
    async fn dial(&self, _address: std::net::SocketAddr) -> ToolResult<Box<dyn UpstreamStream>> {
        self.0.dialer.fetch_add(1, Ordering::SeqCst);
        Err(ToolError::Http)
    }
}

struct ObservedProxyVerifier(Arc<DispatchSpies>);

#[async_trait]
impl EgressVerifier for ObservedProxyVerifier {
    async fn verify(&self, proof: &EgressProof) -> ToolResult<()> {
        self.0.verifier.fetch_add(1, Ordering::SeqCst);
        let netns = test_netns_root();
        ProxyEgressVerifier::with_netns_root(netns.path())
            .verify(proof)
            .await
    }

    async fn verify_connect(&self, expected: &[IpAddr], observed: &[IpAddr]) -> ToolResult<()> {
        self.0.connect_verifier.fetch_add(1, Ordering::SeqCst);
        crate::ports::verify_pinned_addresses(expected, observed)
    }
}

async fn mock_redirect_provider() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v2/scrape"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": {
                "markdown": "fixture page",
                "links": [],
                "metadata": {
                    "statusCode": 200,
                    "sourceURL": "https://redirected.example/target"
                }
            }
        })))
        .mount(&server)
        .await;
    server
}

async fn serve_proxy(
    allowlist: OriginAllowlist,
    live_execution_digest: ContentHash,
    spies: Arc<DispatchSpies>,
) -> (String, tokio::task::JoinHandle<std::io::Result<()>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let proxy = Arc::new(EgressProxy::new(
        cell(),
        live_execution_digest,
        Arc::new(SpyResolver(Arc::clone(&spies))),
        Arc::new(SpyDialer(spies)),
        allowlist,
    ));
    let task = tokio::spawn(proxy.serve(listener));
    (endpoint, task)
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
        b6().egress_proof(EgressProof::new("web-cell", "http://127.0.0.1:3128", cell()).unwrap())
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
    // No injected verifier selects the production ProxyEgressVerifier, which
    // checks the live proxy on every dispatch, so construction still succeeds.
    let mut b = full_builder(dir);
    b.egress = None;
    assert!(WebToolsComposition::new(b).is_ok());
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
    let mut b = full_builder(dir);
    b.accounting = None;
    assert_eq!(
        WebToolsComposition::new(b).unwrap_err(),
        ToolError::InvalidRequest("composition.accounting")
    );
    let mut b = full_builder(dir);
    b.verified_cell = None;
    assert_eq!(
        WebToolsComposition::new(b).unwrap_err(),
        ToolError::EgressCellUnverified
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

#[test]
fn execution_binding_covers_taint_and_search_grant() {
    let base = execution_principal(
        WebGrant::empty()
            .tools([crate::class::WebTool::Read])
            .allow_origin("https://example.com"),
    );
    let digest = execution_binding_digest(&base);
    assert!(
        digest
            != execution_binding_digest(&base.clone().with_web_taint(ContentTaint::Authenticated))
    );
    assert!(
        digest
            != execution_binding_digest(
                &base.clone().with_search_taint(ContentTaint::Authenticated)
            )
    );
    assert!(
        digest
            != execution_binding_digest(&base.clone().with_search_grant(SearchGrant {
                max_results: 9,
                ..SearchGrant::empty()
            }))
    );
}

#[tokio::test]
async fn divergent_taint_or_search_grant_is_rejected_before_dispatch() {
    let directory = private_tempdir();
    let grant = WebGrant::empty()
        .tools([crate::class::WebTool::Read])
        .allow_origin("https://example.com");
    let principal = execution_principal(grant.clone());
    let allowlist = OriginAllowlist::from_grant(&grant).unwrap();
    let spies = Arc::new(DispatchSpies::default());
    let (endpoint, proxy_task) = serve_proxy(
        allowlist.clone(),
        execution_binding_digest(&principal),
        Arc::clone(&spies),
    )
    .await;
    let proof = EgressProof::new("web-cell", endpoint, cell())
        .unwrap()
        .with_binding(allowlist.digest(), execution_binding_digest(&principal));
    let provider = mock_redirect_provider().await;
    let builder = full_builder(directory.path());
    let verified = VerifiedEgressCell::verify_with_netns_root(
        proof.clone(),
        allowlist,
        cell(),
        execution_binding_digest(&principal),
        provider.uri(),
        Some("off"),
        directory.path().join("netns"),
    )
    .unwrap();
    let mut composition = WebToolsComposition::new(
        builder
            .grant(grant.clone())
            .principal(principal.clone())
            .resolver(Arc::new(SpyResolver(Arc::clone(&spies))))
            .egress_verifier(Arc::new(ObservedProxyVerifier(Arc::clone(&spies))))
            .egress_proof(proof)
            .verified_egress_cell(verified)
            .firecrawl_endpoint(provider.uri()),
    )
    .unwrap();
    let read = || ToolCall {
        name: "web.read".into(),
        arguments: json!({"url": "https://example.com/"}),
    };
    let search = || ToolCall {
        name: "search.query".into(),
        arguments: json!({"query": "public research"}),
    };

    // Web taint diverges: refused by ensure_execution before the gateway's
    // own taint check, so no resolver, verifier, dialer or provider runs.
    let web_tainted = principal
        .clone()
        .with_web_taint(ContentTaint::Authenticated);
    assert_eq!(
        composition
            .invoke(&web_tainted, read(), RequestMeta::default())
            .await
            .unwrap_err(),
        ToolError::Scope
    );
    // Search grant and search taint diverge together.
    let search_divergent = principal
        .clone()
        .with_search_grant(SearchGrant {
            max_results: 9,
            ..SearchGrant::empty()
        })
        .with_search_taint(ContentTaint::Authenticated);
    assert_eq!(
        composition
            .invoke(&search_divergent, search(), RequestMeta::default())
            .await
            .unwrap_err(),
        ToolError::Scope
    );
    // Search taint alone diverges.
    let search_taint_only = principal
        .clone()
        .with_search_taint(ContentTaint::Authenticated);
    assert_eq!(
        composition
            .invoke(&search_taint_only, search(), RequestMeta::default())
            .await
            .unwrap_err(),
        ToolError::Scope
    );

    assert_eq!(spies.verifier.load(Ordering::SeqCst), 0);
    assert_eq!(spies.resolver.load(Ordering::SeqCst), 0);
    assert_eq!(spies.connect_verifier.load(Ordering::SeqCst), 0);
    assert_eq!(spies.dialer.load(Ordering::SeqCst), 0);
    assert!(provider.received_requests().await.unwrap().is_empty());
    proxy_task.abort();
}

#[tokio::test]
async fn reduced_principal_grant_is_rejected_before_redirect_dispatch() {
    let directory = private_tempdir();
    let narrow = WebGrant::empty()
        .tools([crate::class::WebTool::Read])
        .allow_origin("https://example.com");
    let broad = narrow.clone().allow_origin("https://redirected.example");
    let principal = execution_principal(broad.clone());
    let reduced_principal = execution_principal(narrow.clone());
    let allowlist = OriginAllowlist::from_grant(&broad).unwrap();
    let spies = Arc::new(DispatchSpies::default());
    let (endpoint, proxy_task) = serve_proxy(
        allowlist.clone(),
        execution_binding_digest(&principal),
        Arc::clone(&spies),
    )
    .await;
    let proof = EgressProof::new("web-cell", endpoint, cell())
        .unwrap()
        .with_binding(allowlist.digest(), execution_binding_digest(&principal));
    let provider = mock_redirect_provider().await;
    let builder = full_builder(directory.path())
        .grant(broad.clone())
        .principal(principal.clone())
        .egress_proof(proof.clone());
    let verified = VerifiedEgressCell::verify_with_netns_root(
        proof,
        allowlist,
        cell(),
        execution_binding_digest(&principal),
        provider.uri(),
        Some("off"),
        directory.path().join("netns"),
    )
    .unwrap();
    let mut composition = WebToolsComposition::new(
        builder
            .resolver(Arc::new(SpyResolver(Arc::clone(&spies))))
            .egress_verifier(Arc::new(ObservedProxyVerifier(Arc::clone(&spies))))
            .verified_egress_cell(verified)
            .firecrawl_endpoint(provider.uri()),
    )
    .unwrap();
    assert!(
        composition
            .grant_proxy()
            .allowlist()
            .contains("https://redirected.example")
    );
    let call = || ToolCall {
        name: "web.read".into(),
        arguments: json!({"url": "https://example.com/"}),
    };
    let error = composition
        .invoke(&reduced_principal, call(), RequestMeta::default())
        .await
        .unwrap_err();
    assert_eq!(error, ToolError::Scope);
    assert!(broad.origins.contains("https://redirected.example"));
    assert_eq!(spies.verifier.load(Ordering::SeqCst), 0);
    assert_eq!(spies.resolver.load(Ordering::SeqCst), 0);
    assert_eq!(spies.connect_verifier.load(Ordering::SeqCst), 0);
    assert_eq!(spies.dialer.load(Ordering::SeqCst), 0);
    assert!(provider.received_requests().await.unwrap().is_empty());

    // Run the test-only mutant that removes only ensure_execution. The narrow
    // principal is allowed to read A, so the provider is called; its simulated
    // redirect to B is rejected afterward because B is outside that grant.
    // This demonstrates that removing the guard makes the zero-dispatch
    // assertions above fail, even though redirect validation still works.
    let mutant_result = composition
        .invoke_without_execution_guard_for_test(&reduced_principal, call(), RequestMeta::default())
        .await;
    assert_eq!(mutant_result.unwrap_err(), ToolError::EgressDenied);
    assert_eq!(spies.verifier.load(Ordering::SeqCst), 1);
    assert!(spies.resolver.load(Ordering::SeqCst) >= 2);
    assert_eq!(spies.connect_verifier.load(Ordering::SeqCst), 1);
    assert_eq!(provider.received_requests().await.unwrap().len(), 1);
    proxy_task.abort();
}

#[tokio::test]
async fn live_broad_proxy_with_narrow_proof_fails_before_provider_dispatch() {
    let directory = private_tempdir();
    let narrow = WebGrant::empty()
        .tools([crate::class::WebTool::Read])
        .allow_origin("https://example.com");
    let principal = execution_principal(narrow.clone());
    let narrow_allowlist = OriginAllowlist::from_grant(&narrow).unwrap();
    let broad_allowlist = OriginAllowlist::new([
        "https://example.com".to_owned(),
        "https://redirected.example".to_owned(),
    ])
    .unwrap();
    let spies = Arc::new(DispatchSpies::default());
    let (endpoint, proxy_task) = serve_proxy(
        broad_allowlist.clone(),
        execution_binding_digest(&principal),
        Arc::clone(&spies),
    )
    .await;
    let proof = EgressProof::new("web-cell", endpoint, cell())
        .unwrap()
        .with_binding(
            narrow_allowlist.digest(),
            execution_binding_digest(&principal),
        );
    let provider = mock_redirect_provider().await;
    let builder = full_builder(directory.path());
    let verified = VerifiedEgressCell::verify_with_netns_root(
        proof.clone(),
        narrow_allowlist.clone(),
        cell(),
        execution_binding_digest(&principal),
        provider.uri(),
        Some("off"),
        directory.path().join("netns"),
    )
    .unwrap();
    let mut composition = WebToolsComposition::new(
        builder
            .grant(narrow)
            .principal(principal.clone())
            .resolver(Arc::new(SpyResolver(Arc::clone(&spies))))
            .egress_verifier(Arc::new(ObservedProxyVerifier(Arc::clone(&spies))))
            .egress_proof(proof)
            .verified_egress_cell(verified)
            .firecrawl_endpoint(provider.uri()),
    )
    .unwrap();
    assert!(broad_allowlist.contains("https://redirected.example"));
    assert!(!narrow_allowlist.contains("https://redirected.example"));
    let error = composition
        .invoke(
            &principal,
            ToolCall {
                name: "web.read".into(),
                arguments: json!({"url": "https://example.com/"}),
            },
            RequestMeta::default(),
        )
        .await
        .unwrap_err();
    assert_eq!(error, ToolError::EgressCellUnverified);
    assert_eq!(spies.verifier.load(Ordering::SeqCst), 1);
    assert_eq!(spies.resolver.load(Ordering::SeqCst), 0);
    assert_eq!(spies.connect_verifier.load(Ordering::SeqCst), 0);
    assert_eq!(spies.dialer.load(Ordering::SeqCst), 0);
    assert!(provider.received_requests().await.unwrap().is_empty());
    proxy_task.abort();
}

#[tokio::test]
async fn live_execution_digest_mismatch_is_rejected_independently() {
    let grant = WebGrant::empty()
        .tools([crate::class::WebTool::Read])
        .allow_origin("https://example.com");
    let principal = execution_principal(grant.clone());
    let allowlist = OriginAllowlist::from_grant(&grant).unwrap();
    let spies = Arc::new(DispatchSpies::default());
    let (endpoint, proxy_task) = serve_proxy(
        allowlist.clone(),
        ContentHash::compute_bytes(b"different-execution"),
        Arc::clone(&spies),
    )
    .await;
    let proof = EgressProof::new("web-cell", endpoint, cell())
        .unwrap()
        .with_binding(allowlist.digest(), execution_binding_digest(&principal));
    let netns = test_netns_root();
    assert_eq!(
        ProxyEgressVerifier::with_netns_root(netns.path())
            .verify(&proof)
            .await
            .unwrap_err(),
        ToolError::EgressCellUnverified
    );
    assert_eq!(spies.resolver.load(Ordering::SeqCst), 0);
    assert_eq!(spies.dialer.load(Ordering::SeqCst), 0);
    proxy_task.abort();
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
