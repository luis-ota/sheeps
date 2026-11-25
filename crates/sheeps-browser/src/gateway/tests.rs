//! Offline gateway tests with the in-memory Browse double.

use std::fs;
use std::sync::{Arc, Mutex};

use sheeps_core::hash::ContentHash;
use sheeps_core::ids::{BotId, RunId};
use ulid::Ulid;

use super::*;
use crate::adapter::fake::FakeBrowse;
use crate::adapter::{ActAction, HandoffOutcome, ScreenshotFormat};
use crate::artifact::LocalArtifacts;
use crate::authorization::{ApprovalProof, BrowserGrant, Principal};
use crate::class::{ApprovalClass, BrowserTool};
use crate::origin::Origin;
use crate::profile::{DataClass, ProfileBinding, ProfileId, ProfileKind};
use crate::protocol::*;
use crate::session::{SequenceHandleGenerator, TabHandle};

#[derive(Clone, Default)]
struct RecordingAudit(Arc<Mutex<Vec<AuditEvent>>>);

impl AuditSink for RecordingAudit {
    fn record(&mut self, event: AuditEvent) {
        self.0
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .push(event);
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
    );
    let bot = BotId::from_ulid(Ulid::new());
    let run = RunId::from_ulid(Ulid::new());
    let profile = ProfileBinding::new(
        ProfileId::for_run(run),
        ProfileKind::EphemeralRun,
        Some(bot),
        "ws",
        class,
        false,
        false,
    )
    .unwrap();
    gateway.register_profile(profile.clone()).unwrap();
    let grant = configure(
        BrowserGrant::empty()
            .tools(BrowserTool::ALL)
            .max_class(ApprovalClass::A3)
            .allow_origin(Origin::parse("https://example.com").unwrap())
            .allow_profile(profile.id.clone())
            .provider_clearance(clearance),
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
    let text = fixture.read();
    assert!(text.text.contains("example.com"));
    assert_eq!(text.provenance.trust, crate::text::Trust::Untrusted);
    assert!(fixture.browse.calls().contains(&"read_text".to_owned()));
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
}

#[test]
fn upload_without_a_stored_artifact_is_refused() {
    let mut fixture = fixture();
    assert_eq!(
        fixture.gateway.invoke(
            &fixture.principal,
            BrowserRequest::Upload(UploadRequest {
                handle: fixture.handle.clone(),
                reference: "input".into(),
                artifact_id: "missing".into(),
                meta: RequestMeta::new(),
            })
        ),
        Err(BrowserError::ArtifactDenied("missing"))
    );
}

#[test]
fn restricted_read_requires_clearance() {
    let mut fixture = fixture_profile(DataClass::Restricted, DataClass::Public, |grant| grant);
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
}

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
fn handoff_timeout_is_unknown_not_success() {
    let mut fixture = fixture();
    fixture.browse.set_handoff(HandoffOutcome::TimedOut);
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
        Err(BrowserError::HandoffTimeout)
    );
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
    grant.profiles.insert(binding.id.clone());
    fixture.principal.grant = grant;
    let request = || {
        BrowserRequest::ProfileBind(ProfileBindRequest {
            profile: binding.clone(),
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
