//! M4–M6 and cross-cutting hook unit & integration tests.

use std::fs;
use std::process::Command;
use std::sync::{Arc, Mutex};

use sheeps_core::chat::{
    AckEvidence, AckKind, AdapterError, AdapterErrorClass, AdapterHealth, AdapterObservation,
    ChatAdapter, DeliveryEnvelope, DeliveryReceipt, EnsureTerminalRequest, Manifest, SessionState,
    TerminalBinding, TurnOutcome, TurnState,
};
use sheeps_core::ids::MemoryId;
use sheeps_core::memory::{
    Confidence, MemoryActor, MemoryKind, MemoryOrigin, MemoryScope, MemoryStatus,
    MemoryWriteContext, NewMemory, Trust, Verification, WorkspaceId,
};
use sheeps_core::model::HumanId;
use sheeps_core::secret::SecretValue;
use sheeps_core::time::Timestamp;
use sheeps_store::Store;
use sheeps_store::chat_model::ChatArtifactKind;
use tempfile::TempDir;
use ulid::Ulid;

use super::{
    ChatCoordinator, ChatOptions, DiffScope, ExportFormat, FROZEN_CORE_TOKEN_BUDGET, SubmitResult,
};
use crate::chat::keys::Mode;
use crate::chat::tui::App;
use crate::chat::view::{help_lines_from_palette, palette_action, palette_for};

#[derive(Debug, Default)]
struct MockState {
    core_id: String,
    ready: bool,
    tail_text: String,
    spawned: u32,
}

struct MockAdapter {
    state: Arc<Mutex<MockState>>,
    manifest: Manifest,
}

impl MockAdapter {
    fn new(core_id: &str, manifest: Manifest) -> (Self, Arc<Mutex<MockState>>) {
        let state = Arc::new(Mutex::new(MockState {
            core_id: core_id.to_owned(),
            ready: true,
            tail_text: "ok line\n".to_owned(),
            spawned: 0,
        }));
        (
            Self {
                state: Arc::clone(&state),
                manifest,
            },
            state,
        )
    }
}

impl ChatAdapter for MockAdapter {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn health(&mut self) -> AdapterHealth {
        let state = self.state.lock().unwrap();
        if state.ready {
            AdapterHealth::Ready {
                core_id: state.core_id.clone(),
            }
        } else {
            AdapterHealth::Unavailable {
                class: AdapterErrorClass::Transport,
                message: "mock down".into(),
            }
        }
    }

    fn ensure_terminal(
        &mut self,
        request: EnsureTerminalRequest,
    ) -> Result<TerminalBinding, AdapterError> {
        let mut state = self.state.lock().unwrap();
        state.spawned += 1;
        TerminalBinding::new(
            &state.core_id,
            None,
            format!("term-{}", state.spawned),
            request.generation.max(1),
        )
    }

    fn send(&mut self, _binding: &TerminalBinding, envelope: &DeliveryEnvelope) -> DeliveryReceipt {
        DeliveryReceipt::Accepted {
            evidence: AckEvidence {
                kind: AckKind::TurnStarted,
                source: "mock".into(),
                observed: "accepted".into(),
                nonce: Some(envelope.nonce.clone()),
                observed_at: Timestamp::from_millis(1_000),
            },
        }
    }

    fn observe(&mut self, _binding: &TerminalBinding, _nonce: &str) -> AdapterObservation {
        AdapterObservation::State(TurnState::Running)
    }

    fn read_tail(
        &mut self,
        _binding: &TerminalBinding,
        _lines: u64,
    ) -> Result<String, AdapterError> {
        Ok(self.state.lock().unwrap().tail_text.clone())
    }

    fn interrupt(&mut self, _binding: &TerminalBinding) -> Result<(), AdapterError> {
        Ok(())
    }
}

fn test_options(cwd: std::path::PathBuf, bot: &str) -> ChatOptions {
    ChatOptions {
        bot: bot.to_owned(),
        role: "implementer".to_owned(),
        cwd,
        command: vec!["opencode".to_owned()],
        flock_id: "flock-test".to_owned(),
        adapter_id: "opencode".to_owned(),
        session: None,
        plain: true,
        action_policy: None,
    }
}

