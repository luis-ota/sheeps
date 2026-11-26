//! Core open/read/catalog behavior.

use super::*;

#[test]
fn ungranted_tool_is_unknown_even_when_called_directly() {
    let mut fixture = fixture_with(|grant| BrowserGrant {
        tools: [BrowserTool::Status].into_iter().collect(),
        ..grant
    });
    assert_eq!(
        fixture.gateway.invoke(
            &fixture.principal,
            BrowserRequest::Read(ReadRequest {
                handle: fixture.handle.clone(),
                meta: RequestMeta::new(),
            })
        ),
        Err(BrowserError::UnknownTool)
    );
    assert!(fixture.audit.events().iter().any(|event| {
        event.decision == AuditDecision::Denied && event.error_code == Some("E_UNKNOWN_TOOL")
    }));
}

#[test]
fn catalog_only_contains_granted_tools_and_never_raw_primitives() {
    let fixture = fixture_with(|grant| BrowserGrant {
        tools: [BrowserTool::Status, BrowserTool::Read]
            .into_iter()
            .collect(),
        ..grant
    });
    let catalog = fixture.gateway.catalog(&fixture.principal).unwrap();
    let names: Vec<_> = catalog.iter().map(|item| item.name.as_str()).collect();
    assert_eq!(names, vec!["browser.read", "browser.status"]);
    for forbidden in ["eval", "execute", "settings", "webmcp"] {
        assert!(!names.iter().any(|name| name.contains(forbidden)));
    }
}

#[test]
fn open_returns_only_an_opaque_handle_and_read_is_untrusted() {
    let mut fixture = fixture();
    assert!(fixture.handle.as_str().starts_with("bh_"));
    let digest = fixture.digest;
    let text = fixture.read();
    assert!(text.text.as_str().contains("example.com"));
    assert_eq!(text.provenance.trust, crate::text::Trust::Untrusted);
    assert!(fixture.browse.calls().contains(&"read_text".to_owned()));
    // The content carries the live digest of the page it came from.
    assert_eq!(text.page_digest, digest);
    let found = match fixture
        .gateway
        .invoke(
            &fixture.principal,
            BrowserRequest::Find(FindRequest {
                handle: fixture.handle.clone(),
                query: None,
                max_items: 20,
                meta: RequestMeta::new(),
            }),
        )
        .unwrap()
    {
        ToolOutcome::Snapshot(snapshot) => snapshot,
        other => panic!("expected snapshot, got {other:?}"),
    };
    assert_eq!(found.page_digest, text.page_digest);
}

#[test]
fn find_always_digests_two_hundred_items_and_filters_afterwards() {
    let mut fixture = fixture();
    fixture.browse.set_text("one\ntwo\nthree");
    let find = |max_items| {
        BrowserRequest::Find(FindRequest {
            handle: fixture.handle.clone(),
            query: None,
            max_items,
            meta: RequestMeta::new(),
        })
    };
    let one = match fixture.gateway.invoke(&fixture.principal, find(1)).unwrap() {
        ToolOutcome::Snapshot(snapshot) => snapshot,
        other => panic!("expected snapshot, got {other:?}"),
    };
    let all = match fixture
        .gateway
        .invoke(&fixture.principal, find(20))
        .unwrap()
    {
        ToolOutcome::Snapshot(snapshot) => snapshot,
        other => panic!("expected snapshot, got {other:?}"),
    };
    // The display is limited, the page identity is not.
    assert_eq!(one.outline.as_str(), "one");
    assert_eq!(all.outline.as_str(), "one\ntwo\nthree");
    assert_eq!(one.page_digest, all.page_digest);
    assert!(
        fixture
            .browse
            .snapshot_limits()
            .iter()
            .all(|limit| *limit == crate::adapter::OBSERVE_ITEMS)
    );
}

