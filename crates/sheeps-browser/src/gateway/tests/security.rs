//! Scope, origin, clearance, and browser selection.

use super::*;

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
fn read_only_profile_refuses_act_before_the_gate() {
    let mut fixture = fixture();
    let open = match fixture
        .gateway
        .invoke(
            &fixture.principal,
            BrowserRequest::Open(OpenRequest {
                url: "https://example.com".into(),
                read_only: true,
                group: None,
                profile_id: None,
                meta: RequestMeta::new(),
            }),
        )
        .unwrap()
    {
        ToolOutcome::Opened(opened) => opened,
        other => panic!("expected open, got {other:?}"),
    };
    let outcome = fixture.gateway.invoke(
        &fixture.principal,
        BrowserRequest::Act(ActRequest {
            handle: open.handle,
            action: ActAction::Click,
            reference: "e1".into(),
            role: None,
            name: None,
            value: None,
            key: None,
            page_digest: open.page_digest,
            meta: RequestMeta::new(),
        }),
    );
    assert_eq!(outcome, Err(BrowserError::ReadOnly));
}

#[test]
fn a_new_origin_requires_approval_and_is_denied_without_it() {
    let mut fixture = fixture_with(|grant| BrowserGrant {
        allow_new_origins: true,
        ..grant
    });
    let outcome = fixture
        .gateway
        .invoke(
            &fixture.principal,
            BrowserRequest::Open(OpenRequest {
                url: "https://other.example".into(),
                read_only: true,
                group: None,
                profile_id: None,
                meta: RequestMeta::new(),
            }),
        )
        .unwrap();
    assert!(matches!(outcome, ToolOutcome::NeedsApproval(_)));

    let mut denied = fixture_with(|grant| BrowserGrant {
        allow_new_origins: false,
        ..grant
    });
    assert_eq!(
        denied.gateway.invoke(
            &denied.principal,
            BrowserRequest::Open(OpenRequest {
                url: "https://other.example".into(),
                read_only: true,
                group: None,
                profile_id: None,
                meta: RequestMeta::new(),
            })
        ),
        Err(BrowserError::DeniedOrigin("https://other.example".into()))
    );
}

#[test]
fn restricted_read_requires_clearance() {
    // Open with the profile's own clearance first, then downgrade the grant:
    // the page exists but its metadata may no longer reach this provider.
    let mut fixture = fixture_profile(DataClass::Restricted, DataClass::Restricted, |grant| grant);
    fixture.principal.grant.provider_clearance = DataClass::Public;
    assert_eq!(
        fixture.gateway.invoke(
            &fixture.principal,
            BrowserRequest::Read(ReadRequest {
                handle: fixture.handle.clone(),
                meta: RequestMeta::new(),
            })
        ),
        Err(BrowserError::DataClearance)
    );
    assert_eq!(
        fixture
            .gateway
            .invoke(&fixture.principal, act_request(&fixture, fixture.digest),),
        Err(BrowserError::DataClearance)
    );
    assert_eq!(
        fixture.gateway.invoke(
            &fixture.principal,
            BrowserRequest::Open(OpenRequest {
                url: "https://example.com/two".into(),
                read_only: false,
                group: None,
                profile_id: None,
                meta: RequestMeta::new(),
            })
        ),
        Err(BrowserError::DataClearance)
    );
}

#[test]
fn a_snapshot_from_another_origin_marks_the_tab_unknown() {
    let mut fixture = fixture();
    fixture
        .browse
        .set_snapshot_url(Some("https://evil.example/page"));
    // Only a snapshot can move the session page identity, so the check is
    // driven through a snapshot tool rather than a plain text read.
    assert_eq!(
        fixture.gateway.invoke(
            &fixture.principal,
            BrowserRequest::Find(FindRequest {
                handle: fixture.handle.clone(),
                query: None,
                max_items: 20,
                meta: RequestMeta::new(),
            })
        ),
        Err(BrowserError::DeniedOrigin("https://evil.example".into()))
    );
    assert_eq!(
        fixture
            .gateway
            .invoke(&fixture.principal, read_request(&fixture)),
        Err(BrowserError::SessionBlocked("unknown"))
    );
}

#[test]
fn an_unpinned_profile_never_falls_back_to_a_connected_browser() {
    let mut fixture = fixture();
    // Even with exactly one connected browser there is no fallback: a profile
    // that does not name its browser is refused.
    let unpinned = ProfileBinding::new(
        ProfileId::for_run(RunId::from_ulid(Ulid::new())),
        ProfileKind::EphemeralRun,
        Some(fixture.principal.bot_id),
        "ws",
        DataClass::Public,
        false,
        false,
    )
    .unwrap();
    fixture.gateway.register_profile(unpinned.clone()).unwrap();
    fixture.principal.grant.profiles.clear();
    fixture
        .principal
        .grant
        .profiles
        .insert(unpinned.id().clone());
    fixture.browse.set_browsers(vec![("fake-chrome", true)]);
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
        Err(BrowserError::ProfileDenied)
    );
}

#[test]
fn a_read_only_binding_makes_every_opened_tab_read_only() {
    // The request says `read_only: false`; the bound profile must win, both on
    // the result the bot sees and on the guard that refuses writes.
    let mut fixture = fixture_binding(DataClass::Public, DataClass::Public, true, |grant| grant);
    let opened = fixture.open("https://example.com/two");
    assert!(opened.read_only);
    assert_eq!(
        fixture.gateway.invoke(
            &fixture.principal,
            act_request(&fixture, opened.page_digest)
        ),
        Err(BrowserError::ReadOnly)
    );
}

#[test]
fn a_challenge_in_any_observation_blocks_the_tab() {
    let mut fixture = fixture();
    fixture.browse.set_challenge_on_snapshot(Some("captcha"));
    // The read itself returns, but the observation marked the tab blocked.
    let read = fixture.read();
    assert!(read.text.as_str().contains("example.com"));
    assert_eq!(
        fixture
            .gateway
            .invoke(&fixture.principal, act_request(&fixture, fixture.digest)),
        Err(BrowserError::SessionBlocked("blocked_human"))
    );
    // The human handoff is still allowed.
    assert!(matches!(
        fixture.gateway.invoke(
            &fixture.principal,
            BrowserRequest::Handoff(HandoffRequest {
                handle: fixture.handle.clone(),
                reason: "solve challenge".into(),
                timeout_ms: 1_000,
                meta: RequestMeta::new(),
            })
        ),
        Ok(ToolOutcome::Handoff(_))
    ));
}

#[test]
fn a_tab_browse_reports_gone_is_forgotten() {
    let mut fixture = fixture();
    let tab = fixture
        .gateway
        .sessions
        .browse_tab(&fixture.handle)
        .expect("open tab");
    fixture.browse.forget_tab(tab);
    assert_eq!(
        fixture.gateway.invoke(
            &fixture.principal,
            BrowserRequest::Read(ReadRequest {
                handle: fixture.handle.clone(),
                meta: RequestMeta::new(),
            })
        ),
        Err(BrowserError::TabGone)
    );
    assert!(!fixture.gateway.sessions.is_live(&fixture.handle));
    assert_eq!(
        fixture.gateway.invoke(
            &fixture.principal,
            BrowserRequest::Read(ReadRequest {
                handle: fixture.handle.clone(),
                meta: RequestMeta::new(),
            })
        ),
        Err(BrowserError::TabGone)
    );
}
