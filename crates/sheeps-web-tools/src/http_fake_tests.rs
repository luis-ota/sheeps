use std::collections::BTreeMap;
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::artifact::{ArtifactReceipt, ArtifactSink};
use crate::audit::{AuditDecision, AuditEvent, AuditLedger, INTERRUPTED_CODE, PendingRecord};
use crate::authorization::{
    Confirmation, ContentTaint, Principal, RequestMeta, SearchGrant, SearchRegion, WebGrant,
};
use crate::class::{ApprovalClass, SearchTool, WebTool};
use crate::error::{ToolError, ToolResult};
use crate::gateway::{ToolGateway, WebToolsGateway, WebToolsLimits};
use crate::ports::{EgressProof, EgressVerifier, NotificationSink};
use crate::protocol::{SearchOutcome, ToolCall, ToolOutcome};
use crate::search::{ExaClient, RetryPolicy, SqliteSearchCacheStore};
use crate::web::{AddressResolver, FirecrawlClient};
use async_trait::async_trait;
use secrecy::SecretString;
use serde_json::{Value, json};
use sheeps_core::ids::{BotId, RunId};
use sheeps_core::ports::Clock;
use sheeps_core::time::Timestamp;
use ulid::Ulid;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

// Production refusal is `if !cfg!(test)` in `WebToolsComposition::new`, which
// cannot be exercised inside this crate's test build. This test only proves an
// empty builder is refused; the release refusal is not covered by a test here.
#[test]
fn empty_composition_builder_is_refused() {
    let result = crate::WebToolsComposition::new(crate::CompositionBuilder::new());
    assert_eq!(
        result.unwrap_err(),
        ToolError::InvalidRequest("composition.clock")
    );
}

const NOW: u64 = 1_700_000_000_000;

fn test_cache() -> SqliteSearchCacheStore {
    let directory = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let directory = directory.keep();
    SqliteSearchCacheStore::open(directory.join("cache.sqlite3")).unwrap()
}

/// In-memory stand-in for the single transactional ledger. Each append counts
/// as one write so tests can inject a failure at an exact point in the flow.
#[derive(Default)]
struct Audit {
    events: Mutex<Vec<AuditEvent>>,
    pending: Mutex<BTreeMap<String, PendingRecord>>,
    recovered: AtomicBool,
    writes: AtomicUsize,
    fail_on: Mutex<Option<usize>>,
}

impl Audit {
    fn events(&self) -> Vec<AuditEvent> {
        self.events.lock().unwrap().clone()
    }

    fn fail_on(&self, write: usize) {
        *self.fail_on.lock().unwrap() = Some(write);
    }

    fn allow_all_writes(&self) {
        *self.fail_on.lock().unwrap() = None;
    }

    fn tick(&self) -> ToolResult<()> {
        let write = self.writes.fetch_add(1, Ordering::SeqCst) + 1;
        if *self.fail_on.lock().unwrap() == Some(write) {
            Err(ToolError::Audit)
        } else {
            Ok(())
        }
    }

    fn push(&self, event: AuditEvent) {
        self.events.lock().unwrap().push(event);
    }
}

impl AuditLedger for Audit {
    fn record(&self, event: AuditEvent) -> ToolResult<()> {
        self.tick()?;
        self.push(event);
        Ok(())
    }

    fn begin(&self, key: &str, event: &AuditEvent, now: Timestamp) -> ToolResult<()> {
        self.tick()?;
        self.pending.lock().unwrap().insert(
            key.to_owned(),
            PendingRecord {
                key: key.to_owned(),
                begun_at: now,
                event: event.clone(),
            },
        );
        self.push(event.clone());
        Ok(())
    }

    fn finish(&self, key: &str, event: &AuditEvent) -> ToolResult<()> {
        self.tick()?;
        self.pending.lock().unwrap().remove(key);
        self.push(event.clone());
        Ok(())
    }

    fn recover(&self, now: Timestamp) -> ToolResult<usize> {
        if self.recovered.load(Ordering::SeqCst) {
            return Ok(0);
        }
        let open: Vec<PendingRecord> = self.pending.lock().unwrap().values().cloned().collect();
        for record in &open {
            self.tick()?;
            let mut interrupted = record.event.clone();
            interrupted.occurred_at = now;
            interrupted.decision = AuditDecision::Denied;
            interrupted.error_code = Some(INTERRUPTED_CODE.to_owned());
            interrupted.result_bytes = 0;
            self.push(interrupted);
        }
        self.pending.lock().unwrap().clear();
        self.recovered.store(true, Ordering::SeqCst);
        Ok(open.len())
    }

    fn invalidate_recovery(&self) {
        self.recovered.store(false, Ordering::SeqCst);
    }
}

#[derive(Default)]
struct Artifacts(Mutex<Vec<(ArtifactReceipt, Vec<u8>)>>);

#[async_trait]
impl ArtifactSink for Artifacts {
    async fn put(
        &self,
        _workspace_id: &str,
        _run_id: &str,
        media_type: &str,
        bytes: Vec<u8>,
        retention_days: u32,
    ) -> ToolResult<ArtifactReceipt> {
        let receipt = ArtifactReceipt {
            id: format!("wa_{}", Ulid::new()),
            sha256: sheeps_core::hash::ContentHash::compute_bytes(&bytes),
            bytes: bytes.len() as u64,
            media_type: media_type.to_owned(),
            retention_days,
        };
        self.0.lock().unwrap().push((receipt.clone(), bytes));
        Ok(receipt)
    }
}

struct FixedClock(std::sync::atomic::AtomicU64);

impl FixedClock {
    fn new() -> Arc<Self> {
        Arc::new(Self(std::sync::atomic::AtomicU64::new(NOW)))
    }

    fn set(&self, value: u64) {
        self.0.store(value, std::sync::atomic::Ordering::SeqCst);
    }
}

impl Default for FixedClock {
    fn default() -> Self {
        Self(std::sync::atomic::AtomicU64::new(NOW))
    }
}

impl Clock for FixedClock {
    fn now(&self) -> Timestamp {
        Timestamp::from_millis(self.0.load(std::sync::atomic::Ordering::SeqCst))
    }
}

struct PublicResolver;

#[async_trait]
impl AddressResolver for PublicResolver {
    async fn resolve(&self, _host: &str, _port: u16) -> ToolResult<Vec<IpAddr>> {
        Ok(vec!["93.184.216.34".parse().unwrap()])
    }
}

