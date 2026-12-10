//! Offline gateway tests with the in-memory Browse double.

use std::fs;
use std::sync::{Arc, Mutex};

use sheeps_core::hash::ContentHash;
use sheeps_core::ids::{BotId, RunId};
use ulid::Ulid;

use super::*;
use crate::adapter::fake::FakeBrowse;
use crate::adapter::{ActAction, HandoffOutcome, ScreenshotFormat};
use crate::artifact::{ArtifactSink, LocalArtifacts};
use crate::authorization::{ApprovalProof, ApprovalRequest, BrowserGrant, Principal};
use crate::class::{ApprovalClass, BrowserTool};
use crate::origin::{AddressResolver, Origin};

use crate::profile::{DataClass, ProfileBinding, ProfileId, ProfileKind};
use crate::protocol::*;
use crate::runtime::{NoSessionGrants, ToolCall};
use crate::session::{SequenceHandleGenerator, SessionState, TabHandle};

mod approvals;
mod artifacts;
mod basic;
mod idempotency;
mod lifecycle;
mod security;

#[derive(Clone, Default)]
struct RecordingAudit(Arc<Mutex<Vec<AuditEvent>>>);

/// Resolver for offline tests: every name is a public address.
struct TestResolver;

impl AddressResolver for TestResolver {
    fn resolve(&self, _host: &str, _port: u16) -> BrowserResult<Vec<std::net::IpAddr>> {
        Ok(vec![std::net::IpAddr::V4(std::net::Ipv4Addr::new(
            93, 184, 216, 34,
        ))])
    }
}

#[derive(Default)]
struct TestStepUp {
    used: std::collections::BTreeMap<ContentHash, String>,
}

impl StepUpVerifier for TestStepUp {
    fn verify(
        &mut self,
        _human: &str,
        _bot: BotId,
        _run: RunId,
        op_hash: ContentHash,
        assertion: &str,
        _now: sheeps_core::time::Timestamp,
    ) -> BrowserResult<()> {
        if assertion != "test-local-step-up" {
            return Err(BrowserError::ApprovalMismatch);
        }
        // Single use, bound to one operation: replaying the assertion for a
        // different op_hash is refused.
        if self.used.iter().any(|(_, value)| value == assertion) || self.used.contains_key(&op_hash)
        {
            return Err(BrowserError::ApprovalMismatch);
        }
        self.used.insert(op_hash, assertion.to_owned());
        Ok(())
    }
}
impl AuditSink for RecordingAudit {
    fn record(&mut self, event: AuditEvent) -> BrowserResult<()> {
        self.0
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .push(event);
        Ok(())
    }

    fn pending_intents(&mut self) -> BrowserResult<Vec<AuditEvent>> {
        let events = self.events();
        Ok(events
            .iter()
            .filter(|event| {
                event.decision == AuditDecision::Pending
                    && !events.iter().any(|other| {
                        other.call_id == event.call_id && other.decision != AuditDecision::Pending
                    })
            })
            .cloned()
            .collect())
    }
}

impl RecordingAudit {
    fn events(&self) -> Vec<AuditEvent> {
        self.0
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone()
    }
}

struct Fixture {
    gateway: BrowserGateway,
    browse: FakeBrowse,
    audit: RecordingAudit,
    clock: TestClock,
    principal: Principal,
    handle: TabHandle,
    digest: ContentHash,
    root: std::path::PathBuf,
}

fn fixture() -> Fixture {
    fixture_with(|grant| grant)
}

fn fixture_with(configure: impl FnOnce(BrowserGrant) -> BrowserGrant) -> Fixture {
    fixture_profile(DataClass::Public, DataClass::Public, configure)
}

fn fixture_profile(
    class: DataClass,
    clearance: DataClass,
    configure: impl FnOnce(BrowserGrant) -> BrowserGrant,
) -> Fixture {
    fixture_binding(class, clearance, false, configure)
}

