use super::*;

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

use crate::test_accounting::{Reply, ScriptedTransport};

const DAY_MS: u64 = 86_400_000;

fn scripted_gateway(
    exa: Arc<ScriptedTransport>,
    firecrawl: Arc<ScriptedTransport>,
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
        firecrawl,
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

fn principal_of(bot: BotId, search: SearchGrant, web: WebGrant) -> Principal {
    Principal::new(bot, RunId::from_ulid(Ulid::new()), "workspace-a")
        .unwrap()
        .with_search_grant(search)
        .with_web_grant(web)
}

fn new_bot() -> BotId {
    BotId::from_ulid(Ulid::new())
}

/// Grant for a run that never degrades to a lite retry, so each scripted
/// reply is exactly one provider attempt.
fn strict_search_grant(queries: u32) -> SearchGrant {
    search_grant()
        .allow_auto_degrade(false)
        .call_caps(queries, 0)
}

async fn query(
    gateway: &mut WebToolsGateway,
    principal: &Principal,
    text: &str,
) -> ToolResult<ToolOutcome> {
    invoke(gateway, principal, "search.query", json!({"query": text})).await
}

#[tokio::test]
async fn server_error_then_rate_limit_keeps_the_reservation() {
    let (accounting, calls) = spied_accounting();
    let exa = ScriptedTransport::new([Reply::Status(500), Reply::Status(429), Reply::Status(429)]);
    let mut gateway = scripted_gateway(
        exa.clone(),
        ScriptedTransport::new([]),
        accounting,
        FixedClock::new(),
    );
    let principal = principal(strict_search_grant(5), WebGrant::empty());
    assert_eq!(
        query(&mut gateway, &principal, "limited after a 5xx")
            .await
            .unwrap_err(),
        ToolError::RateLimit("exa")
    );
    assert_eq!(exa.sends(), 3);
    assert_eq!(calls.release.load(Ordering::SeqCst), 0);
    assert!(
        status_of(&mut gateway, &principal)
            .await
            .query_spent_usd_micros
            > 0
    );
}

#[tokio::test]
async fn timeout_then_bad_request_keeps_the_reservation() {
    let (accounting, calls) = spied_accounting();
    let exa = ScriptedTransport::new([Reply::Fail(ToolError::HttpTimeout), Reply::Status(400)]);
    let mut gateway = scripted_gateway(
        exa.clone(),
        ScriptedTransport::new([]),
        accounting,
        FixedClock::new(),
    );
    let principal = principal(strict_search_grant(5), WebGrant::empty());
    assert_eq!(
        query(&mut gateway, &principal, "refused after a timeout")
            .await
            .unwrap_err(),
        ToolError::SearchBadRequest
    );
    assert_eq!(exa.sends(), 2);
    assert_eq!(calls.release.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn pure_rate_limit_releases_the_reservation() {
    let (accounting, calls) = spied_accounting();
    let exa = ScriptedTransport::new([Reply::Status(429), Reply::Status(429), Reply::Status(429)]);
    let mut gateway = scripted_gateway(
        exa.clone(),
        ScriptedTransport::new([]),
        accounting,
        FixedClock::new(),
    );
    let principal = principal(strict_search_grant(5), WebGrant::empty());
    assert_eq!(
        query(&mut gateway, &principal, "limited without any charge risk")
            .await
            .unwrap_err(),
        ToolError::RateLimit("exa")
    );
    assert_eq!(calls.release.load(Ordering::SeqCst), 1);
    assert_eq!(
        status_of(&mut gateway, &principal)
            .await
            .query_spent_usd_micros,
        0
    );
}

#[tokio::test]
async fn undocumented_statuses_keep_the_reservation() {
    for status in [408, 404, 302] {
        let (accounting, calls) = spied_accounting();
        let exa = ScriptedTransport::new([Reply::Status(status)]);
        let mut gateway = scripted_gateway(
            exa.clone(),
            ScriptedTransport::new([]),
            accounting,
            FixedClock::new(),
        );
        let principal = principal(strict_search_grant(5), WebGrant::empty());
        assert_eq!(
            query(&mut gateway, &principal, "undocumented status")
                .await
                .unwrap_err(),
            ToolError::SearchUndocumentedStatus,
            "status {status}"
        );
        assert_eq!(exa.sends(), 1, "status {status}");
        assert_eq!(calls.release.load(Ordering::SeqCst), 0, "status {status}");
    }
}

#[tokio::test]
async fn documented_refusals_release_the_reservation() {
    for (status, error) in [
        (400, ToolError::SearchBadRequest),
        (401, ToolError::SearchAuth),
        (402, ToolError::Budget("provider")),
        (403, ToolError::SearchDenied),
    ] {
        let (accounting, calls) = spied_accounting();
        let exa = ScriptedTransport::new([Reply::Status(status)]);
        let mut gateway = scripted_gateway(
            exa,
            ScriptedTransport::new([]),
            accounting,
            FixedClock::new(),
        );
        let principal = principal(strict_search_grant(5), WebGrant::empty());
        assert_eq!(
            query(&mut gateway, &principal, "documented refusal")
                .await
                .unwrap_err(),
            error,
            "status {status}"
        );
        assert_eq!(calls.release.load(Ordering::SeqCst), 1, "status {status}");
    }
}

#[tokio::test]
async fn bot_minute_window_spans_runs_and_refuses_before_dispatch() {
    let (accounting, _calls) = spied_accounting();
    let exa = ScriptedTransport::new(vec![Reply::Status(429); 60]);
    let mut gateway = scripted_gateway(
        exa.clone(),
        ScriptedTransport::new([]),
        accounting,
        FixedClock::new(),
    );
    let bot = new_bot();
    for run in 0..2 {
        let principal = principal_of(bot, strict_search_grant(10), WebGrant::empty());
        for index in 0..10 {
            assert_eq!(
                query(&mut gateway, &principal, &format!("run {run} call {index}"))
                    .await
                    .unwrap_err(),
                ToolError::RateLimit("exa")
            );
        }
    }
    let principal = principal_of(bot, strict_search_grant(10), WebGrant::empty());
    let sends = exa.sends();
    assert_eq!(sends, 60);
    assert_eq!(
        query(&mut gateway, &principal, "twenty-first call of the bot")
            .await
            .unwrap_err(),
        ToolError::RateLimit("sheep_search_minute")
    );
    assert_eq!(exa.sends(), sends, "refused before any provider request");
}

#[tokio::test]
async fn store_wide_provider_window_spans_bots_and_refuses_before_dispatch() {
    let (accounting, _calls) = spied_accounting();
    let exa = ScriptedTransport::new(vec![Reply::Status(429); 75]);
    let mut gateway = scripted_gateway(
        exa.clone(),
        ScriptedTransport::new([]),
        accounting,
        FixedClock::new(),
    );
    let first_bot = new_bot();
    let second_bot = new_bot();
    for (bot, runs, calls_per_run) in [(first_bot, 2, 10), (second_bot, 1, 5)] {
        for run in 0..runs {
            let principal = principal_of(bot, strict_search_grant(10), WebGrant::empty());
            for index in 0..calls_per_run {
                assert_eq!(
                    query(
                        &mut gateway,
                        &principal,
                        &format!("bot run {run} call {index}")
                    )
                    .await
                    .unwrap_err(),
                    ToolError::RateLimit("exa")
                );
            }
        }
    }
    let principal = principal_of(second_bot, strict_search_grant(10), WebGrant::empty());
    let sends = exa.sends();
    assert_eq!(sends, 75);
    assert_eq!(
        query(&mut gateway, &principal, "twenty-sixth call in the second")
            .await
            .unwrap_err(),
        ToolError::RateLimit("exa_team_second")
    );
    assert_eq!(exa.sends(), sends);
}

#[tokio::test]
async fn exhausted_deep_quota_refuses_before_dispatch() {
    let (accounting, calls) = spied_accounting();
    let exa = ScriptedTransport::new([]);
    let mut gateway = scripted_gateway(
        exa.clone(),
        ScriptedTransport::new([]),
        accounting,
        FixedClock::new(),
    );
    let grant = SearchGrant::empty()
        .tools([SearchTool::Deep])
        .max_class(ApprovalClass::A2)
        .region(SearchRegion::Us)
        .run_budget_micros(u64::MAX / 4)
        .deep_run_budget_micros(u64::MAX / 4)
        .daily_budget_micros(u64::MAX / 4)
        .call_caps(10, 0);
    let principal = principal(grant, WebGrant::empty());
    assert_eq!(
        invoke(
            &mut gateway,
            &principal,
            "search.deep",
            json!({"query": "deep question", "output_schema": {"type": "object", "properties": {"answer": {"type": "string"}}}}),
        )
        .await
        .unwrap_err(),
        ToolError::Quota("deep_calls")
    );
    assert_eq!(exa.sends(), 0);
    assert_eq!(calls.reserve.load(Ordering::SeqCst), 1);
    assert_eq!(calls.release.load(Ordering::SeqCst), 1);
}

fn web_grant(pages: u32, crawl_pages: u16, requests_per_minute: u32) -> WebGrant {
    WebGrant::empty()
        .tools(WebTool::ALL)
        .max_class(ApprovalClass::A3)
        .allow_origin("https://example.com")
        .caps(pages, 10, crawl_pages, 1)
        .requests_per_minute(requests_per_minute)
}

#[tokio::test]
async fn web_minute_window_refuses_before_dispatch() {
    let (accounting, _calls) = spied_accounting();
    let firecrawl = ScriptedTransport::new([]);
    let mut gateway = scripted_gateway(
        ScriptedTransport::new([]),
        firecrawl.clone(),
        accounting,
        FixedClock::new(),
    );
    let principal = principal(SearchGrant::empty(), web_grant(50, 1, 1));
    let _first = invoke(
        &mut gateway,
        &principal,
        "web.read",
        json!({"url": "https://example.com/one"}),
    )
    .await;
    let sends = firecrawl.sends();
    assert_eq!(
        invoke(
            &mut gateway,
            &principal,
            "web.read",
            json!({"url": "https://example.com/two"}),
        )
        .await
        .unwrap_err(),
        ToolError::RateLimit("sheep_web_minute")
    );
    assert_eq!(firecrawl.sends(), sends, "refused before dispatch");
}

#[tokio::test]
async fn web_page_quota_refuses_before_dispatch() {
    let (accounting, _calls) = spied_accounting();
    let firecrawl = ScriptedTransport::new([]);
    let mut gateway = scripted_gateway(
        ScriptedTransport::new([]),
        firecrawl.clone(),
        accounting,
        FixedClock::new(),
    );
    let principal = principal(SearchGrant::empty(), web_grant(1, 1, 100));
    let _first = invoke(
        &mut gateway,
        &principal,
        "web.read",
        json!({"url": "https://example.com/one"}),
    )
    .await;
    let sends = firecrawl.sends();
    assert_eq!(
        invoke(
            &mut gateway,
            &principal,
            "web.read",
            json!({"url": "https://example.com/two"}),
        )
        .await
        .unwrap_err(),
        ToolError::Quota("web_pages")
    );
    assert_eq!(firecrawl.sends(), sends, "refused before dispatch");
}

#[tokio::test]
async fn settlement_after_midnight_stays_on_the_reservation_day() {
    let clock = FixedClock::new();
    let (accounting, _calls) = spied_accounting();
    let exa = ScriptedTransport::new([Reply::ExaSuccess]);
    let next_day = Arc::clone(&clock);
    exa.before_reply(move || next_day.set(NOW + DAY_MS));
    let mut gateway = scripted_gateway(
        exa,
        ScriptedTransport::new([]),
        Arc::clone(&accounting),
        clock,
    );
    let principal = principal(search_grant(), WebGrant::empty());
    query(&mut gateway, &principal, "settled across midnight")
        .await
        .unwrap();
    let identity = AccountingIdentity {
        workspace_id: principal.workspace_id.clone(),
        bot_id: principal.bot_id,
        run_id: principal.run_id,
    };
    let day = NOW / DAY_MS;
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
    assert_eq!(
        status_of(&mut gateway, &principal)
            .await
            .daily_spent_usd_micros,
        0
    );
}

async fn crawl(
    gateway: &mut WebToolsGateway,
    principal: &Principal,
    url: &str,
    key: &str,
) -> ToolResult<ToolOutcome> {
    gateway
        .invoke(
            principal,
            call(
                "web.crawl.start",
                json!({"url": url, "limit": 2, "max_depth": 1,
                       "include_paths": [], "exclude_paths": []}),
            ),
            RequestMeta {
                notification_key: Some(key.to_owned()),
                ..RequestMeta::default()
            },
        )
        .await
}

#[tokio::test]
async fn crawl_page_quota_refuses_before_dispatch() {
    let (accounting, _calls) = spied_accounting();
    let firecrawl = ScriptedTransport::new([]);
    let mut gateway = scripted_gateway(
        ScriptedTransport::new([]),
        firecrawl.clone(),
        accounting,
        FixedClock::new(),
    );
    let principal = principal(SearchGrant::empty(), web_grant(1, 10, 100));
    assert_eq!(
        crawl(
            &mut gateway,
            &principal,
            "https://example.com/site",
            "announce-pages"
        )
        .await
        .unwrap_err(),
        ToolError::Quota("web_pages")
    );
    assert_eq!(firecrawl.sends(), 0);
}

#[tokio::test]
async fn crawl_job_quota_refuses_the_second_job_before_dispatch() {
    let (accounting, _calls) = spied_accounting();
    let firecrawl = ScriptedTransport::new([Reply::Json(r#"{"success":true,"id":"job-1"}"#)]);
    let mut gateway = scripted_gateway(
        ScriptedTransport::new([]),
        firecrawl.clone(),
        accounting,
        FixedClock::new(),
    );
    let principal = principal(SearchGrant::empty(), web_grant(50, 10, 100));
    crawl(
        &mut gateway,
        &principal,
        "https://example.com/first",
        "announce-first",
    )
    .await
    .unwrap();
    let sends = firecrawl.sends();
    assert_eq!(
        crawl(
            &mut gateway,
            &principal,
            "https://example.com/second",
            "announce-second"
        )
        .await
        .unwrap_err(),
        ToolError::Quota("crawl_jobs")
    );
    assert_eq!(firecrawl.sends(), sends, "refused before dispatch");
}

#[tokio::test]
async fn undocumented_status_is_never_degraded_and_keeps_the_reservation() {
    for status in [404, 302, 408] {
        let (accounting, calls) = spied_accounting();
        // A lite retry would need a second reply, so any second send would be
        // visible as a transport failure on this script.
        let exa = ScriptedTransport::new([Reply::Status(status)]);
        let mut gateway = scripted_gateway(
            exa.clone(),
            ScriptedTransport::new([]),
            accounting,
            FixedClock::new(),
        );
        let principal = principal(
            search_grant().allow_auto_degrade(true).call_caps(5, 0),
            WebGrant::empty(),
        );
        assert_eq!(
            query(
                &mut gateway,
                &principal,
                "undocumented with degradation allowed"
            )
            .await
            .unwrap_err(),
            ToolError::SearchUndocumentedStatus,
            "status {status}"
        );
        assert_eq!(exa.sends(), 1, "no lite retry for status {status}");
        assert_eq!(calls.release.load(Ordering::SeqCst), 0, "status {status}");
        assert!(
            status_of(&mut gateway, &principal)
                .await
                .query_spent_usd_micros
                > 0,
            "status {status}"
        );
    }
}

#[tokio::test]
async fn lite_rate_limit_after_ambiguous_first_attempt_keeps_the_reservation() {
    let (accounting, calls) = spied_accounting();
    // Three 5xx exhaust the first call, which degrades to lite; three 429 then
    // exhaust lite. The lite attempt alone is a definitive refusal, but the
    // first call was ambiguous, so the reservation must stay.
    let exa = ScriptedTransport::new([
        Reply::Status(500),
        Reply::Status(500),
        Reply::Status(500),
        Reply::Status(429),
        Reply::Status(429),
        Reply::Status(429),
    ]);
    let mut gateway = scripted_gateway(
        exa.clone(),
        ScriptedTransport::new([]),
        accounting,
        FixedClock::new(),
    );
    let principal = principal(
        search_grant().allow_auto_degrade(true).call_caps(5, 0),
        WebGrant::empty(),
    );
    assert_eq!(
        query(
            &mut gateway,
            &principal,
            "lite refused after an ambiguous attempt"
        )
        .await
        .unwrap_err(),
        ToolError::RateLimit("exa")
    );
    assert_eq!(
        exa.sends(),
        6,
        "first call and lite each used three attempts"
    );
    assert_eq!(calls.release.load(Ordering::SeqCst), 0);
    assert!(
        status_of(&mut gateway, &principal)
            .await
            .query_spent_usd_micros
            > 0
    );
}

#[tokio::test]
async fn idempotent_web_replay_does_not_consume_minute_quota() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v2/scrape"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": {
                "markdown": "# One",
                "links": [],
                "metadata": {"statusCode": 200}
            }
        })))
        .expect(1)
        .mount(&server)
        .await;
    let (accounting, calls) = spied_accounting();
    let mut gateway = gateway_for(&server, FixedClock::new(), accounting);
    let principal = principal(SearchGrant::empty(), web_grant(50, 1, 1));
    let meta = RequestMeta {
        idempotency_key: Some("idem-read-1".into()),
        ..RequestMeta::default()
    };

    let first = gateway
        .invoke(
            &principal,
            call("web.read", json!({"url": "https://example.com/one"})),
            meta.clone(),
        )
        .await
        .unwrap();
    let debits_after_first = calls.debit.load(Ordering::SeqCst);

    let replay = gateway
        .invoke(
            &principal,
            call("web.read", json!({"url": "https://example.com/one"})),
            meta,
        )
        .await
        .unwrap();
    assert_eq!(replay, first);
    assert_eq!(
        calls.debit.load(Ordering::SeqCst),
        debits_after_first,
        "idempotent replay must not debit per-minute or page quota"
    );

    let err = invoke(
        &mut gateway,
        &principal,
        "web.read",
        json!({"url": "https://example.com/two"}),
    )
    .await
    .unwrap_err();
    assert_eq!(err, ToolError::RateLimit("sheep_web_minute"));
}
