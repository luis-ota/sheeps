//! Lifecycle: close, handoff, unknown state, and idle retirement.

use super::*;

#[test]
fn offline_browse_fails_closed() {
    let mut fixture = fixture();
    fixture.browse.set_offline(true);
    assert_eq!(
        fixture.gateway.invoke(
            &fixture.principal,
            BrowserRequest::Read(ReadRequest {
                handle: fixture.handle.clone(),
                meta: RequestMeta::new(),
            })
        ),
        Err(BrowserError::BrowserOffline)
    );
}

#[test]
fn handoff_timeout_is_unknown_not_success() {
    let mut fixture = fixture();
    fixture.browse.set_handoff(HandoffOutcome::TimedOut);
    let request = || {
        BrowserRequest::Handoff(HandoffRequest {
            handle: fixture.handle.clone(),
            reason: "login".into(),
            timeout_ms: 1_000,
            meta: RequestMeta::new(),
        })
    };
    // Starting a handoff never reports success; it reports pending and the
    // digest the gateway already knows for the tab.
    let started = fixture
        .gateway
        .invoke(&fixture.principal, request())
        .unwrap();
    assert_eq!(
        started,
        ToolOutcome::Handoff(HandoffReport {
            state: HandoffState::Pending,
            page_digest: Some(fixture.digest),
        })
    );
    // The poll returns the real outcome, and a timeout is not success.
    assert_eq!(
        fixture.gateway.invoke(&fixture.principal, request()),
        Err(BrowserError::HandoffTimeout)
    );
}

