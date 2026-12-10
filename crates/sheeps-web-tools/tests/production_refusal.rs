//! Production composition egress confinement & end-to-end integration tests.
//!
//! Integration tests link `sheeps-web-tools` without `cfg(test)`, exercising
//! the real production constructor (`WebToolsComposition::new` and
//! `WebToolsComposition::wire_local_cell`).

use std::net::IpAddr;
use std::path::Path;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::json;
use sheeps_core::accounting::{AccountingIdentity, AccountingStore};
use sheeps_core::hash::ContentHash;
use sheeps_core::ids::{BotId, RunId};
use sheeps_core::ports::Clock;
use sheeps_store::Store;
use sheeps_store::accounting::StoreAccounting;
use sheeps_web_tools::authorization::{
    Principal, RequestMeta, SearchGrant, SearchRegion, ToolCall, WebGrant,
};
use sheeps_web_tools::class::{SearchTool, WebTool};
use sheeps_web_tools::egress::{OriginAllowlist, VerifiedEgressCell};
use sheeps_web_tools::error::{ToolError, ToolResult};
use sheeps_web_tools::ports::{EgressProof, NotificationSink};
use sheeps_web_tools::protocol::{CacheLayer, ToolOutcome};
use sheeps_web_tools::search::SqliteSearchCacheStore;
use sheeps_web_tools::web::AddressResolver;
use sheeps_web_tools::{
    CompositionBuilder, DurableAudit, LocalArtifactStore, LocalCellWiring, SystemClock,
    SystemResolver, WebToolsComposition, WebToolsSecrets, execution_binding_digest,
};
use tokio::net::TcpListener;
use ulid::Ulid;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[derive(Default)]
struct Notifier;

#[async_trait]
impl NotificationSink for Notifier {
    async fn notify(&self, _key: &str, _message: &str) -> ToolResult<()> {
        Ok(())
    }
}

struct PublicResolver;

#[async_trait]
impl AddressResolver for PublicResolver {
    async fn resolve(&self, _host: &str, _port: u16) -> ToolResult<Vec<IpAddr>> {
        Ok(vec!["93.184.216.34".parse().unwrap()])
    }
}

fn secrets() -> WebToolsSecrets {
    WebToolsSecrets::load(
        |name| match name {
            "FIRECRAWL_CLOUD" => Some("off".to_owned()),
            "EXA_API_KEY" => Some("fake-exa-key".to_owned()),
            "FIRECRAWL_LOCAL_TOKEN" => Some("fake-firecrawl-token".to_owned()),
            _ => None,
        },
        None,
        None,
    )
    .unwrap()
}

fn netns_root(dir: &Path) -> std::path::PathBuf {
    let root = dir.join("netns");
    std::fs::create_dir_all(&root).unwrap();
    #[cfg(unix)]
    {
        let link = root.join("web-cell");
        if !link.exists() {
            std::os::unix::fs::symlink("/proc/self/ns/net", link).unwrap();
        }
    }
    root
}

fn sample_principal(web: WebGrant, search: SearchGrant) -> Principal {
    Principal::new(
        BotId::from_ulid(Ulid::from(1_u128)),
        RunId::from_ulid(Ulid::from(2_u128)),
        "workspace",
    )
    .unwrap()
    .with_web_grant(web)
    .with_search_grant(search)
}

#[test]
fn unverified_egress_is_refused_in_production() {
    let directory = tempfile::tempdir().unwrap();
    let grant = WebGrant::empty().allow_origin("https://example.com");
    let principal = sample_principal(grant.clone(), SearchGrant::empty());
    let store = Store::open(directory.path().join("herd.sqlite3")).unwrap();
    let accounting = StoreAccounting::new(Arc::new(Mutex::new(store))).unwrap();
    let cell = ContentHash::compute_bytes(b"production-refusal-cell");
    let allowlist = OriginAllowlist::from_grant(&grant).unwrap();
    let proof = EgressProof::new("web-cell", "http://127.0.0.1:3128", cell)
        .unwrap()
        .with_binding(allowlist.digest(), execution_binding_digest(&principal));
    // Omitting `verified_egress_cell` must fail closed with `EgressCellUnverified`.
    let builder = CompositionBuilder::new()
        .clock(Arc::new(SystemClock))
        .secrets(secrets())
        .ledger(DurableAudit::open(directory.path().join("audit.sqlite3")).unwrap())
        .cache(SqliteSearchCacheStore::open(directory.path().join("cache.sqlite3")).unwrap())
        .artifacts(Arc::new(LocalArtifactStore::new(
            directory.path().join("artifacts"),
        )))
        .resolver(Arc::new(SystemResolver))
        .notifier(Arc::new(Notifier))
        .egress_proof(proof.clone())
        .grant(grant.clone())
        .principal(principal.clone())
        .cell_digest(cell)
        .exa_region(SearchRegion::Us)
        .firecrawl_endpoint("http://127.0.0.1:3002")
        .accounting(Arc::new(accounting));
    assert_eq!(
        WebToolsComposition::new(builder).unwrap_err(),
        ToolError::EgressCellUnverified
    );

    // A public Firecrawl endpoint must also be refused by `VerifiedEgressCell`.
    let netns = netns_root(directory.path());
    assert_eq!(
        VerifiedEgressCell::verify_with_netns_root(
            proof.clone(),
            allowlist.clone(),
            cell,
            execution_binding_digest(&principal),
            "https://api.firecrawl.dev",
            Some("off"),
            &netns,
        )
        .unwrap_err(),
        ToolError::EgressCellUnverified
    );

    // An absent/missing netns must fail closed.
    let missing_netns = directory.path().join("missing-netns");
    std::fs::create_dir_all(&missing_netns).unwrap();
    assert_eq!(
        VerifiedEgressCell::verify_with_netns_root(
            proof,
            allowlist,
            cell,
            execution_binding_digest(&principal),
            "http://127.0.0.1:3002",
            Some("off"),
            &missing_netns,
        )
        .unwrap_err(),
        ToolError::EgressCellUnverified
    );
}

