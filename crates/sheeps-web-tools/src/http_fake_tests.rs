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

mod accounting;
mod search_fallback;
mod web;