#[test]
fn close_releases_the_browse_tab_and_the_handle() {
    let mut fixture = fixture();
    assert_eq!(fixture.browse.tab_count(), 1);
    let closed = fixture
        .gateway
        .invoke(
            &fixture.principal,
            BrowserRequest::TabsClose(TabsCloseRequest {
                handle: fixture.handle.clone(),
                meta: RequestMeta::new(),
            }),
        )
        .unwrap();
    assert_eq!(closed, ToolOutcome::Closed(fixture.handle.clone()));
    assert_eq!(fixture.browse.tab_count(), 0);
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

#[test]
fn a_sent_action_that_fails_is_ambiguous_and_blocks_the_tab() {
    let mut fixture = fixture();
    let gate = fixture
        .gateway
        .invoke(&fixture.principal, act_request(&fixture, fixture.digest))
        .unwrap();
    let ToolOutcome::NeedsApproval(approval) = gate else {
        panic!("expected approval");
    };
    let proof = approve(&mut fixture, &approval, false);
    fixture.browse.set_act_fails(true);
    assert_eq!(
        fixture.gateway.invoke(
            &fixture.principal,
            with_proof(act_request(&fixture, fixture.digest), proof)
        ),
        Err(BrowserError::AmbiguousResult("act"))
    );
    // The effect is unknown, so the tab refuses reads until reconciled.
    assert_eq!(
        fixture
            .gateway
            .invoke(&fixture.principal, read_request(&fixture)),
        Err(BrowserError::SessionBlocked("unknown"))
    );
}

#[test]
fn act_conflicts_when_the_page_changed_after_the_gate() {
    let mut fixture = fixture();
    let gate = fixture
        .gateway
        .invoke(&fixture.principal, act_request(&fixture, fixture.digest))
        .unwrap();
    let ToolOutcome::NeedsApproval(approval) = gate else {
        panic!("expected approval");
    };
    let proof = approve(&mut fixture, &approval, false);
    // The page changes between approval and dispatch without a new digest.
    fixture.browse.drift_pages(" [changed]");
    assert_eq!(
        fixture.gateway.invoke(
            &fixture.principal,
            with_proof(act_request(&fixture, fixture.digest), proof)
        ),
        Err(BrowserError::Conflict)
    );
}

#[test]
fn a_handoff_polls_pending_then_continues() {
    let mut fixture = fixture();
    fixture.browse.set_pending_polls(1);
    let request = || {
        BrowserRequest::Handoff(HandoffRequest {
            handle: fixture.handle.clone(),
            reason: "login".into(),
            timeout_ms: 1_000,
            meta: RequestMeta::new(),
        })
    };
    assert!(matches!(
        fixture.gateway.invoke(&fixture.principal, request()),
        Ok(ToolOutcome::Handoff(HandoffReport {
            state: HandoffState::Pending,
            ..
        }))
    ));
    // One poll is still pending; the next one reports the human continued.
    assert!(matches!(
        fixture.gateway.invoke(&fixture.principal, request()),
        Ok(ToolOutcome::Handoff(HandoffReport {
            state: HandoffState::Pending,
            ..
        }))
    ));
    let finished = fixture
        .gateway
        .invoke(&fixture.principal, request())
        .unwrap();
    let ToolOutcome::Handoff(report) = finished else {
        panic!("expected handoff");
    };
    assert_eq!(report.state, HandoffState::Continued);
    assert!(report.page_digest.is_some());
    // The tab is usable again, but the turn is now authenticated: a read is
    // treated as Restricted and must not return text without a new decision.
    assert!(matches!(
        fixture
            .gateway
            .invoke(&fixture.principal, read_request(&fixture)),
        Ok(ToolOutcome::NeedsApproval(_)) | Err(BrowserError::DataClearance)
    ));
}

#[test]
fn a_completed_handoff_authenticates_every_tab_of_the_profile() {
    let mut fixture = fixture_profile(DataClass::Public, DataClass::Restricted, |grant| grant);
    let second = fixture.open("https://example.com/two");
    fixture.browse.set_handoff(HandoffOutcome::Continued);
    let request = || {
        BrowserRequest::Handoff(HandoffRequest {
            handle: fixture.handle.clone(),
            reason: "login".into(),
            timeout_ms: 1_000,
            meta: RequestMeta::new(),
        })
    };
    assert!(matches!(
        fixture.gateway.invoke(&fixture.principal, request()),
        Ok(ToolOutcome::Handoff(HandoffReport {
            state: HandoffState::Pending,
            ..
        }))
    ));
    let finished = fixture
        .gateway
        .invoke(&fixture.principal, request())
        .unwrap();
    assert!(matches!(
        finished,
        ToolOutcome::Handoff(HandoffReport {
            state: HandoffState::Continued,
            ..
        })
    ));
    // A tab already open in the same profile inherits authentication, because
    // the mark belongs to the profile. Further navigation is blocked by taint.
    assert_eq!(
        second.profile_id,
        ProfileId::for_run(fixture.principal.run_id)
    );
    assert!(fixture.gateway.sessions.is_authenticated(&fixture.handle));
    assert!(fixture.gateway.sessions.is_authenticated(&second.handle));
    assert_eq!(
        fixture.gateway.invoke(
            &fixture.principal,
            BrowserRequest::Open(OpenRequest {
                url: "https://example.com/three".into(),
                read_only: true,
                group: None,
                profile_id: None,
                meta: RequestMeta::new(),
            })
        ),
        Err(BrowserError::TaintedUrl)
    );
    // Its content is Restricted, so a read is gated instead of returning text.
    assert!(matches!(
        fixture.gateway.invoke(
            &fixture.principal,
            BrowserRequest::Read(ReadRequest {
                handle: second.handle,
                meta: RequestMeta::new(),
            })
        ),
        Ok(ToolOutcome::NeedsApproval(_))
    ));
}

#[test]
fn authenticated_act_and_hover_taint_the_run() {
    let mut fixture = fixture_profile(DataClass::Public, DataClass::Restricted, |grant| grant);
    fixture.browse.set_handoff(HandoffOutcome::Continued);
    let handoff = || {
        BrowserRequest::Handoff(HandoffRequest {
            handle: fixture.handle.clone(),
            reason: "login".into(),
            timeout_ms: 1_000,
            meta: RequestMeta::new(),
        })
    };
    assert!(matches!(
        fixture.gateway.invoke(&fixture.principal, handoff()),
        Ok(ToolOutcome::Handoff(HandoffReport {
            state: HandoffState::Pending,
            ..
        }))
    ));
    assert!(matches!(
        fixture.gateway.invoke(&fixture.principal, handoff()),
        Ok(ToolOutcome::Handoff(HandoffReport {
            state: HandoffState::Continued,
            ..
        }))
    ));
    fixture.gateway.tainted_runs.clear();

    let act_handle = fixture.handle.clone();
    let act_digest = fixture.digest;
    let act = || {
        BrowserRequest::Act(ActRequest {
            handle: act_handle.clone(),
            action: ActAction::Click,
            reference: "e42".into(),
            role: Some("button".into()),
            name: Some("Send".into()),
            value: None,
            key: None,
            page_digest: act_digest,
            meta: RequestMeta::new(),
        })
    };
    let approval = match fixture.gateway.invoke(&fixture.principal, act()).unwrap() {
        ToolOutcome::NeedsApproval(approval) => approval,
        other => panic!("expected act approval, got {other:?}"),
    };
    let proof = approve(&mut fixture, &approval, false);
    assert!(matches!(
        fixture
            .gateway
            .invoke(&fixture.principal, with_proof(act(), proof)),
        Ok(ToolOutcome::Action(_))
    ));
    assert!(
        fixture
            .gateway
            .tainted_runs
            .contains(&(fixture.principal.bot_id, fixture.principal.run_id))
    );

    fixture.gateway.tainted_runs.clear();
    let handle = fixture.handle.clone();
    let hover = || {
        BrowserRequest::Hover(HoverRequest {
            handle: handle.clone(),
            reference: "e42".into(),
            meta: RequestMeta::new(),
        })
    };
    let approval = match fixture.gateway.invoke(&fixture.principal, hover()).unwrap() {
        ToolOutcome::NeedsApproval(approval) => approval,
        other => panic!("expected hover approval, got {other:?}"),
    };
    let proof = approve(&mut fixture, &approval, false);
    assert!(matches!(
        fixture
            .gateway
            .invoke(&fixture.principal, with_proof(hover(), proof)),
        Ok(ToolOutcome::Action(_))
    ));
    assert!(
        fixture
            .gateway
            .tainted_runs
            .contains(&(fixture.principal.bot_id, fixture.principal.run_id))
    );
}

#[test]
fn authenticated_content_taints_the_run_and_blocks_later_urls() {
    let mut fixture = fixture_profile(DataClass::Public, DataClass::Restricted, |grant| grant);
    fixture.browse.set_handoff(HandoffOutcome::Continued);
    let handoff = || {
        BrowserRequest::Handoff(HandoffRequest {
            handle: fixture.handle.clone(),
            reason: "login".into(),
            timeout_ms: 1_000,
            meta: RequestMeta::new(),
        })
    };
    assert!(matches!(
        fixture.gateway.invoke(&fixture.principal, handoff()),
        Ok(ToolOutcome::Handoff(HandoffReport {
            state: HandoffState::Pending,
            ..
        }))
    ));
    assert!(matches!(
        fixture.gateway.invoke(&fixture.principal, handoff()),
        Ok(ToolOutcome::Handoff(HandoffReport {
            state: HandoffState::Continued,
            ..
        }))
    ));
    let scroll_handle = fixture.handle.clone();
    let scroll = || {
        BrowserRequest::Scroll(ScrollRequest {
            handle: scroll_handle.clone(),
            delta_x: 0,
            delta_y: 10,
            meta: RequestMeta::new(),
        })
    };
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
    assert!(
        fixture
            .gateway
            .tainted_runs
            .contains(&(fixture.principal.bot_id, fixture.principal.run_id))
    );
    // The human-approved read returns content to the model; the run is now
    // tainted, even though the profile declared Public.
    let approval = match fixture
        .gateway
        .invoke(&fixture.principal, read_request(&fixture))
        .unwrap()
    {
        ToolOutcome::NeedsApproval(request) => request,
        other => panic!("expected gate, got {other:?}"),
    };
    let proof = approve(&mut fixture, &approval, false);
    assert!(matches!(
        fixture.gateway.invoke(
            &fixture.principal,
            with_proof(read_request(&fixture), proof)
        ),
        Ok(ToolOutcome::Text(_))
    ));
    // A URL derived from that content cannot become a new public navigation,
    // whatever its host is. The refusal happens before DNS and before a gate.
    assert_eq!(
        fixture.gateway.invoke(
            &fixture.principal,
            BrowserRequest::Open(OpenRequest {
                url: "https://example.com/next".into(),
                read_only: true,
                group: None,
                profile_id: None,
                meta: RequestMeta::new(),
            })
        ),
        Err(BrowserError::TaintedUrl)
    );
    // Coordinator-supplied taint is checked on a fresh principal too.
    let tainted = fixture
        .principal
        .clone()
        .with_taint(crate::authorization::ContentTaint::Authenticated);
    assert_eq!(
        fixture.gateway.invoke(
            &tainted,
            BrowserRequest::Open(OpenRequest {
                url: "https://example.com/next".into(),
                read_only: true,
                group: None,
                profile_id: None,
                meta: RequestMeta::new(),
            })
        ),
        Err(BrowserError::TaintedUrl)
    );
}

#[test]
fn handoff_requires_an_explicit_authenticated_session_grant() {
    let mut fixture = fixture_with(|grant| BrowserGrant {
        allow_authenticated_sessions: false,
        ..grant
    });
    assert_eq!(
        fixture.gateway.invoke(
            &fixture.principal,
            BrowserRequest::Handoff(HandoffRequest {
                handle: fixture.handle.clone(),
                reason: "login".into(),
                timeout_ms: 1_000,
                meta: RequestMeta::new(),
            })
        ),
        Err(BrowserError::SessionGrantRequired)
    );
}

#[test]
fn blocked_and_unknown_tabs_refuse_reads_and_captures() {
    let mut fixture = fixture();
    fixture
        .gateway
        .sessions
        .set_state(
            &fixture.handle,
            SessionState::BlockedHuman,
            sheeps_core::time::Timestamp::from_millis(1_000),
        )
        .unwrap();
    assert_eq!(
        fixture
            .gateway
            .invoke(&fixture.principal, read_request(&fixture)),
        Err(BrowserError::SessionBlocked("blocked_human"))
    );
    assert_eq!(
        fixture.gateway.invoke(
            &fixture.principal,
            BrowserRequest::Wait(WaitRequest {
                handle: fixture.handle.clone(),
                condition: crate::adapter::WaitCondition::Load,
                timeout_ms: 100,
                meta: RequestMeta::new(),
            })
        ),
        Err(BrowserError::SessionBlocked("blocked_human"))
    );
    // Closing is the one recovery path that stays open.
    assert!(matches!(
        fixture.gateway.invoke(
            &fixture.principal,
            BrowserRequest::TabsClose(TabsCloseRequest {
                handle: fixture.handle.clone(),
                meta: RequestMeta::new(),
            })
        ),
        Ok(ToolOutcome::Closed(_))
    ));
}

#[test]
fn a_failed_close_keeps_the_session_and_marks_it_unknown() {
    let mut fixture = fixture();
    fixture.browse.set_close_fails(true);
    assert_eq!(
        fixture.gateway.invoke(
            &fixture.principal,
            BrowserRequest::TabsClose(TabsCloseRequest {
                handle: fixture.handle.clone(),
                meta: RequestMeta::new(),
            })
        ),
        Err(BrowserError::AmbiguousResult("tabs"))
    );
    assert_eq!(
        fixture
            .gateway
            .invoke(&fixture.principal, read_request(&fixture)),
        Err(BrowserError::SessionBlocked("unknown"))
    );
    // A tab Browse never closed is still tracked and can be closed later.
    fixture.browse.set_close_fails(false);
    assert!(matches!(
        fixture.gateway.invoke(
            &fixture.principal,
            BrowserRequest::TabsClose(TabsCloseRequest {
                handle: fixture.handle.clone(),
                meta: RequestMeta::new(),
            })
        ),
        Ok(ToolOutcome::Closed(_))
    ));
}

#[test]
fn an_idle_tab_is_retired_before_the_next_call() {
    let mut fixture = fixture();
    assert_eq!(fixture.browse.tab_count(), 1);
    fixture
        .clock
        .advance(BrowserLimits::default().idle_tab_ms + 1_000);
    assert!(
        fixture
            .gateway
            .invoke(
                &fixture.principal,
                BrowserRequest::Status(StatusRequest {
                    meta: RequestMeta::new(),
                })
            )
            .is_ok()
    );
    // The sweep closed the idle tab in Browse and forgot its handle.
    assert_eq!(fixture.browse.tab_count(), 0);
    assert_eq!(
        fixture
            .gateway
            .invoke(&fixture.principal, read_request(&fixture)),
        Err(BrowserError::TabGone)
    );
}

#[test]
fn closing_a_tab_cancels_a_pending_handoff() {
    let mut fixture = fixture();
    fixture.browse.set_pending_polls(10);
    let started = fixture
        .gateway
        .invoke(
            &fixture.principal,
            BrowserRequest::Handoff(HandoffRequest {
                handle: fixture.handle.clone(),
                reason: "login".into(),
                timeout_ms: 1_000,
                meta: RequestMeta::new(),
            }),
        )
        .unwrap();
    assert!(matches!(
        started,
        ToolOutcome::Handoff(HandoffReport {
            state: HandoffState::Pending,
            ..
        })
    ));
    assert!(
        fixture
            .gateway
            .invoke(
                &fixture.principal,
                BrowserRequest::TabsClose(TabsCloseRequest {
                    handle: fixture.handle.clone(),
                    meta: RequestMeta::new(),
                })
            )
            .is_ok()
    );
    assert!(
        fixture
            .browse
            .calls()
            .contains(&"handoff_cancel".to_owned())
    );
}

#[test]
fn a_pending_handoff_past_its_deadline_is_cancelled() {
    let mut fixture = fixture();
    fixture.browse.set_pending_polls(10);
    let request = || {
        BrowserRequest::Handoff(HandoffRequest {
            handle: fixture.handle.clone(),
            reason: "login".into(),
            timeout_ms: 1_000,
            meta: RequestMeta::new(),
        })
    };
    fixture
        .gateway
        .invoke(&fixture.principal, request())
        .unwrap();
    fixture.clock.advance(6_001);
    assert_eq!(
        fixture.gateway.invoke(&fixture.principal, request()),
        Err(BrowserError::HandoffTimeout)
    );
    assert!(
        fixture
            .browse
            .calls()
            .contains(&"handoff_cancel".to_owned())
    );
}

#[test]
fn end_run_keeps_run_state_while_a_tab_is_orphaned() {
    let mut fixture = fixture();
    fixture.browse.set_close_fails(true);
    let (bot, run) = (fixture.principal.bot_id, fixture.principal.run_id);
    let end = fixture.gateway.end_run(bot, run);
    assert_eq!(end.closed_tabs, 0);
    assert_eq!(end.failed_tabs, 1);
    assert!(!end.profile_erased);
    // The handle and the run's state survive; deleting them would strand a
    // live tab that still holds this run's cookies.
    assert!(
        fixture
            .gateway
            .sessions
            .browse_tab(&fixture.handle)
            .is_some()
    );
    fixture.browse.set_close_fails(false);
    let end = fixture.gateway.end_run(bot, run);
    assert_eq!(end.closed_tabs, 1);
    assert_eq!(end.failed_tabs, 0);
    assert!(
        fixture
            .gateway
            .sessions
            .browse_tab(&fixture.handle)
            .is_none()
    );
}

#[test]
fn a_challenge_in_the_open_snapshot_blocks_the_tab() {
    let mut fixture = fixture();
    fixture.browse.set_challenge_on_snapshot(Some("captcha"));
    let opened = fixture.open("https://example.com/two");
    assert_eq!(opened.challenge.as_deref(), Some("captcha"));
    assert_eq!(
        fixture.gateway.invoke(
            &fixture.principal,
            BrowserRequest::Read(ReadRequest {
                handle: opened.handle,
                meta: RequestMeta::new(),
            })
        ),
        Err(BrowserError::SessionBlocked("blocked_human"))
    );
}

#[test]
fn an_ambiguous_open_abandons_only_its_own_group() {
    let mut fixture = fixture();
    let original_tabs = fixture.browse.tab_count();
    fixture.browse.set_ambiguous_open(true);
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
        Err(BrowserError::AmbiguousResult("open"))
    );
    // The tab that may have been created is gone, and the earlier tab of the
    // same run was not touched by the group compensation.
    assert_eq!(fixture.browse.tab_count(), original_tabs);
    assert!(fixture.browse.calls().contains(&"close_group".to_owned()));
    assert!(fixture.read().text.as_str().contains("example.com"));
}

