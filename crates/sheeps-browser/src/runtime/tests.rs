use super::*;
use crate::class::ApprovalClass;
use serde_json::json;

#[test]
fn descriptors_keep_the_web_family_and_class_shape() {
    let descriptor = ToolDescriptor::new(BrowserTool::Read, ApprovalClass::A2);
    assert_eq!(descriptor.name, "browser.read");
    assert_eq!(descriptor.family, crate::class::BrowserFamily::Browser);
    assert_eq!(descriptor.class, ApprovalClass::A2);
    assert!(descriptor.idempotent);
    assert_eq!(
        ToolDescriptor::new(BrowserTool::Act, ApprovalClass::A2).class,
        ApprovalClass::A2
    );
    assert!(!ToolDescriptor::new(BrowserTool::Act, ApprovalClass::A2).idempotent);
}

#[test]
fn a_model_call_parses_only_allowlisted_fields() {
    let call = ToolCall::new(
        "browser.act",
        json!({
            "handle": TabHandle::from_u128(1).as_str(),
            "action": "click",
            "reference": "e42",
            "page_digest": ContentHash::compute_bytes(b"page").to_string()
        }),
    );
    let request = parse_call(&call).unwrap();
    assert_eq!(request.tool(), BrowserTool::Act);
}

#[test]
fn raw_primitives_and_credential_fields_are_refused() {
    for name in ["eval", "browser.eval", "browser.raw_eval", "settings"] {
        assert_eq!(
            parse_call(&ToolCall::new(name, json!({}))),
            Err(BrowserError::UnknownTool)
        );
    }
    let handle = TabHandle::from_u128(1).as_str().to_owned();
    for extra in [
        json!({ "cookie": "session=abc" }),
        json!({ "token": "abc" }),
        json!({ "password": "hunter2" }),
        json!({ "browser_id": "chrome-1" }),
        json!({ "tab_id": 7 }),
        json!({ "path": "/home/pastor/profile" }),
        json!({ "approval": {} }),
        json!({ "unexpected": 1 }),
    ] {
        let mut args = json!({
            "handle": handle,
            "action": "click",
            "reference": "e42",
            "page_digest": ContentHash::compute_bytes(b"page").to_string()
        });
        let object = args.as_object_mut().unwrap();
        for (key, value) in extra.as_object().unwrap() {
            object.insert(key.clone(), value.clone());
        }
        assert_eq!(
            parse_call(&ToolCall::new("browser.act", args)),
            Err(BrowserError::InvalidRequest("argument"))
        );
    }
}

#[test]
fn a_missing_session_grant_fails_closed_before_dispatch() {
    let bot = BotId::from_ulid(ulid::Ulid::new());
    let run = RunId::from_ulid(ulid::Ulid::new());
    let principal =
        Principal::new(bot, run, "ws", crate::authorization::BrowserGrant::empty()).unwrap();
    assert_eq!(
        NoSessionGrants.authorize(
            &principal,
            BrowserTool::Read,
            None,
            None,
            None,
            Timestamp::from_millis(1)
        ),
        Err(BrowserError::SessionGrantRequired)
    );
}

fn grant_fixture() -> (
    Principal,
    ProfileId,
    TabHandle,
    Origin,
    MemoryGrantRepository,
    GrantSessionPort,
) {
    let bot = BotId::from_ulid(ulid::Ulid::new());
    let run = RunId::from_ulid(ulid::Ulid::new());
    let profile = ProfileId::for_run(run);
    let handle = TabHandle::from_u128(7);
    let origin = Origin::parse("https://example.com").unwrap();
    let grant = SessionGrant {
        grant_id: "grant-test".into(),
        bot_id: bot,
        run_id: run,
        profile_id: profile.clone(),
        tab_handle: Some(handle.clone()),
        origins: [origin.clone()].into_iter().collect(),
        verbs: [SessionVerb::Read, SessionVerb::Act].into_iter().collect(),
        expires_at: Timestamp::from_millis(100),
        revoked_at: None,
        approval_id: "approval-test".into(),
    };
    let repository = MemoryGrantRepository::new();
    repository.put(grant);
    let principal =
        Principal::new(bot, run, "ws", crate::authorization::BrowserGrant::empty()).unwrap();
    (
        principal,
        profile,
        handle,
        origin,
        repository.clone(),
        GrantSessionPort::new(Arc::new(repository)),
    )
}

#[test]
fn grant_port_checks_revocation_and_pinned_handle() {
    let (principal, profile, handle, origin, repository, port) = grant_fixture();
    let now = Timestamp::from_millis(50);
    assert_eq!(
        port.authorize(
            &principal,
            BrowserTool::Read,
            Some(&handle),
            Some(&profile),
            Some(&origin),
            now,
        ),
        Ok(())
    );
    assert_eq!(
        port.authorize(
            &principal,
            BrowserTool::Read,
            None,
            Some(&profile),
            Some(&origin),
            now,
        ),
        Err(BrowserError::SessionGrantRequired)
    );
    assert_eq!(
        port.authorize(
            &principal,
            BrowserTool::Read,
            Some(&handle),
            Some(&profile),
            Some(&origin),
            Timestamp::from_millis(101),
        ),
        Err(BrowserError::SessionGrantRequired)
    );
    assert!(repository.revoke(
        principal.bot_id,
        principal.run_id,
        &profile,
        Timestamp::from_millis(60)
    ));
    assert_eq!(
        port.authorize(
            &principal,
            BrowserTool::Read,
            Some(&handle),
            Some(&profile),
            Some(&origin),
            now,
        ),
        Err(BrowserError::SessionGrantRequired)
    );
}