struct PrivateResolver;

#[async_trait]
impl AddressResolver for PrivateResolver {
    async fn resolve(&self, _host: &str, _port: u16) -> ToolResult<Vec<IpAddr>> {
        Ok(vec!["10.0.0.1".parse().unwrap()])
    }
}

/// Returns one answer per resolution so tests can simulate rebinding.
struct SequenceResolver(Mutex<Vec<Vec<IpAddr>>>);

impl SequenceResolver {
    fn new(answers: Vec<Vec<IpAddr>>) -> Self {
        Self(Mutex::new(answers))
    }
}

#[async_trait]
impl AddressResolver for SequenceResolver {
    async fn resolve(&self, _host: &str, _port: u16) -> ToolResult<Vec<IpAddr>> {
        let mut answers = self.0.lock().unwrap();
        if answers.len() > 1 {
            Ok(answers.remove(0))
        } else {
            Ok(answers.first().cloned().unwrap_or_default())
        }
    }
}

#[derive(Default)]
struct Notifier(Mutex<Vec<String>>);

#[async_trait]
impl NotificationSink for Notifier {
    async fn notify(&self, key: &str, _message: &str) -> ToolResult<()> {
        self.0.lock().unwrap().push(key.to_owned());
        Ok(())
    }
}

struct CellVerifier {
    fail: bool,
}

#[async_trait]
impl EgressVerifier for CellVerifier {
    async fn verify(&self, _proof: &EgressProof) -> ToolResult<()> {
        if self.fail {
            Err(ToolError::EgressCellUnverified)
        } else {
            Ok(())
        }
    }
}

fn egress_proof() -> EgressProof {
    EgressProof::new(
        "sheeps-web",
        "http://127.0.0.1:8080",
        sheeps_core::hash::ContentHash::compute_bytes(b"cell"),
    )
    .unwrap()
}

fn exa(server: &MockServer, region: SearchRegion) -> ExaClient {
    ExaClient::with_endpoint(
        region,
        server.uri(),
        SecretString::from("fake-exa-key"),
        Arc::new(crate::ReqwestTransport::loopback_engine().unwrap()),
        RetryPolicy {
            status_attempts: 3,
            transport_attempts: 1,
            base_backoff_ms: 0,
        },
    )
    .unwrap()
}

fn firecrawl(server: &MockServer) -> FirecrawlClient {
    FirecrawlClient::with_transport(
        server.uri(),
        SecretString::from("fake-local-token"),
        Arc::new(crate::ReqwestTransport::loopback_engine().unwrap()),
        Duration::from_secs(2),
    )
    .unwrap()
}

fn build_gateway_with(
    exa: ExaClient,
    firecrawl: FirecrawlClient,
    ledger: Arc<dyn AuditLedger>,
    resolver: Arc<dyn AddressResolver>,
    notifier: Arc<dyn NotificationSink>,
    verifier: Arc<dyn EgressVerifier>,
) -> WebToolsGateway {
    WebToolsGateway::new(
        exa,
        firecrawl,
        FixedClock::new(),
        ledger,
        Box::new(test_cache()),
        Arc::new(Artifacts::default()),
        resolver,
        notifier,
        verifier,
        egress_proof(),
        crate::test_accounting::owned_accounting(),
    )
    .with_limits(WebToolsLimits {
        batch_poll_attempts: 3,
        batch_poll_delay_ms: 0,
        ..WebToolsLimits::default()
    })
}

fn build_gateway(
    exa: ExaClient,
    firecrawl: FirecrawlClient,
    audit: Arc<Audit>,
    resolver: Arc<dyn AddressResolver>,
) -> WebToolsGateway {
    build_gateway_with(
        exa,
        firecrawl,
        audit,
        resolver,
        Arc::new(Notifier::default()),
        Arc::new(CellVerifier { fail: false }),
    )
}

fn principal(search: SearchGrant, web: WebGrant) -> Principal {
    Principal::new(
        BotId::from_ulid(Ulid::new()),
        RunId::from_ulid(Ulid::new()),
        "workspace-a",
    )
    .unwrap()
    .with_search_grant(search)
    .with_web_grant(web)
}

fn search_grant() -> SearchGrant {
    SearchGrant::empty()
        .tools([
            SearchTool::Query,
            SearchTool::Status,
            SearchTool::CachePurge,
        ])
        .max_class(ApprovalClass::A2)
        .region(SearchRegion::Us)
}

fn web_grant() -> WebGrant {
    WebGrant::empty()
        .tools(WebTool::ALL)
        .max_class(ApprovalClass::A3)
        .allow_origin("https://example.com")
        .caps(50, 10, 1, 1)
}

fn call(name: &str, arguments: Value) -> ToolCall {
    ToolCall {
        name: name.to_owned(),
        arguments,
    }
}

async fn invoke(
    gateway: &mut WebToolsGateway,
    principal: &Principal,
    name: &str,
    arguments: Value,
) -> ToolResult<ToolOutcome> {
    gateway
        .invoke(principal, call(name, arguments), RequestMeta::default())
        .await
}

fn exa_success() -> ResponseTemplate {
    ResponseTemplate::new(200)
        .insert_header("x-exa-processing-region", "us")
        .set_body_json(json!({
            "requestId": "request-1",
            "searchTime": 12.5,
            "results": [{
                "title": "Official docs",
                "url": "https://example.com/docs",
                "publishedDate": "2026-11-01T00:00:00Z",
                "highlights": ["Relevant documentation"]
            }],
            "notices": [],
            "costDollars": {"total": 0.007}
        }))
}

#[tokio::test]
async fn exa_search_uses_fake_http_settles_cost_and_audits_only_hashes() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/search"))
        .and(header("x-api-key", "fake-exa-key"))
        .respond_with(exa_success())
        .expect(1)
        .mount(&server)
        .await;
    let audit = Arc::new(Audit::default());
    let mut gateway = build_gateway(
        exa(&server, SearchRegion::Us),
        firecrawl(&server),
        Arc::clone(&audit),
        Arc::new(PublicResolver),
    );
    let principal = principal(search_grant(), WebGrant::empty());
    let outcome = invoke(
        &mut gateway,
        &principal,
        "search.query",
        json!({"query": "official SDK documentation", "num_results": 5}),
    )
    .await
    .unwrap();
    let ToolOutcome::Search(SearchOutcome {
        cost,
        results,
        provenance,
        ..
    }) = outcome
    else {
        panic!("expected search result");
    };
    assert_eq!(cost.actual_usd_micros, 7_000);
    assert_eq!(results.len(), 1);
    assert_eq!(provenance.trust, "untrusted");
    let event = audit.events().pop().unwrap();
    assert!(event.query_hash.is_some());
    let rendered = format!("{event:?}");
    assert!(!rendered.contains("official SDK documentation"));
    assert!(!rendered.contains("fake-exa-key"));
    assert!(!rendered.contains("Relevant documentation"));
}

