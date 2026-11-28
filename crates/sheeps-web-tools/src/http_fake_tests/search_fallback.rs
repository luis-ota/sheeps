//! Stale-cache fallback is only for transient provider failures. An
//! undocumented status is an unknown outcome: it never serves an old entry.

use super::*;

use sheeps_core::accounting::AccountingStore;

use crate::protocol::SearchStatusOutcome;
use crate::test_accounting::{Reply, ScriptedTransport, spied_accounting};

const QUERY: &str = "official SDK documentation";
const STALE_AFTER_MS: u64 = 2 * 60 * 60 * 1_000;

fn strict_grant() -> SearchGrant {
    search_grant().allow_auto_degrade(false).call_caps(5, 0)
}

fn scripted_gateway(
    exa: Arc<ScriptedTransport>,
    accounting: Arc<dyn AccountingStore>,
    clock: Arc<FixedClock>,
) -> WebToolsGateway {
    let exa = ExaClient::with_endpoint(
        SearchRegion::Us,
        "http://127.0.0.1:9",
        SecretString::from("fake-exa-key"),
        exa,
        RetryPolicy {
            status_attempts: 3,
            transport_attempts: 2,
            base_backoff_ms: 0,
        },
    )
    .unwrap();
    let firecrawl = FirecrawlClient::with_transport(
        "http://127.0.0.1:3002",
        SecretString::from("fake-local-token"),
        ScriptedTransport::new([]),
        Duration::from_secs(2),
    )
    .unwrap();
    WebToolsGateway::new(
        exa,
        firecrawl,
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

async fn query(gateway: &mut WebToolsGateway, principal: &Principal) -> ToolResult<ToolOutcome> {
    invoke(gateway, principal, "search.query", json!({"query": QUERY})).await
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
async fn undocumented_status_never_serves_a_stale_entry() {
    for status in [404, 302, 408] {
        let (accounting, calls) = spied_accounting();
        let exa = ScriptedTransport::new([Reply::ExaSuccess, Reply::Status(status)]);
        let clock = FixedClock::new();
        let mut gateway = scripted_gateway(exa.clone(), accounting, clock.clone());
        let principal = principal(strict_grant(), WebGrant::empty());
        query(&mut gateway, &principal).await.unwrap();

        clock.set(NOW + STALE_AFTER_MS);
        assert_eq!(
            query(&mut gateway, &principal).await.unwrap_err(),
            ToolError::SearchUndocumentedStatus,
            "status {status} must not fall back to the old entry"
        );
        assert_eq!(
            exa.sends(),
            2,
            "no retry or degradation for status {status}"
        );
        assert_eq!(
            calls.release.load(Ordering::SeqCst),
            0,
            "an unknown outcome keeps the reservation for status {status}"
        );
    }
}

#[tokio::test]
async fn unavailable_provider_serves_the_stale_entry_as_control() {
    // Same seeded entry and clock as the undocumented case: only the status
    // class differs, so the refusal above is caused by the status, not the cache.
    let (accounting, calls) = spied_accounting();
    let exa = ScriptedTransport::new([
        Reply::ExaSuccess,
        Reply::Status(503),
        Reply::Status(503),
        Reply::Status(503),
    ]);
    let clock = FixedClock::new();
    let mut gateway = scripted_gateway(exa.clone(), accounting, clock.clone());
    let principal = principal(strict_grant(), WebGrant::empty());
    query(&mut gateway, &principal).await.unwrap();

    clock.set(NOW + STALE_AFTER_MS);
    let ToolOutcome::Search(result) = query(&mut gateway, &principal).await.unwrap() else {
        panic!("expected the stale search result");
    };
    assert!(result.cache.stale);
    assert_eq!(exa.sends(), 4, "one success and three 503 attempts");
    assert_eq!(
        calls.release.load(Ordering::SeqCst),
        0,
        "an ambiguous 5xx keeps the reservation"
    );
}

#[tokio::test]
async fn region_tagged_403_is_a_region_refusal_that_releases_the_reservation() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/search"))
        .respond_with(ResponseTemplate::new(403).set_body_json(json!({
            "error": "REGION_NOT_ALLOWED",
            "tag": "REGION_NOT_ALLOWED"
        })))
        .expect(1)
        .mount(&server)
        .await;
    let (accounting, calls) = spied_accounting();
    let mut gateway = WebToolsGateway::new(
        exa(&server, SearchRegion::Us),
        firecrawl(&server),
        FixedClock::new(),
        Arc::new(Audit::default()),
        Box::new(test_cache()),
        Arc::new(Artifacts::default()),
        Arc::new(PublicResolver),
        Arc::new(Notifier::default()),
        Arc::new(CellVerifier { fail: false }),
        egress_proof(),
        accounting,
    );
    let principal = principal(search_grant(), WebGrant::empty());
    let error = query(&mut gateway, &principal).await.unwrap_err();
    assert_eq!(error, ToolError::SearchRegion);
    assert_eq!(error.code(), "E_SEARCH_REGION");
    assert_eq!(
        calls.release.load(Ordering::SeqCst),
        1,
        "a definitive region refusal releases the reservation"
    );
    let status = status_of(&mut gateway, &principal).await;
    assert_eq!(status.query_spent_usd_micros, 0);
}
