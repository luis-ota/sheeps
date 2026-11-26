//! Approval gates and profile binding.

use super::*;

#[test]
fn a3_profile_bind_requires_step_up() {
    let mut fixture = fixture_with(|grant| BrowserGrant {
        tools: [BrowserTool::ProfileBind].into_iter().collect(),
        ..grant
    });
    let binding = ProfileBinding::new(
        ProfileId::for_bot(fixture.principal.bot_id),
        ProfileKind::Bot,
        Some(fixture.principal.bot_id),
        "ws",
        DataClass::Internal,
        false,
        true,
    )
    .unwrap();
    let mut grant = fixture.principal.grant.clone();
    grant.tools.insert(BrowserTool::ProfileBind);
    grant.profiles.insert(binding.id().clone());
    fixture.principal.grant = grant;
    fixture.gateway.offer_profile(binding.clone()).unwrap();
    let request = || {
        BrowserRequest::ProfileBind(ProfileBindRequest {
            profile_id: binding.id().clone(),
            meta: RequestMeta::new(),
        })
    };
    let gate = fixture
        .gateway
        .invoke(&fixture.principal, request())
        .unwrap();
    let ToolOutcome::NeedsApproval(approval) = gate else {
        panic!("expected approval");
    };
    assert_eq!(
        fixture.gateway.record_human_approval(
            fixture.principal.bot_id,
            fixture.principal.run_id,
            approval.op_hash,
            false,
        ),
        Err(BrowserError::ApprovalMismatch)
    );
    let proof = ApprovalProof {
        op_hash: approval.op_hash,
        tab_handle: approval
            .tab_handle
            .unwrap_or_else(|| TabHandle::from_u128(1)),
        page_digest: approval.page_digest,
        policy_version: approval.policy_version,
        grant_version: approval.grant_version,
        expires_at: approval.expires_at,
        approved_by_human: true,
        step_up: false,
    };
    let mut retry = request();
    if let BrowserRequest::ProfileBind(request) = &mut retry {
        request.meta = RequestMeta::new().with_approval(proof);
    }
    assert_eq!(
        fixture.gateway.invoke(&fixture.principal, retry),
        Err(BrowserError::ApprovalMismatch)
    );
}

#[test]
fn expired_approval_is_refused() {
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
    fixture
        .clock
        .advance(BrowserLimits::default().approval_ttl_ms + 1_000);
    let mut request = act(fixture.digest);
    request.meta = RequestMeta::new().with_approval(proof);
    assert_eq!(
        fixture
            .gateway
            .invoke(&fixture.principal, BrowserRequest::Act(request)),
        Err(BrowserError::ApprovalExpired)
    );
}

#[test]
fn a_consumed_approval_is_audited_with_its_hash() {
    let mut fixture = fixture();
    let request = act_request(&fixture, fixture.digest);
    let gate = fixture
        .gateway
        .invoke(&fixture.principal, request.clone())
        .unwrap();
    let ToolOutcome::NeedsApproval(approval) = gate else {
        panic!("expected approval");
    };
    let op_hash = approval.op_hash;
    let proof = approve(&mut fixture, &approval, false);
    fixture
        .gateway
        .invoke(&fixture.principal, with_proof(request, proof))
        .unwrap();
    let event = fixture.audit.events().pop().unwrap();
    assert_eq!(event.decision, AuditDecision::Approved);
    assert_eq!(event.op_hash, Some(op_hash));
}

#[test]
fn a_profile_bind_succeeds_with_step_up() {
    let mut fixture = fixture_with(|grant| BrowserGrant {
        tools: [BrowserTool::ProfileBind].into_iter().collect(),
        ..grant
    });
    let binding = ProfileBinding::new(
        ProfileId::for_bot(fixture.principal.bot_id),
        ProfileKind::Bot,
        Some(fixture.principal.bot_id),
        "ws",
        DataClass::Internal,
        false,
        true,
    )
    .unwrap();
    let mut grant = fixture.principal.grant.clone();
    grant.tools.insert(BrowserTool::ProfileBind);
    grant.profiles.insert(binding.id().clone());
    fixture.principal.grant = grant;
    fixture.gateway.offer_profile(binding.clone()).unwrap();
    let request = || {
        BrowserRequest::ProfileBind(ProfileBindRequest {
            profile_id: binding.id().clone(),
            meta: RequestMeta::new(),
        })
    };
    let gate = fixture
        .gateway
        .invoke(&fixture.principal, request())
        .unwrap();
    let ToolOutcome::NeedsApproval(approval) = gate else {
        panic!("expected approval");
    };
    let proof = approve(&mut fixture, &approval, true);
    let mut retry = request();
    if let BrowserRequest::ProfileBind(request) = &mut retry {
        request.meta = RequestMeta::new().with_approval(proof);
    }
    assert_eq!(
        fixture.gateway.invoke(&fixture.principal, retry),
        Ok(ToolOutcome::ProfileBound(binding.id().clone()))
    );
    assert!(fixture.gateway.profiles.get(binding.id()).is_some());
}