#[tokio::test]
async fn search_cache_hit_and_workspace_isolation_are_enforced() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/search"))
        .respond_with(exa_success())
        .expect(2)
        .mount(&server)
        .await;
    let audit = Arc::new(Audit::default());
    let mut gateway = build_gateway(
        exa(&server, SearchRegion::Us),
        firecrawl(&server),
        Arc::clone(&audit),
        Arc::new(PublicResolver),
    );
    let first = principal(search_grant(), WebGrant::empty());
    let second = Principal::new(first.bot_id, first.run_id, "workspace-b")
        .unwrap()
        .with_search_grant(search_grant());
    for principal in [&first, &first, &second] {
        let outcome = invoke(
            &mut gateway,
            principal,
            "search.query",
            json!({"query": "official SDK documentation"}),
        )
        .await
        .unwrap();
        if principal.workspace_id == "workspace-b" {
            assert!(!matches!(outcome, ToolOutcome::Search(ref result) if result.cache.hit));
        }
    }
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 2);
}

#[tokio::test]
async fn local_validation_dlp_taint_and_budget_never_send_http() {
    let server = MockServer::start().await;
    let audit = Arc::new(Audit::default());
    let mut gateway = build_gateway(
        exa(&server, SearchRegion::Us),
        firecrawl(&server),
        Arc::clone(&audit),
        Arc::new(PublicResolver),
    );
    let principal = principal(search_grant(), WebGrant::empty());
    let cases = [
        (
            "search.query",
            json!({"query": "token ghp_abcdefghijklmnopqrstuvwxyz"}),
            "E_SECRET_IN_QUERY",
        ),
        (
            "search.query",
            json!({"query": "docs", "search_type": "lite", "freshness_hours": 1}),
            "E_SEARCH_BAD_REQUEST",
        ),
        (
            "search.query",
            json!({"query": "docs", "num_results": 11}),
            "E_SEARCH_BAD_REQUEST",
        ),
    ];
    for (name, arguments, code) in cases {
        let error = invoke(&mut gateway, &principal, name, arguments)
            .await
            .unwrap_err();
        assert_eq!(error.code(), code);
    }
    let tainted = principal
        .clone()
        .with_search_taint(ContentTaint::Authenticated);
    assert_eq!(
        invoke(
            &mut gateway,
            &tainted,
            "search.query",
            json!({"query": "public docs"})
        )
        .await
        .unwrap_err()
        .code(),
        "E_SEARCH_TAINTED_QUERY"
    );
    let poor = principal.with_search_grant(search_grant().run_budget_micros(1_000));
    assert_eq!(
        invoke(
            &mut gateway,
            &poor,
            "search.query",
            json!({"query": "public docs"})
        )
        .await
        .unwrap_err()
        .code(),
        "E_BUDGET"
    );
    assert!(server.received_requests().await.unwrap().is_empty());
    assert!(audit.events().len() >= 5);
}

#[tokio::test]
async fn exa_503_retries_then_serves_explicit_stale_cache() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/search"))
        .respond_with(exa_success())
        .expect(1)
        .mount(&server)
        .await;
    let audit = Arc::new(Audit::default());
    let clock = FixedClock::new();
    let ledger: Arc<dyn AuditLedger> = audit.clone();
    let mut gateway = WebToolsGateway::new(
        exa(&server, SearchRegion::Us),
        firecrawl(&server),
        clock.clone(),
        ledger,
        Box::new(test_cache()),
        Arc::new(Artifacts::default()),
        Arc::new(PublicResolver),
        Arc::new(Notifier::default()),
        Arc::new(CellVerifier { fail: false }),
        egress_proof(),
        crate::test_accounting::owned_accounting(),
    );
    let principal = principal(search_grant(), WebGrant::empty());
    invoke(
        &mut gateway,
        &principal,
        "search.query",
        json!({"query": "official SDK documentation"}),
    )
    .await
    .unwrap();
    server.reset().await;
    Mock::given(method("POST"))
        .and(path("/search"))
        .respond_with(ResponseTemplate::new(503).set_body_json(json!({
            "error": "SERVICE_OVERLOADED",
            "tag": "SERVICE_OVERLOADED"
        })))
        .expect(3)
        .mount(&server)
        .await;
    clock.set(NOW + 2 * 60 * 60 * 1_000);
    let outcome = invoke(
        &mut gateway,
        &principal,
        "search.query",
        json!({"query": "official SDK documentation"}),
    )
    .await
    .unwrap();
    let ToolOutcome::Search(result) = outcome else {
        panic!("expected stale search result");
    };
    assert!(result.cache.stale);
    assert_eq!(result.cost.actual_usd_micros, 0);
    assert_eq!(
        audit.events().last().unwrap().cache_hit,
        Some(crate::audit::CacheLayer::L3)
    );
}

#[tokio::test]
async fn exa_402_and_403_are_not_retried() {
    for (status, tag, code) in [
        (402, "NO_MORE_CREDITS", "E_BUDGET"),
        (403, "PROHIBITED_CONTENT", "E_SEARCH_DENIED"),
    ] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/search"))
            .respond_with(ResponseTemplate::new(status).set_body_json(json!({
                "error": tag,
                "tag": tag
            })))
            .expect(1)
            .mount(&server)
            .await;
        let audit = Arc::new(Audit::default());
        let mut gateway = build_gateway(
            exa(&server, SearchRegion::Us),
            firecrawl(&server),
            audit,
            Arc::new(PublicResolver),
        );
        let principal = principal(search_grant(), WebGrant::empty());
        let error = invoke(
            &mut gateway,
            &principal,
            "search.query",
            json!({"query": "public docs"}),
        )
        .await
        .unwrap_err();
        assert_eq!(error.code(), code);
    }
}