#[test]
fn grant_port_checks_origin_and_profile_without_origin() {
    let (principal, profile, handle, _origin, _repository, port) = grant_fixture();
    let now = Timestamp::from_millis(50);
    let other = Origin::parse("https://other.example").unwrap();
    assert_eq!(
        port.authorize(
            &principal,
            BrowserTool::Read,
            Some(&handle),
            Some(&profile),
            Some(&other),
            now,
        ),
        Err(BrowserError::SessionGrantRequired)
    );
    // A missing origin still needs a live grant for the resolved profile;
    // status stays on the capability fence (no profile resolved).
    assert_eq!(
        port.authorize(&principal, BrowserTool::Status, None, None, None, now,),
        Ok(())
    );
    assert_eq!(
        port.authorize(
            &principal,
            BrowserTool::ProfileBind,
            Some(&handle),
            Some(&profile),
            None,
            now,
        ),
        Ok(())
    );
}

#[test]
fn store_grant_repository_survives_reopen_and_revocation() {
    let root = std::env::temp_dir().join(format!("sheeps-browser-grants-{}", ulid::Ulid::new()));
    let path = root.join("store.sqlite");
    let bot = BotId::from_ulid(ulid::Ulid::new());
    let run = RunId::from_ulid(ulid::Ulid::new());
    let profile = ProfileId::for_run(run);
    let grant = SessionGrant {
        grant_id: "durable-1".into(),
        bot_id: bot,
        run_id: run,
        profile_id: profile.clone(),
        tab_handle: None,
        origins: [Origin::parse("https://example.com").unwrap()]
            .into_iter()
            .collect(),
        verbs: [SessionVerb::Read].into_iter().collect(),
        expires_at: Timestamp::from_millis(500),
        revoked_at: None,
        approval_id: "approval-durable".into(),
    };
    {
        let repository = StoreGrantRepository::new(Arc::new(Mutex::new(
            sheeps_store::Store::open(path.clone()).unwrap(),
        )));
        repository.put(grant.clone()).unwrap();
    }
    {
        let reopened = StoreGrantRepository::new(Arc::new(Mutex::new(
            sheeps_store::Store::open(path.clone()).unwrap(),
        )));
        assert_eq!(reopened.load(bot, run, &profile).unwrap(), Some(grant));
        assert!(
            reopened
                .revoke(bot, run, &profile, Timestamp::from_millis(50))
                .unwrap()
        );
    }
    let third = StoreGrantRepository::new(Arc::new(Mutex::new(
        sheeps_store::Store::open(path.clone()).unwrap(),
    )));
    let loaded = third.load(bot, run, &profile).unwrap().unwrap();
    assert_eq!(loaded.revoked_at, Some(Timestamp::from_millis(50)));
    let port = GrantSessionPort::new(Arc::new(third));
    let principal =
        Principal::new(bot, run, "ws", crate::authorization::BrowserGrant::empty()).unwrap();
    assert_eq!(
        port.authorize(
            &principal,
            BrowserTool::Read,
            None,
            Some(&profile),
            Some(&Origin::parse("https://example.com").unwrap()),
            Timestamp::from_millis(40),
        ),
        Err(BrowserError::SessionGrantRequired)
    );
    drop(port);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn tool_call_debug_never_formats_arguments() {
    let call = ToolCall::new("browser.act", json!({"value": "sentinel-secret"}));
    let rendered = format!("{call:?}");
    assert!(rendered.contains("<redacted>"));
    assert!(!rendered.contains("sentinel-secret"));
}

#[test]
fn session_grant_is_bound_to_profile_and_scope() {
    let bot = BotId::from_ulid(ulid::Ulid::new());
    let run = RunId::from_ulid(ulid::Ulid::new());
    let profile = ProfileId::for_run(run);
    let other_profile = ProfileId::for_bot(bot);
    let origin = Origin::parse("https://example.com").unwrap();
    let pinned_handle = TabHandle::from_u128(1);
    let grant = SessionGrant {
        grant_id: "grant-1".into(),
        bot_id: bot,
        run_id: run,
        profile_id: profile.clone(),
        tab_handle: Some(pinned_handle.clone()),
        origins: [origin.clone()].into_iter().collect(),
        verbs: [SessionVerb::Read].into_iter().collect(),
        expires_at: Timestamp::from_millis(100),
        revoked_at: None,
        approval_id: "approval-1".into(),
    };
    assert!(grant.covers(
        Timestamp::from_millis(50),
        bot,
        run,
        &profile,
        Some(&pinned_handle),
        BrowserTool::Read,
        Some(&origin)
    ));
    assert!(!grant.covers(
        Timestamp::from_millis(50),
        bot,
        run,
        &other_profile,
        Some(&pinned_handle),
        BrowserTool::Read,
        Some(&origin)
    ));
    assert!(!grant.covers(
        Timestamp::from_millis(101),
        bot,
        run,
        &profile,
        Some(&pinned_handle),
        BrowserTool::Read,
        Some(&origin)
    ));
    assert!(!grant.covers(
        Timestamp::from_millis(50),
        bot,
        run,
        &profile,
        Some(&pinned_handle),
        BrowserTool::Act,
        Some(&origin)
    ));
    assert!(!grant.covers(
        Timestamp::from_millis(50),
        bot,
        run,
        &profile,
        None,
        BrowserTool::Read,
        Some(&origin)
    ));
}
