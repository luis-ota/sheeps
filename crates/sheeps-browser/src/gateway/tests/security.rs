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

#[test]
fn concurrent_bots_and_runs_are_isolated_and_cleaned_by_end_run() {
    let root = std::env::temp_dir().join(format!("sheeps-gw-iso-{}", Ulid::new()));
    let profiles_root = root.join("profiles");
    let artifacts_root = root.join("artifacts");
    let browse = FakeBrowse::new();
    let mut gateway = BrowserGateway::new(
        Box::new(browse.clone()),
        Box::new(LocalArtifacts::new(artifacts_root.clone())),
        Box::new(SequenceHandleGenerator::starting_at(0)),
        Box::new(TestClock::new(1_000)),
        Box::new(RecordingAudit::default()),
        ApprovalKey::from_bytes([11_u8; 32]),
    )
    .with_resolver(Box::new(TestResolver))
    .with_profile_files(crate::profile::ProfileFiles::new(profiles_root.clone()));

    let bot_a = BotId::from_ulid(Ulid::new());
    let run_1 = RunId::from_ulid(Ulid::new());
    let bot_b = BotId::from_ulid(Ulid::new());
    let run_2 = RunId::from_ulid(Ulid::new());

    let prof_a = gateway
        .open_run_profile(bot_a, run_1, "ws", DataClass::Public)
        .unwrap()
        .with_browser("fake-chrome");
    // Re-register with pinned browser for test fixture.
    gateway.profiles.remove(prof_a.id());
    gateway.register_profile(prof_a.clone()).unwrap();

    let prof_b = gateway
        .open_run_profile(bot_b, run_2, "ws", DataClass::Public)
        .unwrap()
        .with_browser("fake-chrome");
    gateway.profiles.remove(prof_b.id());
    gateway.register_profile(prof_b.clone()).unwrap();

    let grant_a = BrowserGrant::empty()
        .tools(BrowserTool::ALL)
        .max_class(ApprovalClass::A3)
        .allow_origin(Origin::parse("https://example.com").unwrap())
        .allow_profile(prof_a.id().clone());
    let grant_b = BrowserGrant::empty()
        .tools(BrowserTool::ALL)
        .max_class(ApprovalClass::A3)
        .allow_origin(Origin::parse("https://example.com").unwrap())
        .allow_profile(prof_b.id().clone());

    let principal_a = Principal::new(bot_a, run_1, "ws", grant_a).unwrap();
    let principal_b = Principal::new(bot_b, run_2, "ws", grant_b).unwrap();

    let open_req = || {
        BrowserRequest::Open(OpenRequest {
            url: "https://example.com".into(),
            read_only: false,
            group: None,
            profile_id: None,
            meta: RequestMeta::new(),
        })
    };
    let ToolOutcome::Opened(open_a) = gateway.invoke(&principal_a, open_req()).unwrap() else {
        panic!("expected open_a");
    };
    let ToolOutcome::Opened(open_b) = gateway.invoke(&principal_b, open_req()).unwrap() else {
        panic!("expected open_b");
    };

    // Bot B cannot touch Bot A's tab handle.
    assert_eq!(
        gateway.invoke(
            &principal_b,
            BrowserRequest::Read(ReadRequest {
                handle: open_a.handle.clone(),
                meta: RequestMeta::new(),
            })
        ),
        Err(BrowserError::Scope)
    );

    // Screenshot for each bot lands under <root>/store/<bot>/<run>/.
    let shot_a = gateway
        .invoke(
            &principal_a,
            BrowserRequest::Screenshot(ScreenshotRequest {
                handle: open_a.handle.clone(),
                artifact_id: "shot".into(),
                format: ScreenshotFormat::Png,
                full_page: false,
                meta: RequestMeta::new(),
            }),
        )
        .unwrap();
    assert!(matches!(shot_a, ToolOutcome::Screenshot(_)));
    assert!(
        artifacts_root
            .join("store")
            .join(bot_a.to_string())
            .join(run_1.to_string())
            .join("shot")
            .exists()
    );

    // Ending (bot_a, run_1) cleans up only A's tabs, artifacts, and profile.
    let end = gateway.end_run(bot_a, run_1);
    assert_eq!(end.closed_tabs, 1);
    assert!(end.profile_erased);
    assert!(
        !artifacts_root
            .join("store")
            .join(bot_a.to_string())
            .join(run_1.to_string())
            .exists()
    );
    assert!(gateway.sessions.is_live(&open_b.handle));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn persistent_profile_auth_survives_restart_and_enforces_tainted_url() {
    let root = std::env::temp_dir().join(format!("sheeps-gw-auth-restart-{}", Ulid::new()));
    fs::create_dir_all(&root).unwrap();
    let store = Arc::new(Mutex::new(
        sheeps_store::Store::open(root.join("state.sqlite3")).unwrap(),
    ));
    let bot = BotId::from_ulid(Ulid::new());
    let run_1 = RunId::from_ulid(Ulid::new());
    let run_2 = RunId::from_ulid(Ulid::new());
    let profile_id = ProfileId::parse("bot-persistent").unwrap();
    let profile = ProfileBinding::new(
        profile_id.clone(),
        ProfileKind::Bot,
        Some(bot),
        "ws",
        DataClass::Public,
        false,
        true,
    )
    .unwrap()
    .with_browser("fake-chrome");

    let grant = BrowserGrant::empty()
        .tools(BrowserTool::ALL)
        .max_class(ApprovalClass::A3)
        .allow_origin(Origin::parse("https://example.com").unwrap())
        .allow_profile(profile_id.clone())
        .provider_clearance(DataClass::Restricted)
        .authenticated_sessions(true);

    // First gateway: complete a handoff, marking the persistent profile authenticated.
    let browse = FakeBrowse::new();
    let mut gw1 = BrowserGateway::new(
        Box::new(browse.clone()),
        Box::new(LocalArtifacts::new(root.join("artifacts"))),
        Box::new(SequenceHandleGenerator::starting_at(0)),
        Box::new(TestClock::new(1_000)),
        Box::new(crate::audit::StoreAuditSink::new(store.clone())),
        crate::approval::ApprovalKey::load_or_create(&store).unwrap(),
    )
    .with_resolver(Box::new(TestResolver))
    .with_profile_auth_store(Box::new(crate::profile::StoreProfileAuthStore::new(
        store.clone(),
    )))
    .unwrap();
    gw1.register_profile(profile.clone()).unwrap();
    let p1 = Principal::new(bot, run_1, "ws", grant.clone()).unwrap();
    let ToolOutcome::Opened(opened_1) = gw1
        .invoke(
            &p1,
            BrowserRequest::Open(OpenRequest {
                url: "https://example.com".into(),
                read_only: false,
                group: None,
                profile_id: Some(profile_id.clone()),
                meta: RequestMeta::new(),
            }),
        )
        .unwrap()
    else {
        panic!("expected open");
    };
    let handoff_req = || {
        BrowserRequest::Handoff(HandoffRequest {
            handle: opened_1.handle.clone(),
            reason: "login".into(),
            timeout_ms: 5_000,
            meta: RequestMeta::new(),
        })
    };
    let ToolOutcome::Handoff(started) = gw1.invoke(&p1, handoff_req()).unwrap() else {
        panic!("expected pending handoff");
    };
    assert_eq!(started.state, HandoffState::Pending);
    let ToolOutcome::Handoff(handoff) = gw1.invoke(&p1, handoff_req()).unwrap() else {
        panic!("expected continued handoff");
    };
    assert_eq!(handoff.state, HandoffState::Continued);

    // Simulated restart: construct a fresh BrowserGateway backed by the same Store.
    let mut gw2 = BrowserGateway::new(
        Box::new(FakeBrowse::new()),
        Box::new(LocalArtifacts::new(root.join("artifacts"))),
        Box::new(SequenceHandleGenerator::starting_at(10)),
        Box::new(TestClock::new(2_000)),
        Box::new(crate::audit::StoreAuditSink::new(store.clone())),
        crate::approval::ApprovalKey::load_or_create(&store).unwrap(),
    )
    .with_resolver(Box::new(TestResolver))
    .with_profile_auth_store(Box::new(crate::profile::StoreProfileAuthStore::new(
        store.clone(),
    )))
    .unwrap();
    gw2.register_profile(profile).unwrap();
    let p2 = Principal::new(bot, run_2, "ws", grant).unwrap();
    let ToolOutcome::Opened(opened_2) = gw2
        .invoke(
            &p2,
            BrowserRequest::Open(OpenRequest {
                url: "https://example.com".into(),
                read_only: false,
                group: None,
                profile_id: Some(profile_id),
                meta: RequestMeta::new(),
            }),
        )
        .unwrap()
    else {
        panic!("expected open after restart");
    };

    // Reading from the persisted authenticated profile must be gated `a2` even after restart.
    let gate = gw2
        .invoke(
            &p2,
            BrowserRequest::Read(ReadRequest {
                handle: opened_2.handle.clone(),
                meta: RequestMeta::new(),
            }),
        )
        .unwrap();
    let ToolOutcome::NeedsApproval(req) = gate else {
        panic!("expected a2 gate on authenticated profile after restart");
    };
    assert_eq!(req.class, ApprovalClass::A2);
    gw2.record_human_approval(bot, run_2, req.op_hash, None)
        .unwrap();
    let proof = ApprovalProof {
        op_hash: req.op_hash,
        tab_handle: opened_2.handle.clone(),
        page_digest: req.page_digest,
        policy_version: req.policy_version,
        grant_version: req.grant_version,
        expires_at: req.expires_at,
        approved_by_human: true,
        step_up: false,
    };
    let read_out = gw2
        .invoke(
            &p2,
            BrowserRequest::Read(ReadRequest {
                handle: opened_2.handle,
                meta: RequestMeta::new().with_approval(proof),
            }),
        )
        .unwrap();
    assert!(matches!(read_out, ToolOutcome::Text(_)));

    // After reading authenticated content, any subsequent open in the run fails with E_TAINTED_URL.
    assert_eq!(
        gw2.invoke(
            &p2,
            BrowserRequest::Open(OpenRequest {
                url: "https://example.com/next".into(),
                read_only: true,
                group: None,
                profile_id: None,
                meta: RequestMeta::new(),
            }),
        ),
        Err(BrowserError::TaintedUrl)
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn durable_audit_chain_approval_key_and_signed_step_up_work_end_to_end() {
    let root = std::env::temp_dir().join(format!("sheeps-gw-audit-stepup-{}", Ulid::new()));
    fs::create_dir_all(&root).unwrap();
    let store = Arc::new(Mutex::new(
        sheeps_store::Store::open(root.join("state.sqlite3")).unwrap(),
    ));
    let key1 = crate::approval::ApprovalKey::load_or_create(&store).unwrap();
    let key2 = crate::approval::ApprovalKey::load_or_create(&store).unwrap();
    assert_eq!(key1, key2);

    let mut audit = crate::audit::StoreAuditSink::new(store.clone());
    let bot = BotId::from_ulid(Ulid::new());
    let run = RunId::from_ulid(Ulid::new());
    let op_hash = ContentHash::compute_bytes(b"op-1");

    // Verify SignedStepUpVerifier enforces single-use and rejects wrong key/replay.
    let mut verifier = crate::approval::SignedStepUpVerifier::new(key1.clone());
    let assertion = crate::approval::SignedStepUpVerifier::issue_assertion(
        &key1, "pastor", bot, run, op_hash, "nonce-1",
    );
    assert!(
        verifier
            .verify(
                "pastor",
                bot,
                run,
                op_hash,
                &assertion,
                Timestamp::from_millis(1_000)
            )
            .is_ok()
    );
    // Replay of the same assertion fails.
    assert_eq!(
        verifier
            .verify(
                "pastor",
                bot,
                run,
                op_hash,
                &assertion,
                Timestamp::from_millis(1_001)
            )
            .unwrap_err(),
        BrowserError::ApprovalMismatch
    );

    // Record a Pending intent and verify it survives in StoreAuditSink::pending_intents().
    audit
        .record(AuditEvent {
            call_id: "call-pending-1".into(),
            occurred_at: Timestamp::from_millis(1_000),
            tool: BrowserTool::Act,
            class: ApprovalClass::A3,
            decision: AuditDecision::Pending,
            bot_id: bot,
            run_id: run,
            workspace_id: "ws".into(),
            profile_id: None,
            tab_handle: None,
            origin_digest: None,
            page_digest: None,
            op_hash: Some(op_hash),
            action: Some("click".into()),
            error_code: None,
            bytes_out: 0,
        })
        .unwrap();
    assert_eq!(audit.pending_intents().unwrap().len(), 1);
    assert_eq!(audit.verify_chain().unwrap(), 1);

    let _ = fs::remove_dir_all(&root);
}