#[tokio::test]
async fn eu_region_uses_eu_path_and_refuses_wrong_processing_region() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/search"))
        .respond_with(
            exa_success()
                .insert_header("x-exa-processing-region", "eu")
                .set_body_json(json!({
                    "requestId": "eu-request",
                    "results": [],
                    "costDollars": {"total": 0.007}
                })),
        )
        .expect(1)
        .mount(&server)
        .await;
    let audit = Arc::new(Audit::default());
    let mut gateway = build_gateway(
        exa(&server, SearchRegion::Eu),
        firecrawl(&server),
        Arc::clone(&audit),
        Arc::new(PublicResolver),
    );
    let principal = principal(search_grant().region(SearchRegion::Eu), WebGrant::empty());
    let outcome = invoke(
        &mut gateway,
        &principal,
        "search.query",
        json!({"query": "public docs"}),
    )
    .await
    .unwrap();
    assert!(matches!(outcome, ToolOutcome::Search(_)));
    assert_eq!(
        audit.events().last().unwrap().region,
        Some(SearchRegion::Eu)
    );

    server.reset().await;
    Mock::given(method("POST"))
        .and(path("/search"))
        .respond_with(exa_success().insert_header("x-exa-processing-region", "us"))
        .expect(1)
        .mount(&server)
        .await;
    let error = invoke(
        &mut gateway,
        &principal,
        "search.query",
        json!({"query": "different public docs"}),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code(), "E_CLIENT_REGION_DENIED");
}

#[tokio::test]
async fn firecrawl_read_sanitizes_truncates_and_never_audits_page_body() {
    let server = MockServer::start().await;
    let huge = format!("{}secret-page-body", "a".repeat(200));
    Mock::given(method("POST"))
        .and(path("/v2/scrape"))
        .and(header("authorization", "Bearer fake-local-token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": {
                "markdown": format!("\u{1b}[31m{}\u{1b}[0m", huge),
                "links": [{"url": "https://example.com/docs", "title": "Docs"}],
                "metadata": {"statusCode": 200, "sourceURL": "https://example.com/docs"}
            }
        })))
        .expect(1)
        .mount(&server)
        .await;
    let audit = Arc::new(Audit::default());
    let mut gateway = build_gateway(
        exa(&server, SearchRegion::Us),
        firecrawl(&server),
        Arc::clone(&audit),
        Arc::new(PublicResolver),
    );
    let principal = principal(SearchGrant::empty(), web_grant().byte_caps(64, 10 * 1024));
    let outcome = invoke(
        &mut gateway,
        &principal,
        "web.read",
        json!({"url": "https://example.com/docs"}),
    )
    .await
    .unwrap();
    let ToolOutcome::WebRead(result) = outcome else {
        panic!("expected web read");
    };
    assert!(result.truncated);
    assert!(result.markdown.len() <= 64);
    assert!(!result.markdown.contains('\u{1b}'));
    assert!(result.artifact.is_some());
    let rendered = {
        let events = audit.events();
        let event = events.last().unwrap();
        format!("{event:?}")
    };
    assert!(!rendered.contains("secret-page-body"));
    assert!(!rendered.contains("fake-local-token"));
}

#[tokio::test]
async fn web_credentials_private_dns_and_cloud_fallback_fail_before_content_leaks() {
    let server = MockServer::start().await;
    let audit = Arc::new(Audit::default());
    let mut gateway = build_gateway(
        exa(&server, SearchRegion::Us),
        firecrawl(&server),
        Arc::clone(&audit),
        Arc::new(PublicResolver),
    );
    let principal = principal(SearchGrant::empty(), web_grant());
    assert_eq!(
        invoke(
            &mut gateway,
            &principal,
            "web.read",
            json!({"url": "https://example.com", "Cookie": "secret"})
        )
        .await
        .unwrap_err()
        .code(),
        "E_CREDENTIAL_IN_PAYLOAD"
    );
    assert!(server.received_requests().await.unwrap().is_empty());

    let mut private_gateway = build_gateway(
        exa(&server, SearchRegion::Us),
        firecrawl(&server),
        Arc::clone(&audit),
        Arc::new(PrivateResolver),
    );
    assert_eq!(
        invoke(
            &mut private_gateway,
            &principal,
            "web.read",
            json!({"url": "https://example.com"})
        )
        .await
        .unwrap_err()
        .code(),
        "E_EGRESS_DENIED"
    );
    assert!(server.received_requests().await.unwrap().is_empty());

    Mock::given(method("POST"))
        .and(path("/v2/scrape"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": {
                "markdown": "content",
                "metadata": {"source": "firecrawl-cloud"}
            }
        })))
        .expect(1)
        .mount(&server)
        .await;
    assert_eq!(
        invoke(
            &mut gateway,
            &principal,
            "web.read",
            json!({"url": "https://example.com"})
        )
        .await
        .unwrap_err()
        .code(),
        "E_CLOUD_FALLBACK"
    );
}