#[cfg(unix)]
#[test]
fn verified_local_egress_succeeds_in_production() {
    let directory = tempfile::tempdir().unwrap();
    let netns = netns_root(directory.path());
    let grant = WebGrant::empty()
        .tools([WebTool::Read])
        .allow_origin("https://example.com");
    let search = SearchGrant::empty().tools([SearchTool::Query]);
    let principal = sample_principal(grant.clone(), search);
    let store = Store::open(directory.path().join("herd.sqlite3")).unwrap();
    let accounting = Arc::new(StoreAccounting::new(Arc::new(Mutex::new(store))).unwrap());
    let cell = ContentHash::compute_bytes(b"verified-production-cell");

    let composition = WebToolsComposition::wire_local_cell(LocalCellWiring {
        audit_path: directory.path().join("audit.sqlite3"),
        cache_path: directory.path().join("cache.sqlite3"),
        artifacts_dir: directory.path().join("artifacts"),
        secrets: secrets(),
        accounting,
        notifier: Arc::new(Notifier),
        grant,
        principal,
        exa_region: SearchRegion::Us,
        exa_endpoint: None,
        firecrawl_endpoint: "http://127.0.0.1:3002".to_owned(),
        netns: "web-cell".to_owned(),
        proxy_endpoint: "http://127.0.0.1:3128".to_owned(),
        cell_digest: cell,
        netns_root: Some(netns),
        firecrawl_cloud_setting: Some("off".to_owned()),
        policy_version: None,
        limits: None,
    });
    assert!(composition.is_ok());
}