fn fixture_binding(
    class: DataClass,
    clearance: DataClass,
    read_only: bool,
    configure: impl FnOnce(BrowserGrant) -> BrowserGrant,
) -> Fixture {
    let browse = FakeBrowse::new();
    let root = std::env::temp_dir().join(format!("sheeps-browser-gw-{}", Ulid::new()));
    let artifacts = LocalArtifacts::new(root.clone());
    let handles = Box::new(SequenceHandleGenerator::starting_at(0));
    let clock = TestClock::new(1_000);
    let audit = RecordingAudit::default();
    let mut gateway = BrowserGateway::new(
        Box::new(browse.clone()),
        Box::new(artifacts),
        handles,
        Box::new(clock.clone()),
        Box::new(audit.clone()),
        ApprovalKey::from_bytes([7_u8; 32]),
    )
    .with_resolver(Box::new(TestResolver))
    .with_step_up_verifier(Box::new(TestStepUp::default()));
    let bot = BotId::from_ulid(Ulid::new());
    let run = RunId::from_ulid(Ulid::new());
    let profile = ProfileBinding::new(
        ProfileId::for_run(run),
        ProfileKind::EphemeralRun,
        Some(bot),
        "ws",
        class,
        read_only,
        false,
    )
    .unwrap()
    // R1: every profile must name the browser it runs in; there is no
    // single-browser fallback.
    .with_browser("fake-chrome");
    gateway.register_profile(profile.clone()).unwrap();
    let grant = configure(
        BrowserGrant::empty()
            .tools(BrowserTool::ALL)
            .max_class(ApprovalClass::A3)
            .allow_origin(Origin::parse("https://example.com").unwrap())
            .allow_upload_destination(
                Origin::parse("https://example.com").unwrap(),
                DataClass::Public,
            )
            .allow_profile(profile.id().clone())
            .provider_clearance(clearance)
            .authenticated_sessions(true),
    );
    let principal = Principal::new(bot, run, "ws", grant).unwrap();
    let mut fixture = Fixture {
        gateway,
        browse,
        audit,
        clock,
        principal,
        handle: TabHandle::from_u128(0),
        digest: ContentHash::compute_bytes(b""),
        root,
    };
    if fixture.principal.grant.allows_tool(BrowserTool::Open) {
        let opened = fixture.open("https://example.com");
        fixture.handle = opened.handle;
        fixture.digest = opened.page_digest;
    }
    fixture
}

impl Fixture {
    fn open(&mut self, url: &str) -> OpenResult {
        match self
            .gateway
            .invoke(
                &self.principal,
                BrowserRequest::Open(OpenRequest {
                    url: url.to_owned(),
                    read_only: false,
                    group: None,
                    profile_id: None,
                    meta: RequestMeta::new(),
                }),
            )
            .unwrap()
        {
            ToolOutcome::Opened(opened) => opened,
            other => panic!("expected open, got {other:?}"),
        }
    }