#[test]
fn browser_offline_invalidates_every_live_session() {
    let mut fixture = fixture();
    fixture.browse.set_offline(true);
    assert_eq!(
        fixture
            .gateway
            .invoke(&fixture.principal, read_request(&fixture)),
        Err(BrowserError::BrowserOffline)
    );
    fixture.browse.set_offline(false);
    // The handle is retained for reconciliation but is no longer Running.
    assert_eq!(
        fixture
            .gateway
            .invoke(&fixture.principal, read_request(&fixture)),
        Err(BrowserError::SessionBlocked("unknown"))
    );
}

#[test]
fn a_tab_group_is_always_prefixed_by_the_run() {
    let mut fixture = fixture();
    let outcome = fixture
        .gateway
        .invoke(
            &fixture.principal,
            BrowserRequest::Open(OpenRequest {
                url: "https://example.com/shared".into(),
                read_only: false,
                group: Some("shared".into()),
                profile_id: None,
                meta: RequestMeta::new(),
            }),
        )
        .unwrap();
    assert!(matches!(outcome, ToolOutcome::Opened(_)));
    let group = fixture.browse.opened_groups().pop().unwrap();
    let run = fixture.principal.run_id.to_string().to_ascii_lowercase();
    // The suffix is part of the run prefix, and each attempt gets its own
    // final component so an abandoned open cannot close earlier tabs.
    assert!(group.starts_with(&format!("run-{run}.shared.open-")));
}