#[test]
fn another_bot_cannot_resolve_the_handle() {
    let mut fixture = fixture();
    let other_bot = BotId::from_ulid(Ulid::new());
    let other_run = RunId::from_ulid(Ulid::new());
    let other =
        Principal::new(other_bot, other_run, "ws", fixture.principal.grant.clone()).unwrap();
    assert_eq!(
        fixture.gateway.invoke(
            &other,
            BrowserRequest::Read(ReadRequest {
                handle: fixture.handle.clone(),
                meta: RequestMeta::new(),
            })
        ),
        Err(BrowserError::Scope)
    );
}

#[test]
fn act_requires_exact_approval_and_updates_the_page() {
    let mut fixture = fixture();
    let act = |digest| ActRequest {
        handle: fixture.handle.clone(),
        action: ActAction::Click,
        reference: "e42".into(),
        role: Some("button".into()),
        name: Some("Send".into()),
        value: None,
        key: None,
        page_digest: digest,
        meta: RequestMeta::new(),
    };
    let gate = fixture
        .gateway
        .invoke(&fixture.principal, BrowserRequest::Act(act(fixture.digest)))
        .unwrap();
    let ToolOutcome::NeedsApproval(approval) = gate else {
        panic!("expected approval");
    };
    fixture
        .gateway
        .record_human_approval(
            fixture.principal.bot_id,
            fixture.principal.run_id,
            approval.op_hash,
            false,
        )
        .unwrap();
    let proof = ApprovalProof {
        op_hash: approval.op_hash,
        tab_handle: fixture.handle.clone(),
        page_digest: approval.page_digest,
        policy_version: approval.policy_version,
        grant_version: approval.grant_version,
        expires_at: approval.expires_at,
        approved_by_human: true,
        step_up: false,
    };
    let mut request = act(fixture.digest);
    request.meta = RequestMeta::new().with_approval(proof);
    let outcome = fixture
        .gateway
        .invoke(&fixture.principal, BrowserRequest::Act(request))
        .unwrap();
    let ToolOutcome::Action(action) = outcome else {
        panic!("expected action");
    };
    assert_ne!(action.page_digest, fixture.digest);
    assert_eq!(
        fixture
            .gateway
            .invoke(&fixture.principal, BrowserRequest::Act(act(fixture.digest))),
        Err(BrowserError::Conflict)
    );
}

#[test]
fn screenshot_returns_only_a_receipt() {
    let mut fixture = fixture();
    let outcome = fixture
        .gateway
        .invoke(
            &fixture.principal,
            BrowserRequest::Screenshot(ScreenshotRequest {
                handle: fixture.handle.clone(),
                artifact_id: "shot-1".into(),
                format: ScreenshotFormat::Jpeg,
                full_page: false,
                meta: RequestMeta::new(),
            }),
        )
        .unwrap();
    let ToolOutcome::Screenshot(receipt) = outcome else {
        panic!("expected screenshot");
    };
    assert_eq!(receipt.artifact_id, "shot-1");
    assert!(receipt.size_bytes > 0);
    assert!(receipt.page_digest.is_some());
}

#[test]
fn tab_quota_is_enforced() {
    let mut fixture = fixture();
    fixture.gateway.limits = BrowserLimits {
        max_tabs_per_bot: 1,
        ..BrowserLimits::default()
    };
    assert_eq!(
        fixture.gateway.invoke(
            &fixture.principal,
            BrowserRequest::Open(OpenRequest {
                url: "https://example.com/second".into(),
                read_only: true,
                group: None,
                profile_id: None,
                meta: RequestMeta::new(),
            })
        ),
        Err(BrowserError::Quota("tabs"))
    );
}

#[test]
fn open_uses_the_live_connected_browser() {
    let mut fixture = fixture();
    assert_eq!(
        fixture.browse.opened_browsers(),
        vec!["fake-chrome".to_owned()]
    );
    fixture.browse.set_connected(false);
    assert_eq!(
        fixture.gateway.invoke(
            &fixture.principal,
            BrowserRequest::Open(OpenRequest {
                url: "https://example.com/two".into(),
                read_only: true,
                group: None,
                profile_id: None,
                meta: RequestMeta::new(),
            })
        ),
        Err(BrowserError::BrowserOffline)
    );
}