#[tokio::test]
async fn web_urls_are_screened_as_egress_before_any_dispatch() {
    let server = MockServer::start().await;
    let audit = Arc::new(Audit::default());
    let mut gateway = build_gateway(
        exa(&server, SearchRegion::Us),
        firecrawl(&server),
        Arc::clone(&audit),
        Arc::new(PublicResolver),
    );
    let principal = principal(SearchGrant::empty(), web_grant());
    // A credential in the query string is refused before the engine sees it.
    assert_eq!(
        invoke(
            &mut gateway,
            &principal,
            "web.read",
            json!({"url": "https://example.com/?token=sk-abcdefghijklmnop"}),
        )
        .await
        .unwrap_err()
        .code(),
        "E_SECRET_IN_EGRESS"
    );
    // Personal data in the path is refused the same way.
    assert_eq!(
        invoke(
            &mut gateway,
            &principal,
            "web.read",
            json!({"url": "https://example.com/users/person@example.com"}),
        )
        .await
        .unwrap_err()
        .code(),
        "E_PII_IN_EGRESS"
    );
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn crawl_cap_raise_is_a3_step_up_and_handles_are_owner_scoped() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v2/crawl"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "raw-firecrawl-crawl-id",
            "status": "queued"
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v2/crawl/raw-firecrawl-crawl-id"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "status": "completed",
            "completed": 1,
            "total": 1,
            "data": [{
                "markdown": "# Docs",
                "metadata": {"statusCode": 200, "sourceURL": "https://example.com/docs"}
            }]
        })))
        .expect(1)
        .mount(&server)
        .await;
    let audit = Arc::new(Audit::default());
    let mut gateway = build_gateway(
        exa(&server, SearchRegion::Us),
        firecrawl(&server),
        Arc::clone(&audit),
        Arc::new(PublicResolver),
    );
    let principal = principal(SearchGrant::empty(), web_grant());
    let arguments = json!({
        "url": "https://example.com",
        "limit": 2,
        "max_depth": 1
    });
    let ToolOutcome::NeedsApproval(request) = invoke(
        &mut gateway,
        &principal,
        "web.crawl.start",
        arguments.clone(),
    )
    .await
    .unwrap() else {
        panic!("expected a3 gate");
    };
    assert_eq!(request.class, ApprovalClass::A3);
    assert_eq!(
        gateway
            .confirm(&principal, &request, &Confirmation::new("first", false))
            .unwrap_err()
            .code(),
        "E_STEP_UP_REQUIRED"
    );
    assert!(
        gateway
            .confirm(&principal, &request, &Confirmation::new("first", true))
            .unwrap()
            .is_none()
    );
    assert!(
        gateway
            .confirm(&principal, &request, &Confirmation::new("first", true))
            .unwrap()
            .is_none()
    );
    let proof = gateway
        .confirm(&principal, &request, &Confirmation::new("second", true))
        .unwrap()
        .unwrap();
    let started = gateway
        .invoke(
            &principal,
            call("web.crawl.start", arguments),
            RequestMeta {
                approval: Some(proof),
                notification_key: Some("announce-crawl".into()),
                ..RequestMeta::default()
            },
        )
        .await
        .unwrap();
    let ToolOutcome::CrawlStarted(started) = started else {
        panic!("expected crawl start");
    };
    assert!(!started.handle.contains("raw-firecrawl"));
    let status = invoke(
        &mut gateway,
        &principal,
        "web.crawl.status",
        json!({"handle": started.handle}),
    )
    .await
    .unwrap();
    assert!(matches!(status, ToolOutcome::CrawlStatus(_)));
    let other = Principal::new(
        BotId::from_ulid(Ulid::new()),
        principal.run_id,
        principal.workspace_id.clone(),
    )
    .unwrap()
    .with_web_grant(web_grant());
    assert_eq!(
        invoke(
            &mut gateway,
            &other,
            "web.crawl.status",
            json!({"handle": started.handle})
        )
        .await
        .unwrap_err()
        .code(),
        "E_SCOPE"
    );
    let cancelled = invoke(
        &mut gateway,
        &principal,
        "web.crawl.cancel",
        json!({"handle": started.handle}),
    )
    .await
    .unwrap();
    assert!(matches!(cancelled, ToolOutcome::CrawlCancelled(_)));
    assert!(
        audit
            .events()
            .iter()
            .any(|event| event.decision == AuditDecision::Approved)
    );
}

#[tokio::test]
async fn a3_pending_audit_and_notification_precede_dispatch() {
    let server = MockServer::start().await;
    let audit = Arc::new(Audit::default());
    let notifier = Arc::new(Notifier::default());
    let observed = Arc::new(Mutex::new(Vec::<String>::new()));
    let audit_at_dispatch = Arc::clone(&audit);
    let notifier_at_dispatch = Arc::clone(&notifier);
    let observed_at_dispatch = Arc::clone(&observed);
    Mock::given(method("POST"))
        .and(path("/v2/crawl"))
        .respond_with(move |_request: &wiremock::Request| {
            let events = audit_at_dispatch.events();
            let pending = events
                .iter()
                .find(|event| event.decision == AuditDecision::Pending);
            let keys = notifier_at_dispatch.0.lock().unwrap().clone();
            observed_at_dispatch.lock().unwrap().push(format!(
                "pending={} class={:?} proof={} input={} notify={}",
                pending.is_some(),
                pending.map(|event| event.class),
                pending.is_some_and(|event| event.approval_proof_digest.is_some()),
                pending.is_some_and(|event| event.input_digest.is_some()),
                keys.join(",")
            ));
            ResponseTemplate::new(200).set_body_json(json!({
                "id": "raw-firecrawl-crawl-id",
                "status": "queued"
            }))
        })
        .expect(1)
        .mount(&server)
        .await;
    let ledger: Arc<dyn AuditLedger> = audit.clone();
    let mut gateway = build_gateway_with(
        exa(&server, SearchRegion::Us),
        firecrawl(&server),
        ledger,
        Arc::new(PublicResolver),
        notifier.clone(),
        Arc::new(CellVerifier { fail: false }),
    );
    let principal = principal(SearchGrant::empty(), web_grant());
    let arguments = json!({
        "url": "https://example.com",
        "limit": 2,
        "max_depth": 1
    });
    let ToolOutcome::NeedsApproval(request) = invoke(
        &mut gateway,
        &principal,
        "web.crawl.start",
        arguments.clone(),
    )
    .await
    .unwrap() else {
        panic!("expected a3 gate");
    };
    assert_eq!(request.class, ApprovalClass::A3);
    assert!(
        gateway
            .confirm(&principal, &request, &Confirmation::new("first", true))
            .unwrap()
            .is_none()
    );
    let proof = gateway
        .confirm(&principal, &request, &Confirmation::new("second", true))
        .unwrap()
        .unwrap();
    let outcome = gateway
        .invoke(
            &principal,
            call("web.crawl.start", arguments),
            RequestMeta {
                approval: Some(proof),
                notification_key: Some("announce-a3".into()),
                ..RequestMeta::default()
            },
        )
        .await
        .unwrap();
    assert!(matches!(outcome, ToolOutcome::CrawlStarted(_)));

    let snapshot = observed.lock().unwrap().clone();
    assert_eq!(snapshot.len(), 1);
    let line = &snapshot[0];
    assert!(line.contains("pending=true"), "{line}");
    assert!(line.contains("A3"), "{line}");
    assert!(line.contains("proof=true"), "{line}");
    assert!(line.contains("input=true"), "{line}");
    assert!(line.contains("notify=announce-a3"), "{line}");

    let events = audit.events();
    let pending = events
        .iter()
        .position(|event| event.decision == AuditDecision::Pending)
        .unwrap();
    let final_event = events.len() - 1;
    assert!(pending < final_event);
    assert_eq!(events[final_event].decision, AuditDecision::Approved);
    assert_eq!(notifier.0.lock().unwrap().as_slice(), ["announce-a3"]);
}