#[cfg(unix)]
#[tokio::test]
async fn production_composition_executes_against_local_fake_servers_and_persists_state() {
    let directory = tempfile::tempdir().unwrap();
    let netns = netns_root(directory.path());
    let grant = WebGrant::empty()
        .tools([WebTool::Read])
        .allow_origin("https://example.com");
    let search = SearchGrant {
        tools: [SearchTool::Query].into_iter().collect(),
        ..SearchGrant::empty()
    };
    let principal = sample_principal(grant.clone(), search);
    let store = Store::open(directory.path().join("herd.sqlite3")).unwrap();
    let accounting = Arc::new(StoreAccounting::new(Arc::new(Mutex::new(store))).unwrap());
    let cell = ContentHash::compute_bytes(b"e2e-production-cell");

    let exa_server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/search"))
        .and(header("x-api-key", "fake-exa-key"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("x-exa-processing-region", "us")
                .set_body_json(json!({
                    "requestId": "req-prod-1",
                    "searchTime": 10.0,
                    "results": [{
                        "title": "Example Docs",
                        "url": "https://example.com/docs",
                        "publishedDate": "2026-11-01T00:00:00Z",
                        "highlights": ["Verified local cell snippet"]
                    }],
                    "notices": [],
                    "costDollars": {"total": 0.005}
                })),
        )
        .expect(1)
        .mount(&exa_server)
        .await;

    let firecrawl_server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v2/scrape"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "source": "local",
            "data": {
                "markdown": "# Example Page\n\nVerified local Firecrawl read.",
                "links": [],
                "metadata": {
                    "source": "local",
                    "statusCode": 200,
                    "sourceURL": "https://example.com/"
                }
            }
        })))
        .expect(1)
        .mount(&firecrawl_server)
        .await;

    let proxy_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy_port = proxy_listener.local_addr().unwrap().port();
    let proxy_endpoint = format!("http://127.0.0.1:{proxy_port}");

    let audit_path = directory.path().join("audit.sqlite3");
    let cache_path = directory.path().join("cache.sqlite3");

    let mut origins: Vec<String> = grant.origins.iter().cloned().collect();
    origins.push(SearchRegion::Us.endpoint().to_owned());
    let allowlist = OriginAllowlist::new(origins).unwrap();
    let execution = execution_binding_digest(&principal);
    let proof = EgressProof::new("web-cell", &proxy_endpoint, cell)
        .unwrap()
        .with_binding(allowlist.digest(), execution);
    let verified = VerifiedEgressCell::verify_with_netns_root(
        proof.clone(),
        allowlist,
        cell,
        execution,
        firecrawl_server.uri(),
        Some("off"),
        &netns,
    )
    .unwrap();

    let mut composition = WebToolsComposition::new(
        CompositionBuilder::new()
            .clock(Arc::new(SystemClock))
            .secrets(secrets())
            .ledger(DurableAudit::open(&audit_path).unwrap())
            .cache(SqliteSearchCacheStore::open(&cache_path).unwrap())
            .artifacts(Arc::new(LocalArtifactStore::new(
                directory.path().join("artifacts"),
            )))
            .resolver(Arc::new(PublicResolver))
            .notifier(Arc::new(Notifier))
            .egress_proof(proof)
            .verified_egress_cell(verified)
            .grant(grant)
            .principal(principal.clone())
            .cell_digest(cell)
            .exa_region(SearchRegion::Us)
            .exa_endpoint(exa_server.uri())
            .firecrawl_endpoint(firecrawl_server.uri())
            .accounting(Arc::clone(&accounting) as Arc<dyn AccountingStore>),
    )
    .unwrap();

    let proxy = composition.proxy();
    let proxy_task = tokio::spawn(async move {
        let _ = proxy.serve(proxy_listener).await;
    });

    // 1. First `search.query` hits fake Exa HTTP server and debits StoreAccounting.
    let search_call = ToolCall {
        name: "search.query".to_owned(),
        arguments: json!({"query": "example documentation"}),
    };
    let first_search = composition
        .invoke(&principal, search_call.clone(), RequestMeta::default())
        .await
        .unwrap();
    match first_search {
        ToolOutcome::Search(outcome) => {
            assert_eq!(outcome.results.len(), 1);
            assert_eq!(outcome.cache.layer, None);
        }
        other => panic!("unexpected search outcome: {other:?}"),
    }

    let utc_day = SystemClock.now().as_millis() / 86_400_000;
    let identity = AccountingIdentity {
        workspace_id: principal.workspace_id.clone(),
        bot_id: principal.bot_id,
        run_id: principal.run_id,
    };
    let status = accounting.status(&identity, utc_day).unwrap();
    assert_eq!(status.query_calls, 1);
    assert!(status.search.spent_micros > 0);

    // 2. Second identical `search.query` hits `SqliteSearchCacheStore` (L2 after L1 or L2 directly)
    //    and never hits the Exa mock a second time (`expect(1)` on `exa_server`).
    let second_search = composition
        .invoke(&principal, search_call, RequestMeta::default())
        .await
        .unwrap();
    match second_search {
        ToolOutcome::Search(outcome) => {
            assert!(matches!(
                outcome.cache.layer,
                Some(CacheLayer::L1 | CacheLayer::L2)
            ));
        }
        other => panic!("unexpected cached search outcome: {other:?}"),
    }

    // 3. `web.read` verifies the live proxy + netns and calls fake Firecrawl Local.
    let web_call = ToolCall {
        name: "web.read".to_owned(),
        arguments: json!({"url": "https://example.com/"}),
    };
    let web_outcome = composition
        .invoke(&principal, web_call.clone(), RequestMeta::default())
        .await
        .unwrap();
    assert!(matches!(web_outcome, ToolOutcome::WebRead(_)));

    // 4. Stopping the proxy makes `web.read` fail closed with `EgressCellUnverified`.
    proxy_task.abort();
    let _ = proxy_task.await;
    assert_eq!(
        composition
            .invoke(&principal, web_call, RequestMeta::default())
            .await
            .unwrap_err(),
        ToolError::EgressCellUnverified
    );

    // 5. Verify `SqliteAuditLedger` hash chain integrity on disk.
    let ledger = DurableAudit::open(&audit_path).unwrap();
    let head = ledger.ledger().head_hash().unwrap();
    let entries = ledger.ledger().verify_chain().unwrap();
    assert!(entries >= 3);
    assert_eq!(
        ledger.ledger().verify_chain_against(&head).unwrap(),
        entries
    );
}