fn init_git_repo(dir: &std::path::Path) {
    let run = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run(&["init"]);
    run(&["config", "user.email", "test@example.com"]);
    run(&["config", "user.name", "Test"]);
    fs::write(dir.join("hello.txt"), "v1\n").unwrap();
    fs::write(dir.join("old.txt"), "rename me\n").unwrap();
    run(&["add", "."]);
    run(&["commit", "-m", "initial"]);
}

#[test]
fn m4_git_diff_handles_renames_and_binary_files_and_persists_artifact() {
    let dir = TempDir::new().unwrap();
    init_git_repo(dir.path());
    Command::new("git")
        .arg("-C")
        .arg(dir.path())
        .args(["mv", "old.txt", "new.txt"])
        .status()
        .unwrap();
    fs::write(dir.path().join("hello.txt"), "v2\n").unwrap();
    fs::write(dir.path().join("blob.bin"), [0_u8, 159, 146, 150, 0, 1, 2]).unwrap();
    Command::new("git")
        .arg("-C")
        .arg(dir.path())
        .args(["add", "blob.bin"])
        .status()
        .unwrap();

    let store_dir = TempDir::new().unwrap();
    let store = Store::open(store_dir.path().join("sheeps.db")).unwrap();
    let (adapter, _) = MockAdapter::new("core-1", Manifest::minimal("opencode"));
    let mut coord = ChatCoordinator::open(
        test_options(dir.path().to_path_buf(), "bot-a"),
        Box::new(adapter),
        store,
    )
    .unwrap();

    let art = coord.capture_diff(DiffScope::Working).unwrap();
    assert_eq!(art.kind, ChatArtifactKind::DiffWorking);
    let files = art.metadata["files"].as_array().unwrap();
    assert!(
        files
            .iter()
            .any(|f| f["status"] == "renamed" && f["path"] == "new.txt")
    );
    assert!(
        files
            .iter()
            .any(|f| f["path"] == "blob.bin" && f["binary"] == true)
    );
    assert!(art.content.contains("new.txt"));
}

#[test]
fn m4_write_scope_and_cross_session_conflict_warning() {
    let dir = TempDir::new().unwrap();
    let store = Store::open(dir.path().join("sheeps.db")).unwrap();
    let (adapter, _) = MockAdapter::new("core-1", Manifest::minimal("opencode"));
    let mut coord = ChatCoordinator::open(
        test_options(dir.path().to_path_buf(), "bot-a"),
        Box::new(adapter),
        store,
    )
    .unwrap();
    let s1 = coord.session();
    coord.set_write_scope(vec!["src/a.rs".to_owned()]);
    let _s2 = coord.create_session(Some("bot-b"), None).unwrap();
    coord.set_write_scope(vec!["src/b.rs".to_owned()]);
    coord
        .record_session_writes(&["src/b.rs".to_owned()])
        .unwrap();

    coord.switch_session(s1).unwrap();
    let warnings = coord
        .record_session_writes(&["src/b.rs".to_owned()])
        .unwrap();
    assert!(warnings.iter().any(|w| w.contains("out-of-scope write")));
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("cross-session write conflict"))
    );
}

#[test]
fn m4_log_redacts_secrets_and_caps_size_and_export_is_atomic_and_redacted() {
    let dir = TempDir::new().unwrap();
    let store = Store::open(dir.path().join("sheeps.db")).unwrap();
    let (adapter, mock_state) = MockAdapter::new("core-1", Manifest::minimal("opencode"));
    {
        let mut st = mock_state.lock().unwrap();
        let big = "x".repeat(150 * 1024);
        st.tail_text = format!("Bearer sk-live-secret-99999999\n{big}\n");
    }
    let mut coord = ChatCoordinator::open(
        test_options(dir.path().to_path_buf(), "bot-a"),
        Box::new(adapter),
        store,
    )
    .unwrap();
    let secret = SecretValue::new("my-super-secret-token");
    assert!(matches!(
        coord.submit("hello my-super-secret-token", false).unwrap(),
        SubmitResult::Dispatched
    ));

    let log_art = coord
        .capture_log(200, std::slice::from_ref(&secret))
        .unwrap();
    assert!(!log_art.content.contains("sk-live-secret-99999999"));
    assert!(log_art.content.contains("[REDACTED]"));
    assert!(log_art.content.contains("[log truncated to"));

    let checks_art = coord
        .attach_checks("cargo test", "all 10 passed", true, None, &[])
        .unwrap();
    assert_eq!(checks_art.kind, ChatArtifactKind::Checks);
    assert_eq!(coord.open_artifact("checks").unwrap().id, checks_art.id);
    assert!(coord.open_artifact("review").is_err());

    let export = coord
        .export_session(ExportFormat::Both, None, &[secret])
        .unwrap();
    let md = fs::read_to_string(export.markdown_path.unwrap()).unwrap();
    let js = fs::read_to_string(export.json_path.unwrap()).unwrap();
    assert!(!md.contains("my-super-secret-token"));
    assert!(!js.contains("my-super-secret-token"));
    assert!(md.contains("[REDACTED]"));
    assert!(js.contains("[REDACTED]"));
}