#[tokio::test]
async fn batch_is_a1_notified_and_returns_an_artifact() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v2/batch/scrape"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "raw-batch-id",
            "status": "queued"
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v2/batch/scrape/raw-batch-id"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "status": "completed",
            "completed": 1,
            "total": 1,
            "data": [{
                "markdown": "# Docs",
                "metadata": {"statusCode": 200, "sourceURL": "https://example.com/docs"}
            }]
        })))
        .expect(1)
        .mount(&server)
        .await;
    let audit = Arc::new(Audit::default());
    let notifier = Arc::new(Notifier::default());
    let ledger: Arc<dyn AuditLedger> = audit.clone();
    let mut gateway = build_gateway_with(
        exa(&server, SearchRegion::Us),
        firecrawl(&server),
        ledger,
        Arc::new(PublicResolver),
        notifier.clone(),
        Arc::new(CellVerifier { fail: false }),
    );
    let principal = principal(
        SearchGrant::empty(),
        web_grant().max_class(ApprovalClass::A1),
    );
    let outcome = gateway
        .invoke(
            &principal,
            call("web.batch", json!({"urls": ["https://example.com/docs"]})),
            RequestMeta {
                notification_key: Some("announce-batch".into()),
                ..RequestMeta::default()
            },
        )
        .await
        .unwrap();
    assert!(matches!(outcome, ToolOutcome::WebBatch(_)));
    assert_eq!(notifier.0.lock().unwrap().as_slice(), ["announce-batch"]);
    let events = audit.events();
    assert_eq!(events[events.len() - 2].decision, AuditDecision::Pending);
    assert_eq!(events.last().unwrap().decision, AuditDecision::Notified);
    assert_eq!(
        events.last().unwrap().notification_key.as_deref(),
        Some("announce-batch")
    );
    assert!(events.last().unwrap().egress_proof_digest.is_some());
}

#[tokio::test]
async fn cache_purge_is_a2_and_unknown_tools_are_rejected() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/search"))
        .respond_with(exa_success())
        .expect(2)
        .mount(&server)
        .await;
    let audit = Arc::new(Audit::default());
    let mut gateway = build_gateway(
        exa(&server, SearchRegion::Us),
        firecrawl(&server),
        Arc::clone(&audit),
        Arc::new(PublicResolver),
    );
    let principal = principal(search_grant(), WebGrant::empty());
    invoke(
        &mut gateway,
        &principal,
        "search.query",
        json!({"query": "public docs"}),
    )
    .await
    .unwrap();
    let ToolOutcome::NeedsApproval(request) =
        invoke(&mut gateway, &principal, "search.cache.purge", json!({}))
            .await
            .unwrap()
    else {
        panic!("expected purge gate");
    };
    let proof = gateway.approve(&principal, &request, false).unwrap();
    gateway
        .invoke(
            &principal,
            call("search.cache.purge", json!({})),
            RequestMeta {
                approval: Some(proof),
                ..RequestMeta::default()
            },
        )
        .await
        .unwrap();
    invoke(
        &mut gateway,
        &principal,
        "search.query",
        json!({"query": "public docs"}),
    )
    .await
    .unwrap();
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
    let events_before = audit.events().len();
    assert_eq!(
        invoke(&mut gateway, &principal, "web.act", json!({}))
            .await
            .unwrap_err()
            .code(),
        "E_INVALID_TOOL_NAME"
    );
    assert_eq!(audit.events().len(), events_before);
    assert!(
        audit
            .events()
            .iter()
            .all(|event| !event.tool.contains("web.act"))
    );
}

#[tokio::test]
async fn malformed_provider_json_and_missing_cost_are_handled_without_raw_errors() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/search"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("x-exa-processing-region", "us")
                .set_body_string("not-json"),
        )
        .expect(1)
        .mount(&server)
        .await;
    let audit = Arc::new(Audit::default());
    let mut gateway = build_gateway(
        exa(&server, SearchRegion::Us),
        firecrawl(&server),
        audit,
        Arc::new(PublicResolver),
    );
    let principal = principal(search_grant(), WebGrant::empty());
    let error = invoke(
        &mut gateway,
        &principal,
        "search.query",
        json!({"query": "public docs"}),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code(), "E_HTTP");
    assert!(!error.to_string().contains("not-json"));
}

#[tokio::test]
async fn tainted_urls_and_unproven_cells_never_reach_the_provider() {
    let server = MockServer::start().await;
    let mut gateway = build_gateway(
        exa(&server, SearchRegion::Us),
        firecrawl(&server),
        Arc::new(Audit::default()),
        Arc::new(PublicResolver),
    );
    let principal = principal(SearchGrant::empty(), web_grant());
    let tainted = principal
        .clone()
        .with_web_taint(ContentTaint::Authenticated);
    let arguments = json!({"url": "https://example.com/docs"});
    assert_eq!(
        invoke(&mut gateway, &tainted, "web.read", arguments.clone())
            .await
            .unwrap_err()
            .code(),
        "E_WEB_TAINTED_URL"
    );
    assert!(server.received_requests().await.unwrap().is_empty());

    let mut gateway = build_gateway_with(
        exa(&server, SearchRegion::Us),
        firecrawl(&server),
        Arc::new(Audit::default()),
        Arc::new(PublicResolver),
        Arc::new(Notifier::default()),
        Arc::new(CellVerifier { fail: true }),
    );
    assert_eq!(
        invoke(&mut gateway, &principal, "web.read", arguments)
            .await
            .unwrap_err()
            .code(),
        "E_WEB_CELL"
    );
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn dns_rebinding_between_validation_and_connect_is_denied() {
    let server = MockServer::start().await;
    let resolver = SequenceResolver::new(vec![
        vec!["93.184.216.34".parse().unwrap()],
        vec!["10.0.0.1".parse().unwrap()],
    ]);
    let mut gateway = build_gateway(
        exa(&server, SearchRegion::Us),
        firecrawl(&server),
        Arc::new(Audit::default()),
        Arc::new(resolver),
    );
    let principal = principal(SearchGrant::empty(), web_grant());
    let error = invoke(
        &mut gateway,
        &principal,
        "web.read",
        json!({"url": "https://example.com/docs"}),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code(), "E_EGRESS_DENIED");
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn redirect_target_is_revalidated_before_content_is_used() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v2/scrape"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": {
                "markdown": "# Redirected",
                "links": [],
                "metadata": {"sourceURL": "https://example.com/redirected"}
            }
        })))
        .expect(1)
        .mount(&server)
        .await;
    let resolver = SequenceResolver::new(vec![
        vec!["93.184.216.34".parse().unwrap()],
        vec!["93.184.216.34".parse().unwrap()],
        vec!["93.184.216.35".parse().unwrap()],
    ]);
    let mut gateway = build_gateway(
        exa(&server, SearchRegion::Us),
        firecrawl(&server),
        Arc::new(Audit::default()),
        Arc::new(resolver),
    );
    let principal = principal(SearchGrant::empty(), web_grant());
    let error = invoke(
        &mut gateway,
        &principal,
        "web.read",
        json!({"url": "https://example.com/docs"}),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code(), "E_SUBRESOURCE_DENIED");
}

