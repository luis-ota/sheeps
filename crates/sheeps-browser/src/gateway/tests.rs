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

struct TestStepUp;

impl StepUpVerifier for TestStepUp {
    fn verify(
        &mut self,
        _human: &str,
        _bot: BotId,
        _run: RunId,
        assertion: &str,
        _now: sheeps_core::time::Timestamp,
    ) -> BrowserResult<()> {
        if assertion == "test-local-step-up" {
            Ok(())
        } else {
            Err(BrowserError::ApprovalMismatch)
        }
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
    .with_step_up_verifier(Box::new(TestStepUp));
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
    let run = fixture.principal.run_id;
    let path = store.stage_path(run, id, "png").unwrap();
    fs::write(&path, bytes).unwrap();
    store.commit(run, id, &path, 1_024, class).unwrap();
}

fn stored_content(fixture: &Fixture, id: &str) -> std::path::PathBuf {
    fixture
        .root
        .join("store")
        .join(fixture.principal.run_id.to_string())
        .join(id)
        .join("content")
}
