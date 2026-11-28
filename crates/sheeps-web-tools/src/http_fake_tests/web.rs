use super::*;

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