#[test]
fn m4_composer_attachments_enforce_workspace_fence_and_attach_parts() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("notes.md"), "# hello").unwrap();
    let store = Store::open(dir.path().join("sheeps.db")).unwrap();
    let (adapter, _) = MockAdapter::new("core-1", Manifest::minimal("opencode"));
    let mut coord = ChatCoordinator::open(
        test_options(dir.path().to_path_buf(), "bot-a"),
        Box::new(adapter),
        store,
    )
    .unwrap();

    assert!(coord.attach_file("../etc/passwd").is_err());
    let att = coord.attach_file("notes.md").unwrap();
    assert_eq!(att.media_type, "text/markdown");
    assert!(coord.pending_attachments_json().is_some());

    assert!(matches!(
        coord.submit("review attached", false).unwrap(),
        SubmitResult::Dispatched
    ));
    assert!(coord.pending_attachments().is_empty());
    let page = coord.timeline(0, 20).unwrap();
    assert!(page.messages.iter().any(|m| {
        m.parts
            .iter()
            .any(|p| matches!(p.part, sheeps_core::chat::Part::Artifact(_)))
    }));
}

#[test]
fn m5_palette_and_help_registry_snapshot_have_zero_orphans() {
    let entries = palette_for(true, SessionState::Disconnected, true, true);
    assert!(entries.iter().any(|e| e.id == "approve-turn"));
    assert!(entries.iter().any(|e| e.id == "quiet"));
    for entry in &entries {
        assert!(
            palette_action(entry.id).is_some(),
            "palette entry '{}' has no ComposerAction",
            entry.id
        );
    }
    let help = help_lines_from_palette(&entries).join("\n");
    for entry in &entries {
        assert!(help.contains(entry.title), "help missing '{}'", entry.title);
        assert!(
            help.contains(entry.shortcut),
            "help missing '{}'",
            entry.shortcut
        );
    }
}

#[test]
fn m5_queue_actions_safe_quit_notifications_and_capability_metrics() {
    let dir = TempDir::new().unwrap();
    let store = Store::open(dir.path().join("sheeps.db")).unwrap();
    let mut manifest = Manifest::minimal("opencode");
    manifest.capabilities.tokens = true;
    manifest.capabilities.cost = true;
    manifest.capabilities.context = true;
    let (adapter, _) = MockAdapter::new("core-1", manifest);
    let mut coord = ChatCoordinator::open(
        test_options(dir.path().to_path_buf(), "bot-a"),
        Box::new(adapter),
        store,
    )
    .unwrap();

    coord.record_metrics(Some(1234), Some(0.045), Some(800), Some(4096));
    let snap = coord.snapshot().unwrap();
    assert!(snap.active.limited_adapter);
    assert!(snap.active.ungated);
    assert_eq!(snap.active.tokens.display(), "1234");
    assert_eq!(snap.active.cost.display(), "$0.0450");
    assert_eq!(snap.active.context.display(), "800/4096");

    assert!(matches!(
        coord.submit("first", false).unwrap(),
        SubmitResult::Dispatched
    ));
    assert!(coord.can_quit_safely().unwrap().is_some());
    assert!(matches!(
        coord.submit("second", true).unwrap(),
        SubmitResult::Queued
    ));
    let second_seq = coord
        .snapshot()
        .unwrap()
        .active
        .queue
        .iter()
        .find(|row| row.preview.contains("second"))
        .expect("queued item for 'second'")
        .seq;
    coord.cancel_queue_item(second_seq).unwrap();

    let mut app = App::new(coord, true);
    app.handle_key(crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::Char('q'),
        crossterm::event::KeyModifiers::CONTROL,
    ));
    assert_eq!(app.mode, Mode::QuitConfirm);
    assert!(!app.quit);
}