#[tokio::test]
async fn discovered_links_are_revalidated_before_returning_them() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v2/scrape"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": {
                "markdown": "# Docs",
                "links": [
                    {"url": "https://example.com/good", "title": "Good"},
                    {"url": "https://other.example/bad", "title": "Bad"}
                ],
                "metadata": {"statusCode": 200}
            }
        })))
        .expect(1)
        .mount(&server)
        .await;
    let mut gateway = build_gateway(
        exa(&server, SearchRegion::Us),
        firecrawl(&server),
        Arc::new(Audit::default()),
        Arc::new(PublicResolver),
    );
    let principal = principal(SearchGrant::empty(), web_grant());
    let outcome = invoke(
        &mut gateway,
        &principal,
        "web.read",
        json!({"url": "https://example.com/docs"}),
    )
    .await
    .unwrap();
    let ToolOutcome::WebRead(read) = outcome else {
        panic!("expected web read");
    };
    assert_eq!(read.links.len(), 1);
    assert!(read.links[0].url.contains("example.com/good"));
}

#[tokio::test]
async fn cache_hit_keeps_original_retrieval_time_and_avoided_estimate() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/search"))
        .respond_with(exa_success())
        .expect(1)
        .mount(&server)
        .await;
    let clock = FixedClock::new();
    let mut gateway = WebToolsGateway::new(
        exa(&server, SearchRegion::Us),
        firecrawl(&server),
        clock.clone(),
        Arc::new(Audit::default()),
        Box::new(test_cache()),
        Arc::new(Artifacts::default()),
        Arc::new(PublicResolver),
        Arc::new(Notifier::default()),
        Arc::new(CellVerifier { fail: false }),
        egress_proof(),
        crate::test_accounting::owned_accounting(),
    );
    let principal = principal(search_grant(), WebGrant::empty());
    let first = invoke(
        &mut gateway,
        &principal,
        "search.query",
        json!({"query": "official SDK documentation"}),
    )
    .await
    .unwrap();
    let ToolOutcome::Search(first) = first else {
        panic!("expected search result");
    };
    clock.set(NOW + 60_000);
    let second = invoke(
        &mut gateway,
        &principal,
        "search.query",
        json!({"query": "official SDK documentation"}),
    )
    .await
    .unwrap();
    let ToolOutcome::Search(second) = second else {
        panic!("expected cached search result");
    };
    assert!(second.cache.hit);
    assert_eq!(
        second.provenance.retrieved_at,
        first.provenance.retrieved_at
    );
    assert_ne!(
        second.provenance.retrieved_at,
        Timestamp::from_millis(NOW + 60_000)
    );
    assert_eq!(
        second.cost.estimated_usd_micros,
        first.cost.estimated_usd_micros
    );
    assert_eq!(second.cost.actual_usd_micros, 0);
}

#[tokio::test]
async fn every_effect_records_a_pending_event_and_reconciles_it() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/search"))
        .respond_with(exa_success())
        .expect(1)
        .mount(&server)
        .await;
    let audit = Arc::new(Audit::default());
    let mut gateway = build_gateway(
        exa(&server, SearchRegion::Us),
        firecrawl(&server),
        Arc::clone(&audit),
        Arc::new(PublicResolver),
    );
    let principal = principal(search_grant(), WebGrant::empty());
    invoke(
        &mut gateway,
        &principal,
        "search.query",
        json!({"query": "public docs"}),
    )
    .await
    .unwrap();
    invoke(&mut gateway, &principal, "search.status", json!({}))
        .await
        .unwrap();
    let events = audit.events();
    let pending = events
        .iter()
        .filter(|event| event.decision == AuditDecision::Pending)
        .count();
    assert_eq!(pending, 2);
    assert_eq!(events.last().unwrap().decision, AuditDecision::Allowed);
}

#[tokio::test]
async fn final_audit_failure_reopens_recovery_on_the_next_call() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/search"))
        .respond_with(exa_success())
        .mount(&server)
        .await;
    let audit = Arc::new(Audit::default());
    // First write is the `Pending` intent; the second is the final event.
    audit.fail_on(2);
    let mut gateway = build_gateway(
        exa(&server, SearchRegion::Us),
        firecrawl(&server),
        Arc::clone(&audit),
        Arc::new(PublicResolver),
    );
    let principal = principal(search_grant(), WebGrant::empty());
    let arguments = json!({"query": "public docs"});
    assert_eq!(
        invoke(&mut gateway, &principal, "search.query", arguments.clone())
            .await
            .unwrap_err(),
        ToolError::Audit
    );
    assert!(
        !audit
            .events()
            .iter()
            .any(|event| event.error_code.as_deref() == Some(INTERRUPTED_CODE))
    );

    // With the sink healthy, the next invocation closes the orphaned intent.
    audit.allow_all_writes();
    invoke(&mut gateway, &principal, "search.query", arguments)
        .await
        .unwrap();
    assert!(
        audit
            .events()
            .iter()
            .any(|event| event.error_code.as_deref() == Some(INTERRUPTED_CODE))
    );
}

#[tokio::test]
async fn failed_pending_begin_leaves_no_orphan_pending_event() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/search"))
        .respond_with(exa_success())
        .mount(&server)
        .await;
    let audit = Arc::new(Audit::default());
    audit.fail_on(1);
    let mut gateway = build_gateway(
        exa(&server, SearchRegion::Us),
        firecrawl(&server),
        Arc::clone(&audit),
        Arc::new(PublicResolver),
    );
    let principal = principal(search_grant(), WebGrant::empty());
    assert_eq!(
        invoke(
            &mut gateway,
            &principal,
            "search.query",
            json!({"query": "public docs"})
        )
        .await
        .unwrap_err(),
        ToolError::Audit
    );
    assert!(server.received_requests().await.unwrap().is_empty());
    assert!(
        audit
            .events()
            .iter()
            .all(|event| event.decision != AuditDecision::Pending)
    );
}

