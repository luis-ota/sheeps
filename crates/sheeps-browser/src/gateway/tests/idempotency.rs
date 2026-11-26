//! Idempotency identity, replay, and bounded caches.

use super::*;

#[test]
fn idempotent_read_returns_the_cached_outcome() {
    let mut fixture = fixture();
    let request = || {
        BrowserRequest::Read(ReadRequest {
            handle: fixture.handle.clone(),
            meta: RequestMeta::new().with_key("read-1"),
        })
    };
    let first = fixture
        .gateway
        .invoke(&fixture.principal, request())
        .unwrap();
    let calls = fixture.browse.calls().len();
    let second = fixture
        .gateway
        .invoke(&fixture.principal, request())
        .unwrap();
    assert_eq!(first, second);
    assert_eq!(fixture.browse.calls().len(), calls);
}

#[test]
fn reusing_an_idempotency_key_for_another_tool_is_a_conflict() {
    let mut fixture = fixture();
    assert!(
        fixture
            .gateway
            .invoke(
                &fixture.principal,
                BrowserRequest::Read(ReadRequest {
                    handle: fixture.handle.clone(),
                    meta: RequestMeta::new().with_key("k1"),
                })
            )
            .is_ok()
    );
    assert_eq!(
        fixture.gateway.invoke(
            &fixture.principal,
            BrowserRequest::Wait(WaitRequest {
                handle: fixture.handle.clone(),
                condition: crate::adapter::WaitCondition::Load,
                timeout_ms: 100,
                meta: RequestMeta::new().with_key("k1"),
            })
        ),
        Err(BrowserError::Conflict)
    );
}

#[test]
fn a_cached_read_is_reauthorized_before_replay() {
    let mut fixture = fixture();
    let request = || {
        BrowserRequest::Read(ReadRequest {
            handle: fixture.handle.clone(),
            meta: RequestMeta::new().with_key("read-2"),
        })
    };
    assert!(
        fixture
            .gateway
            .invoke(&fixture.principal, request())
            .is_ok()
    );
    // Once the tab is unknown, the cached answer must not be replayed.
    fixture
        .gateway
        .sessions
        .set_state(
            &fixture.handle,
            SessionState::Unknown,
            sheeps_core::time::Timestamp::from_millis(2_000),
        )
        .unwrap();
    assert_eq!(
        fixture.gateway.invoke(&fixture.principal, request()),
        Err(BrowserError::SessionBlocked("unknown"))
    );
}

#[test]
fn scroll_with_a_key_still_runs_every_time() {
    let mut fixture = fixture();
    let handle = fixture.handle.clone();
    let scroll = || {
        BrowserRequest::Scroll(ScrollRequest {
            handle: handle.clone(),
            delta_x: 0,
            delta_y: 120,
            meta: RequestMeta::new().with_key("s1"),
        })
    };
    let before = fixture.browse.calls().len();
    for _ in 0..2 {
        let approval = match fixture
            .gateway
            .invoke(&fixture.principal, scroll())
            .unwrap()
        {
            ToolOutcome::NeedsApproval(approval) => approval,
            other => panic!("expected scroll approval, got {other:?}"),
        };
        let proof = approve(&mut fixture, &approval, false);
        assert!(matches!(
            fixture
                .gateway
                .invoke(&fixture.principal, with_proof(scroll(), proof)),
            Ok(ToolOutcome::Action(_))
        ));
    }
    // Two scrolls plus the snapshot each one takes to re-observe the page.
    assert_eq!(fixture.browse.calls().len() - before, 4);
}

#[test]
fn a_gated_read_is_never_replayed_from_cache() {
    let mut fixture = fixture_profile(DataClass::Restricted, DataClass::Restricted, |grant| grant);
    let handle = fixture.handle.clone();
    let request = || {
        BrowserRequest::Read(ReadRequest {
            handle: handle.clone(),
            meta: RequestMeta::new().with_key("a2-read"),
        })
    };
    let gate = fixture
        .gateway
        .invoke(&fixture.principal, request())
        .unwrap();
    let ToolOutcome::NeedsApproval(approval) = gate else {
        panic!("expected approval");
    };
    let proof = approve(&mut fixture, &approval, false);
    assert!(matches!(
        fixture
            .gateway
            .invoke(&fixture.principal, with_proof(request(), proof))
            .unwrap(),
        ToolOutcome::Text(_)
    ));
    // The cached A2 result must not answer a retry; a fresh decision is due.
    assert!(matches!(
        fixture
            .gateway
            .invoke(&fixture.principal, request())
            .unwrap(),
        ToolOutcome::NeedsApproval(_)
    ));
}

#[test]
fn an_a2_open_is_never_replayed_from_cache() {
    let mut fixture = fixture();
    fixture.gateway.limits.max_tabs_per_bot = 4;
    // The test is about the replay guard, so let the grant cover the origin.
    fixture.principal.grant.allow_new_origins = true;
    let request = || {
        BrowserRequest::Open(OpenRequest {
            url: "https://other.example/".into(),
            read_only: false,
            group: None,
            profile_id: None,
            meta: RequestMeta::new().with_key("a2-open"),
        })
    };
    let gate = fixture
        .gateway
        .invoke(&fixture.principal, request())
        .unwrap();
    let ToolOutcome::NeedsApproval(approval) = gate else {
        panic!("expected approval");
    };
    let proof = approve(&mut fixture, &approval, false);
    assert!(matches!(
        fixture
            .gateway
            .invoke(&fixture.principal, with_proof(request(), proof))
            .unwrap(),
        ToolOutcome::Opened(_)
    ));
    assert!(matches!(
        fixture
            .gateway
            .invoke(&fixture.principal, request())
            .unwrap(),
        ToolOutcome::NeedsApproval(_)
    ));
}