#[test]
fn m6_core_id_change_invalidates_bindings_and_100_event_timeline_batch() {
    let dir = TempDir::new().unwrap();
    let store = Store::open(dir.path().join("sheeps.db")).unwrap();
    let (adapter, mock_state) = MockAdapter::new("core-1", Manifest::minimal("opencode"));
    let mut coord = ChatCoordinator::open(
        test_options(dir.path().to_path_buf(), "bot-a"),
        Box::new(adapter),
        store,
    )
    .unwrap();
    assert!(matches!(
        coord.submit("hello", false).unwrap(),
        SubmitResult::Dispatched
    ));

    mock_state.lock().unwrap().core_id = "core-2".to_owned();
    coord.refresh_health();
    assert_eq!(coord.core_id(), Some("core-2"));
    let snap = coord.snapshot().unwrap();
    assert_ne!(snap.active.state, SessionState::Working);

    // 100-event timeline batch apply
    for i in 0..100 {
        coord.record_sheep_reply(&format!("msg {i}"), None).unwrap();
    }
    let page = coord.timeline(0, 100).unwrap();
    assert_eq!(page.messages.len(), 100);
}

#[test]
fn cross_cutting_traffic_episode_and_frozen_core_memory() {
    let dir = TempDir::new().unwrap();
    let mut store = Store::open(dir.path().join("sheeps.db")).unwrap();
    let ws = WorkspaceId::new("ws-test").unwrap();
    let actor = MemoryActor::Human(HumanId::new("user-1").unwrap());
    let ctx = MemoryWriteContext::new(actor, "v1", None).unwrap();
    store
        .create_memory(
            NewMemory {
                id: MemoryId::from_ulid(Ulid::new()),
                scope: MemoryScope::Workspace {
                    workspace: ws.clone(),
                },
                kind: MemoryKind::Fact,
                subject: "build_tool".to_owned(),
                body: "always use uv and bun".to_owned(),
                tags: Vec::new(),
                status: MemoryStatus::Active,
                trust: Trust::Trusted,
                confidence: Confidence::new(100).unwrap(),
                verification: Verification::Verified,
                origin: MemoryOrigin::Human(HumanId::new("user-1").unwrap()),
                run_id: None,
                episode_id: None,
                observed_at: Timestamp::from_millis(1_000),
                stale_after: None,
                expires_at: None,
                supersedes_id: None,
                pinned: true,
                locked: false,
                now: Timestamp::from_millis(1_000),
            },
            ctx,
        )
        .unwrap();

    let (adapter, _) = MockAdapter::new("core-1", Manifest::minimal("opencode"));
    let mut coord = ChatCoordinator::open(
        test_options(dir.path().to_path_buf(), "bot-a"),
        Box::new(adapter),
        store,
    )
    .unwrap();
    coord.record_sheep_reply("done", None).unwrap();
    coord
        .record_sheep_to_sheep("bot-a", "bot-b", "handoff", None)
        .unwrap();

    let ep_id = coord
        .record_and_seal_turn_episode(
            sheeps_core::chat::TurnId::from_ulid(Ulid::new()),
            TurnOutcome::Succeeded,
            "implement m4-m6",
            vec!["use store repos".to_owned()],
            Vec::new(),
        )
        .unwrap();
    assert!(!ep_id.to_string().is_empty());

    let frozen = coord
        .build_frozen_core_memory(ws, FROZEN_CORE_TOKEN_BUDGET)
        .unwrap();
    assert!(frozen.contains("always use uv and bun"));
    assert!(frozen.len() <= FROZEN_CORE_TOKEN_BUDGET * 4);
}