use sheeps_core::accounting::{AccountingIdentity, AccountingStore, BudgetUsage};

use crate::protocol::SearchStatusOutcome;
use crate::test_accounting::spied_accounting;

fn gateway_for(
    server: &MockServer,
    clock: Arc<FixedClock>,
    accounting: Arc<dyn AccountingStore>,
) -> WebToolsGateway {
    WebToolsGateway::new(
        exa(server, SearchRegion::Us),
        firecrawl(server),
        clock,
        Arc::new(Audit::default()),
        Box::new(test_cache()),
        Arc::new(Artifacts::default()),
        Arc::new(PublicResolver),
        Arc::new(Notifier::default()),
        Arc::new(CellVerifier { fail: false }),
        egress_proof(),
        accounting,
    )
}

async fn status_of(gateway: &mut WebToolsGateway, principal: &Principal) -> SearchStatusOutcome {
    let ToolOutcome::SearchStatus(status) = invoke(gateway, principal, "search.status", json!({}))
        .await
        .unwrap()
    else {
        panic!("expected search status");
    };
    status
}

#[tokio::test]
async fn ambiguous_provider_failure_keeps_its_reservation() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/search"))
        .respond_with(ResponseTemplate::new(500).set_body_json(json!({"error": "upstream"})))
        .mount(&server)
        .await;
    let (accounting, calls) = spied_accounting();
    let mut gateway = gateway_for(&server, FixedClock::new(), accounting);
    let principal = principal(search_grant(), WebGrant::empty());
    let error = invoke(
        &mut gateway,
        &principal,
        "search.query",
        json!({"query": "unknown outcome"}),
    )
    .await
    .unwrap_err();
    assert!(matches!(
        error,
        ToolError::SearchUnavailable | ToolError::SearchTimeout
    ));
    assert_eq!(
        calls.release.load(Ordering::SeqCst),
        0,
        "an unknown outcome is never released"
    );
    let status = status_of(&mut gateway, &principal).await;
    assert!(
        status.query_spent_usd_micros > 0,
        "the estimate stays reserved"
    );
}

#[tokio::test]
async fn definitive_refusal_releases_the_reservation() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/search"))
        .respond_with(ResponseTemplate::new(402).set_body_json(json!({
            "error": "NO_MORE_CREDITS",
            "tag": "NO_MORE_CREDITS"
        })))
        .expect(1)
        .mount(&server)
        .await;
    let (accounting, calls) = spied_accounting();
    let mut gateway = gateway_for(&server, FixedClock::new(), accounting);
    let principal = principal(search_grant(), WebGrant::empty());
    let error = invoke(
        &mut gateway,
        &principal,
        "search.query",
        json!({"query": "credit refused"}),
    )
    .await
    .unwrap_err();
    assert_eq!(error, ToolError::Budget("provider"));
    assert_eq!(calls.release.load(Ordering::SeqCst), 1);
    let status = status_of(&mut gateway, &principal).await;
    assert_eq!(status.query_spent_usd_micros, 0);
}

#[tokio::test]
async fn settlement_stays_on_the_reservation_day() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/search"))
        .respond_with(exa_success())
        .expect(1)
        .mount(&server)
        .await;
    let clock = FixedClock::new();
    let (accounting, _calls) = spied_accounting();
    let mut gateway = gateway_for(&server, Arc::clone(&clock), Arc::clone(&accounting));
    let principal = principal(search_grant(), WebGrant::empty());
    invoke(
        &mut gateway,
        &principal,
        "search.query",
        json!({"query": "settled on day zero"}),
    )
    .await
    .unwrap();
    let identity = AccountingIdentity {
        workspace_id: principal.workspace_id.clone(),
        bot_id: principal.bot_id,
        run_id: principal.run_id,
    };
    let day = NOW / 86_400_000;
    clock.set(NOW + 86_400_000);
    let next_day = status_of(&mut gateway, &principal).await;
    assert_eq!(next_day.daily_spent_usd_micros, 0);
    assert_eq!(
        accounting
            .status(&identity, day)
            .unwrap()
            .daily
            .spent_micros,
        7_000
    );
    assert_eq!(
        accounting.status(&identity, day + 1).unwrap().daily,
        BudgetUsage::default()
    );
}

#[tokio::test]
async fn exhausted_query_quota_refuses_before_dispatch() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/search"))
        .respond_with(exa_success())
        .expect(1)
        .mount(&server)
        .await;
    let (accounting, calls) = spied_accounting();
    let mut gateway = gateway_for(&server, FixedClock::new(), accounting);
    let principal = principal(search_grant().call_caps(1, 1), WebGrant::empty());
    invoke(
        &mut gateway,
        &principal,
        "search.query",
        json!({"query": "first query"}),
    )
    .await
    .unwrap();
    let error = invoke(
        &mut gateway,
        &principal,
        "search.query",
        json!({"query": "second query"}),
    )
    .await
    .unwrap_err();
    assert_eq!(error, ToolError::Quota("query_calls"));
    assert_eq!(calls.reserve.load(Ordering::SeqCst), 2);
    assert_eq!(calls.release.load(Ordering::SeqCst), 1);
    assert_eq!(
        server
            .received_requests()
            .await
            .map_or(0, |requests| requests.len()),
        1,
        "the refused call never reached the provider"
    );
}

#[tokio::test]
async fn exhausted_run_budget_refuses_before_dispatch() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/search"))
        .respond_with(exa_success())
        .expect(0)
        .mount(&server)
        .await;
    let (accounting, calls) = spied_accounting();
    let mut gateway = gateway_for(&server, FixedClock::new(), accounting);
    let principal = principal(search_grant().run_budget_micros(1), WebGrant::empty());
    let error = invoke(
        &mut gateway,
        &principal,
        "search.query",
        json!({"query": "budget refused"}),
    )
    .await
    .unwrap_err();
    assert_eq!(error, ToolError::Budget("run"));
    assert_eq!(calls.reserve.load(Ordering::SeqCst), 1);
    assert_eq!(calls.release.load(Ordering::SeqCst), 0);
    assert_eq!(
        server
            .received_requests()
            .await
            .map_or(0, |requests| requests.len()),
        0
    );
}