    fn read(&mut self) -> ReadOutcome {
        match self
            .gateway
            .invoke(
                &self.principal,
                BrowserRequest::Read(ReadRequest {
                    handle: self.handle.clone(),
                    meta: RequestMeta::new(),
                }),
            )
            .unwrap()
        {
            ToolOutcome::Text(text) => text,
            other => panic!("expected text, got {other:?}"),
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn runtime_with_sessions(
    sessions: Box<dyn crate::runtime::BrowserSessionPort>,
) -> (
    crate::runtime::BrowserRuntime,
    RecordingAudit,
    Principal,
    std::path::PathBuf,
) {
    let root = std::env::temp_dir().join(format!("sheeps-browser-rt-{}", Ulid::new()));
    let browse = FakeBrowse::new();
    let bot = BotId::from_ulid(Ulid::new());
    let run = RunId::from_ulid(Ulid::new());
    let profile = ProfileBinding::new(
        ProfileId::for_run(run),
        ProfileKind::EphemeralRun,
        Some(bot),
        "ws",
        DataClass::Public,
        false,
        false,
    )
    .unwrap()
    .with_browser("fake-chrome");
    let grant = BrowserGrant::empty()
        .tools(BrowserTool::ALL)
        .max_class(ApprovalClass::A3)
        .allow_origin(Origin::parse("https://example.com").unwrap())
        .allow_profile(profile.id().clone());
    let principal = Principal::new(bot, run, "ws", grant).unwrap();
    let audit = RecordingAudit::default();
    let mut gateway = BrowserGateway::new(
        Box::new(browse),
        Box::new(LocalArtifacts::new(root.clone())),
        Box::new(SequenceHandleGenerator::starting_at(0)),
        Box::new(TestClock::new(1_000)),
        Box::new(audit.clone()),
        ApprovalKey::from_bytes([9_u8; 32]),
    )
    .with_resolver(Box::new(TestResolver));
    gateway.register_profile(profile).unwrap();
    let runtime = crate::runtime::BrowserRuntime::new(gateway, sessions);
    (runtime, audit, principal, root)
}

#[test]
fn orphaned_pending_intents_reconcile_as_unknown() {
    let mut fixture = fixture();
    let intent = AuditEvent {
        call_id: "orphan-1".into(),
        occurred_at: Timestamp::from_millis(1_000),
        tool: BrowserTool::Act,
        class: ApprovalClass::A2,
        decision: AuditDecision::Pending,
        bot_id: fixture.principal.bot_id,
        run_id: fixture.principal.run_id,
        workspace_id: fixture.principal.workspace_id.clone(),
        profile_id: None,
        tab_handle: None,
        origin_digest: None,
        page_digest: None,
        op_hash: None,
        action: None,
        error_code: None,
        bytes_out: 0,
    };
    fixture
        .gateway
        .pending_calls
        .insert(intent.call_id.clone(), intent);
    assert_eq!(fixture.gateway.reconcile_pending_calls(), Ok(1));
    assert!(
        fixture.audit.events().iter().any(|event| {
            event.call_id == "orphan-1" && event.decision == AuditDecision::Unknown
        })
    );
    assert_eq!(fixture.gateway.reconcile_pending_calls(), Ok(0));
}

#[test]
fn durable_pending_intent_reconciles_after_restart() {
    let mut fixture = fixture();
    // A crash after the Pending write but before the terminal event leaves
    // this intent in the durable sink. It is not in the new gateway's memory.
    fixture
        .audit
        .record(AuditEvent {
            call_id: "crash-intent".into(),
            occurred_at: Timestamp::from_millis(1_000),
            tool: BrowserTool::Act,
            class: ApprovalClass::A2,
            decision: AuditDecision::Pending,
            bot_id: fixture.principal.bot_id,
            run_id: fixture.principal.run_id,
            workspace_id: fixture.principal.workspace_id.clone(),
            profile_id: None,
            tab_handle: None,
            origin_digest: None,
            page_digest: None,
            op_hash: None,
            action: None,
            error_code: None,
            bytes_out: 0,
        })
        .unwrap();
    assert_eq!(fixture.gateway.reconcile_durable_pending(), Ok(1));
    assert_eq!(fixture.gateway.reconcile_durable_pending(), Ok(0));
    let events = fixture.audit.events();
    assert!(events.iter().any(|event| {
        event.call_id == "crash-intent" && event.decision == AuditDecision::Unknown
    }));
}

#[test]
fn invoke_typed_refuses_a_call_without_a_session_grant() {
    let (mut runtime, _audit, principal, root) =
        runtime_with_sessions(Box::new(crate::runtime::GrantSessionPort::new(
            std::sync::Arc::new(crate::runtime::MemoryGrantRepository::new()),
        )));
    let outcome = runtime.invoke_typed(
        &principal,
        BrowserRequest::Open(OpenRequest {
            url: "https://example.com".into(),
            read_only: true,
            group: None,
            profile_id: None,
            meta: RequestMeta::new(),
        }),
    );
    assert_eq!(outcome, Err(BrowserError::SessionGrantRequired));
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_parse_denial_is_audited_with_the_named_tool() {
    let (mut runtime, audit, principal, root) = runtime_with_sessions(Box::new(NoSessionGrants));
    let call = ToolCall::new("browser.read", serde_json::json!({}));
    assert_eq!(
        runtime.invoke(&principal, call),
        Err(BrowserError::InvalidRequest("handle"))
    );
    assert!(audit.events().iter().any(|event| {
        event.decision == AuditDecision::Denied
            && event.tool == BrowserTool::Read
            && event.error_code == Some("E_INVALID_REQUEST")
    }));
    let _ = fs::remove_dir_all(root);
}

fn approve(fixture: &mut Fixture, approval: &ApprovalRequest, step_up: bool) -> ApprovalProof {
    fixture
        .gateway
        .record_human_approval(
            fixture.principal.bot_id,
            fixture.principal.run_id,
            approval.op_hash,
            step_up.then_some("test-local-step-up"),
        )
        .unwrap();
    ApprovalProof {
        op_hash: approval.op_hash,
        tab_handle: approval
            .tab_handle
            .clone()
            .unwrap_or_else(|| fixture.handle.clone()),
        page_digest: approval.page_digest,
        policy_version: approval.policy_version,
        grant_version: approval.grant_version,
        expires_at: approval.expires_at,
        approved_by_human: true,
        step_up,
    }
}

fn with_proof(request: BrowserRequest, proof: ApprovalProof) -> BrowserRequest {
    let mut request = request;
    match &mut request {
        BrowserRequest::Act(act) => act.meta = RequestMeta::new().with_approval(proof),
        BrowserRequest::Upload(upload) => upload.meta = RequestMeta::new().with_approval(proof),
        BrowserRequest::ProfileBind(bind) => bind.meta = RequestMeta::new().with_approval(proof),
        BrowserRequest::Open(open) => open.meta = RequestMeta::new().with_approval(proof),
        BrowserRequest::Record(record) => record.meta = RequestMeta::new().with_approval(proof),
        BrowserRequest::Read(read) => read.meta = RequestMeta::new().with_approval(proof),
        BrowserRequest::Find(find) => find.meta = RequestMeta::new().with_approval(proof),
        BrowserRequest::Screenshot(shot) => shot.meta = RequestMeta::new().with_approval(proof),
        BrowserRequest::Wait(wait) => wait.meta = RequestMeta::new().with_approval(proof),
        BrowserRequest::Scroll(scroll) => scroll.meta = RequestMeta::new().with_approval(proof),
        BrowserRequest::Hover(hover) => hover.meta = RequestMeta::new().with_approval(proof),
        BrowserRequest::CaptureNetwork(capture) => {
            capture.meta = RequestMeta::new().with_approval(proof);
        }
        _ => panic!("tool does not take an approval in tests"),
    }
    request
}

fn act_request(fixture: &Fixture, digest: ContentHash) -> BrowserRequest {
    BrowserRequest::Act(ActRequest {
        handle: fixture.handle.clone(),
        action: ActAction::Click,
        reference: "e42".into(),
        role: Some("button".into()),
        name: Some("Send".into()),
        value: None,
        key: None,
        page_digest: digest,
        meta: RequestMeta::new(),
    })
}

fn upload_request(fixture: &Fixture, artifact: &str) -> BrowserRequest {
    BrowserRequest::Upload(UploadRequest {
        handle: fixture.handle.clone(),
        reference: "input".into(),
        artifact_id: artifact.into(),
        meta: RequestMeta::new(),
    })
}

fn read_request(fixture: &Fixture) -> BrowserRequest {
    BrowserRequest::Read(ReadRequest {
        handle: fixture.handle.clone(),
        meta: RequestMeta::new(),
    })
}

fn commit_artifact(fixture: &Fixture, id: &str, bytes: &[u8], class: DataClass) {
    let mut store = LocalArtifacts::new(fixture.root.clone());
    let bot = fixture.principal.bot_id;
    let run = fixture.principal.run_id;
    let path = store.stage_path(bot, run, id, "png").unwrap();
    fs::write(&path, bytes).unwrap();
    store.commit(bot, run, id, &path, 1_024, class).unwrap();
}

fn stored_content(fixture: &Fixture, id: &str) -> std::path::PathBuf {
    fixture
        .root
        .join("store")
        .join(fixture.principal.bot_id.to_string())
        .join(fixture.principal.run_id.to_string())
        .join(id)
        .join("content")
}