#[test]
fn idempotency_keys_are_bounded_per_run() {
    let mut fixture = fixture();
    // The loop exercises the key bound, not the read quota.
    fixture.gateway.limits.max_reads_per_minute = super::super::MAX_IDEMPOTENT_KEYS_PER_RUN as u32;
    for index in 0..super::super::MAX_IDEMPOTENT_KEYS_PER_RUN {
        assert!(
            fixture
                .gateway
                .invoke(
                    &fixture.principal,
                    BrowserRequest::Read(ReadRequest {
                        handle: fixture.handle.clone(),
                        meta: RequestMeta::new().with_key(format!("k{index}")),
                    })
                )
                .is_ok()
        );
    }
    assert_eq!(
        fixture.gateway.invoke(
            &fixture.principal,
            BrowserRequest::Read(ReadRequest {
                handle: fixture.handle.clone(),
                meta: RequestMeta::new().with_key("k-overflow"),
            })
        ),
        Err(BrowserError::Quota("idempotency"))
    );
}

#[test]
fn idempotency_is_bound_to_the_tab() {
    let mut fixture = fixture();
    let first = fixture.handle.clone();
    let second = fixture.open("https://example.com/two").handle;
    let request = |handle: &TabHandle| {
        BrowserRequest::Read(ReadRequest {
            handle: handle.clone(),
            meta: RequestMeta::new().with_key("shared-tab"),
        })
    };
    assert!(
        fixture
            .gateway
            .invoke(&fixture.principal, request(&first))
            .is_ok()
    );
    assert_eq!(
        fixture.gateway.invoke(&fixture.principal, request(&second)),
        Err(BrowserError::Conflict)
    );
}

#[test]
fn a_cached_open_is_bound_to_the_profile() {
    let mut fixture = fixture();
    let request = || {
        BrowserRequest::Open(OpenRequest {
            url: "https://example.com/two".into(),
            read_only: false,
            group: None,
            profile_id: None,
            meta: RequestMeta::new().with_key("open-profile"),
        })
    };
    assert!(matches!(
        fixture.gateway.invoke(&fixture.principal, request()),
        Ok(ToolOutcome::Opened(_))
    ));
    // Replace the grant's only profile: the same key now names another profile.
    let other = ProfileBinding::new(
        ProfileId::for_run(RunId::from_ulid(Ulid::new())),
        ProfileKind::EphemeralRun,
        Some(fixture.principal.bot_id),
        "ws",
        DataClass::Public,
        false,
        false,
    )
    .unwrap();
    fixture.gateway.register_profile(other.clone()).unwrap();
    fixture.principal.grant.profiles.clear();
    fixture.principal.grant.profiles.insert(other.id().clone());
    assert_eq!(
        fixture.gateway.invoke(&fixture.principal, request()),
        Err(BrowserError::Conflict)
    );
}

#[test]
fn a_grant_downgrade_invalidates_a_cached_read() {
    let mut fixture = fixture_profile(DataClass::Internal, DataClass::Internal, |grant| grant);
    let request = || {
        BrowserRequest::Read(ReadRequest {
            handle: fixture.handle.clone(),
            meta: RequestMeta::new().with_key("read-downgrade"),
        })
    };
    assert!(
        fixture
            .gateway
            .invoke(&fixture.principal, request())
            .is_ok()
    );
    // Lowering clearance alone is a conflict even with the same grant version:
    // a cached outcome never survives a weaker policy.
    fixture.principal.grant.provider_clearance = DataClass::Public;
    assert_eq!(
        fixture.gateway.invoke(&fixture.principal, request()),
        Err(BrowserError::Conflict)
    );
}

#[test]
fn a_cached_open_does_not_survive_tabs_close() {
    let mut fixture = fixture();
    let request = || {
        BrowserRequest::Open(OpenRequest {
            url: "https://example.com/two".into(),
            read_only: false,
            group: None,
            profile_id: None,
            meta: RequestMeta::new().with_key("open-close"),
        })
    };
    let opened = match fixture
        .gateway
        .invoke(&fixture.principal, request())
        .unwrap()
    {
        ToolOutcome::Opened(opened) => opened,
        other => panic!("expected open, got {other:?}"),
    };
    assert!(
        fixture
            .gateway
            .invoke(
                &fixture.principal,
                BrowserRequest::TabsClose(TabsCloseRequest {
                    handle: opened.handle.clone(),
                    meta: RequestMeta::new(),
                })
            )
            .is_ok()
    );
    // The cached open must not resurrect the closed handle or open a new tab.
    assert_eq!(
        fixture.gateway.invoke(&fixture.principal, request()),
        Err(BrowserError::Conflict)
    );
    assert_eq!(fixture.browse.tab_count(), 1);
}

#[test]
fn a_cached_open_replays_while_its_tab_is_live() {
    let mut fixture = fixture();
    let tabs_before = fixture.browse.tab_count();
    let request = || {
        BrowserRequest::Open(OpenRequest {
            url: "https://example.com/two".into(),
            read_only: false,
            group: None,
            profile_id: None,
            meta: RequestMeta::new().with_key("open-live"),
        })
    };
    let first = match fixture
        .gateway
        .invoke(&fixture.principal, request())
        .unwrap()
    {
        ToolOutcome::Opened(opened) => opened,
        other => panic!("expected open, got {other:?}"),
    };
    // Same key, same target, same grant: the cached handle is replayed and no
    // second tab appears.
    let second = match fixture
        .gateway
        .invoke(&fixture.principal, request())
        .unwrap()
    {
        ToolOutcome::Opened(opened) => opened,
        other => panic!("expected open, got {other:?}"),
    };
    assert_eq!(first.handle, second.handle);
    assert_eq!(fixture.browse.tab_count(), tabs_before + 1);
}
