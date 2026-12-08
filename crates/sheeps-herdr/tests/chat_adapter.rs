//! Chat adapter contract against a fake Herdr port.
//!
//! The adapter never invents a delivery: `started: None` is ambiguous, `idle`
//! is unknown and exit zero is not success.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use sheeps_core::chat::{
    AckKind, AdapterHealth, AdapterObservation, ChatAdapter, DeliveryEnvelope, DeliveryReceipt,
    EnsureTerminalRequest, QueueItemId, SessionId, TerminalBinding, TurnId, TurnState,
};
use sheeps_core::ids::BotId;
use sheeps_herdr::chat::{ChatAdapterConfig, HerdrChatAdapter};
use sheeps_herdr::model::{
    BOT_LABEL, ProgramStatus, RunOwnership, SendOutcome, TerminalRead, TerminalRecord, TerminalRef,
    TerminalSnapshot, TerminalState, TerminalStatus,
};
use sheeps_herdr::{HerdrError, HerdrPort};
use ulid::Ulid;

#[derive(Debug, Default)]
struct FakeState {
    spawned: usize,
    /// A terminal exists in the fake, with `labels` as its labels.
    live: bool,
    labels: BTreeMap<String, String>,
    sent: Vec<String>,
    started: Option<bool>,
    status: Option<TerminalStatus>,
    exited: Option<i32>,
    finished: bool,
    fail_spawn: bool,
    lost: bool,
    get_error: Option<HerdrError>,
    turn: u64,
}

#[derive(Debug, Default)]
struct FakePort {
    state: Mutex<FakeState>,
}

impl FakePort {
    fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn record(&self) -> TerminalRecord {
        let state = self.state.lock().unwrap();
        let turn = state.turn;
        let terminal_state = if state.finished || state.exited.is_some() {
            TerminalState::Finished
        } else {
            TerminalState::Live
        };
        TerminalRecord {
            terminal: TerminalRef::local("core-1", "t1"),
            state: terminal_state,
            state_word: if terminal_state == TerminalState::Live {
                "live".into()
            } else {
                "finished".into()
            },
            status: state.status.map(|status| ProgramStatus {
                state: status,
                word: status.as_word().unwrap_or("unknown").to_owned(),
                kind: None,
                msg: None,
                app: Some("fake".into()),
                progress: None,
                title: None,
            }),
            records: BTreeMap::new(),
            reported: state.status.is_some(),
            turn,
            parent: None,
            labels: state.labels.clone(),
            name: None,
            title: "fake".into(),
            reason: None,
            exit_code: state.exited,
            signal: None,
            pid: Some(1),
            foreground: None,
            keep: false,
            cols: 120,
            rows: 40,
            created_ms: 1,
            finished_ms: (state.finished || state.exited.is_some()).then_some(2),
            status_ms: Some(2),
            screen: "exact".into(),
            argv: vec!["fake".into()],
            cwd: "/repo".into(),
        }
    }
}

#[async_trait]
impl HerdrPort for FakePort {
    async fn connect(&self) -> Result<sheeps_herdr::HerdrCapabilities, HerdrError> {
        Err(HerdrError::Unavailable("no capabilities in fake".into()))
    }

    async fn spawn(&self, request: sheeps_herdr::SpawnRequest) -> Result<TerminalRef, HerdrError> {
        let mut state = self.state.lock().unwrap();
        if state.fail_spawn {
            return Err(HerdrError::SpawnFailed("fake".into()));
        }
        state.spawned += 1;
        state.live = true;
        state.labels = request.labels;
        Ok(TerminalRef::local("core-1", "t1"))
    }

    async fn get(&self, terminal: &TerminalRef) -> Result<TerminalRecord, HerdrError> {
        let state = self.state.lock().unwrap();
        if let Some(err) = state.get_error.clone() {
            return Err(err);
        }
        if state.lost {
            return Err(HerdrError::UnknownTerminal(terminal.clone()));
        }
        drop(state);
        Ok(self.record())
    }

    async fn list(
        &self,
        _filter: sheeps_herdr::TerminalFilter,
    ) -> Result<TerminalSnapshot, HerdrError> {
        let live = self.state.lock().unwrap().live;
        let terminals = if live {
            vec![self.record()]
        } else {
            Vec::new()
        };
        Ok(TerminalSnapshot {
            terminals,
            hidden_finished: 0,
            machines: Vec::new(),
        })
    }

    async fn send(&self, request: sheeps_herdr::SendRequest) -> Result<SendOutcome, HerdrError> {
        let mut state = self.state.lock().unwrap();
        state.sent.push(request.text);
        Ok(SendOutcome {
            turn: state.turn,
            status: Some("working".into()),
            started: state.started,
        })
    }

    async fn read(&self, _request: sheeps_herdr::ReadRequest) -> Result<TerminalRead, HerdrError> {
        Ok(TerminalRead {
            text: "captured output".into(),
            complete: true,
            how: "screen".into(),
            why: None,
        })
    }

    async fn wait(
        &self,
        _request: sheeps_herdr::WaitRequest,
    ) -> Result<sheeps_herdr::WaitOutcome, HerdrError> {
        unimplemented!("chat adapter does not wait")
    }

    async fn set_labels(
        &self,
        _terminal: &TerminalRef,
        patch: sheeps_herdr::LabelPatch,
    ) -> Result<TerminalRecord, HerdrError> {
        let mut state = self.state.lock().unwrap();
        patch.apply(&mut state.labels);
        drop(state);
        Ok(self.record())
    }

    async fn set_keep(
        &self,
        _terminal: &TerminalRef,
        _keep: bool,
    ) -> Result<TerminalRecord, HerdrError> {
        unimplemented!()
    }

    async fn interrupt(
        &self,
        _terminal: &TerminalRef,
        _timeout: Duration,
    ) -> Result<sheeps_herdr::InterruptOutcome, HerdrError> {
        unimplemented!()
    }

    async fn kill(&self, _terminal: &TerminalRef) -> Result<TerminalRecord, HerdrError> {
        unimplemented!()
    }

    async fn cancel_tree(
        &self,
        _root: &TerminalRef,
        _policy: sheeps_herdr::CancelPolicy,
    ) -> Result<sheeps_herdr::CancelOutcome, HerdrError> {
        unimplemented!()
    }

    async fn subscribe(
        &self,
        _filter: sheeps_herdr::EventFilter,
    ) -> Result<sheeps_herdr::EventSubscription, HerdrError> {
        unimplemented!()
    }

    fn attach_plan(
        &self,
        _terminal: &TerminalRef,
        _mode: sheeps_herdr::AttachMode,
    ) -> Result<sheeps_herdr::AttachPlan, HerdrError> {
        unimplemented!()
    }
}

fn adapter(port: Arc<FakePort>) -> HerdrChatAdapter {
    HerdrChatAdapter::new(port, ChatAdapterConfig::opaque("test-flock", "fake")).unwrap()
}

fn request() -> EnsureTerminalRequest {
    EnsureTerminalRequest {
        session_id: SessionId::from_ulid(Ulid::new()),
        bot_id: "mimosa".into(),
        sheep_bot_id: None,
        flock_id: "test-flock".into(),
        generation: 1,
        argv: vec!["fake".into()],
        cwd: "/repo".into(),
    }
}

fn envelope() -> DeliveryEnvelope {
    DeliveryEnvelope {
        queue_item_id: QueueItemId::from_ulid(Ulid::new()),
        nonce: "n_test".into(),
        text: "run the tests".into(),
        turn_id: TurnId::from_ulid(Ulid::new()),
        session_id: SessionId::from_ulid(Ulid::new()),
    }
}

#[test]
fn confirmed_delivery_uses_send_nonce() {
    let port = FakePort::new();
    let mut adapter = adapter(port.clone());
    port.state.lock().unwrap().started = Some(true);
    let binding = adapter.ensure_terminal(request()).unwrap();
    let receipt = adapter.send(&binding, &envelope());
    match receipt {
        DeliveryReceipt::Accepted { evidence } => {
            assert_eq!(evidence.nonce.as_deref(), Some("n_test"));
            assert_eq!(evidence.kind, AckKind::TurnStarted);
            assert_eq!(evidence.source, "hc.terminal.send");
        }
        other => panic!("expected accepted, got {other:?}"),
    }
    assert_eq!(port.state.lock().unwrap().sent[0], "run the tests");
}

#[test]
fn started_none_is_ambiguous_never_delivered() {
    let port = FakePort::new();
    let mut adapter = adapter(port.clone());
    let binding = adapter.ensure_terminal(request()).unwrap();
    assert!(matches!(
        adapter.send(&binding, &envelope()),
        DeliveryReceipt::Ambiguous { .. }
    ));
    port.state.lock().unwrap().status = Some(TerminalStatus::Done);
    assert_eq!(
        adapter.observe(&binding, "n_test"),
        AdapterObservation::State(TurnState::Unknown),
        "ambiguous delivery must not be recorded in sent"
    );
}

#[test]
fn observation_does_not_invent_completion() {
    let port = FakePort::new();
    let mut adapter = adapter(port.clone());
    port.state.lock().unwrap().started = Some(true);
    let binding = adapter.ensure_terminal(request()).unwrap();
    let _ = adapter.send(&binding, &envelope());
    port.state.lock().unwrap().status = Some(TerminalStatus::Working);
    assert_eq!(
        adapter.observe(&binding, "n_test"),
        AdapterObservation::State(TurnState::Running)
    );
    port.state.lock().unwrap().status = Some(TerminalStatus::Done);
    assert_eq!(
        adapter.observe(&binding, "n_test"),
        AdapterObservation::State(TurnState::Succeeded)
    );
    port.state.lock().unwrap().status = Some(TerminalStatus::Idle);
    assert_eq!(
        adapter.observe(&binding, "n_test"),
        AdapterObservation::State(TurnState::Unknown)
    );
    port.state.lock().unwrap().status = Some(TerminalStatus::Blocked);
    assert_eq!(
        adapter.observe(&binding, "n_test"),
        AdapterObservation::State(TurnState::WaitingHuman)
    );
    port.state.lock().unwrap().status = Some(TerminalStatus::Error);
    assert_eq!(
        adapter.observe(&binding, "n_test"),
        AdapterObservation::State(TurnState::Failed)
    );
}

#[test]
fn observation_requires_the_sent_nonce_and_turn() {
    let port = FakePort::new();
    let mut adapter = adapter(port.clone());
    let binding = adapter.ensure_terminal(request()).unwrap();
    port.state.lock().unwrap().status = Some(TerminalStatus::Done);
    assert_eq!(
        adapter.observe(&binding, "never_sent"),
        AdapterObservation::State(TurnState::Unknown),
        "an observation without an accepted delivery proves nothing"
    );
    port.state.lock().unwrap().started = Some(true);
    let _ = adapter.send(&binding, &envelope());
    assert_eq!(
        adapter.observe(&binding, "n_test"),
        AdapterObservation::State(TurnState::Succeeded)
    );
    port.state.lock().unwrap().turn = 7;
    assert_eq!(
        adapter.observe(&binding, "n_test"),
        AdapterObservation::State(TurnState::Unknown),
        "a later turn invalidates the correlation"
    );
}

#[test]
fn exit_zero_is_not_success() {
    let port = FakePort::new();
    let mut adapter = adapter(port.clone());
    port.state.lock().unwrap().started = Some(true);
    let binding = adapter.ensure_terminal(request()).unwrap();
    let _ = adapter.send(&binding, &envelope());
    {
        let mut state = port.state.lock().unwrap();
        state.exited = Some(0);
        state.status = None;
    }
    assert_eq!(
        adapter.observe(&binding, "n_test"),
        AdapterObservation::Exited { code: Some(0) },
        "an exit code is evidence, never a verdict"
    );
}

#[test]
fn exit_without_a_code_is_still_an_exit() {
    let port = FakePort::new();
    let mut adapter = adapter(port.clone());
    port.state.lock().unwrap().started = Some(true);
    let binding = adapter.ensure_terminal(request()).unwrap();
    let _ = adapter.send(&binding, &envelope());
    {
        let mut state = port.state.lock().unwrap();
        state.finished = true;
        state.exited = None;
        state.status = None;
    }
    assert_eq!(
        adapter.observe(&binding, "n_test"),
        AdapterObservation::Exited { code: None }
    );
}

#[test]
fn a_missing_terminal_is_a_lost_observation() {
    let port = FakePort::new();
    let mut adapter = adapter(port.clone());
    port.state.lock().unwrap().started = Some(true);
    let binding = adapter.ensure_terminal(request()).unwrap();
    let _ = adapter.send(&binding, &envelope());
    port.state.lock().unwrap().lost = true;
    assert_eq!(
        adapter.observe(&binding, "n_test"),
        AdapterObservation::Lost
    );
}

#[test]
fn transient_get_errors_do_not_report_lost() {
    let port = FakePort::new();
    let mut adapter = adapter(port.clone());
    port.state.lock().unwrap().started = Some(true);
    let binding = adapter.ensure_terminal(request()).unwrap();
    let _ = adapter.send(&binding, &envelope());

    port.state.lock().unwrap().get_error = Some(HerdrError::Timeout {
        method: "terminal.get".into(),
        request_id: 1,
    });
    assert_eq!(
        adapter.observe(&binding, "n_test"),
        AdapterObservation::State(TurnState::Unknown)
    );

    port.state.lock().unwrap().get_error = Some(HerdrError::Transport("eof".into()));
    assert_eq!(
        adapter.observe(&binding, "n_test"),
        AdapterObservation::State(TurnState::Unknown)
    );
}

#[test]
fn opaque_manifest_declares_limits() {
    let port = FakePort::new();
    let adapter = adapter(port);
    let manifest = adapter.manifest();
    assert_eq!(manifest.schema_version, 1);
    assert_eq!(manifest.adapter_id, "fake");
    assert!(!manifest.capabilities.tokens);
    assert!(!manifest.capabilities.cost);
    assert!(!manifest.capabilities.steer);
    assert_eq!(
        manifest.capabilities.turn_end,
        sheeps_core::chat::TurnEndMode::Status
    );
}

#[test]
fn terminal_failure_is_explicit() {
    let port = FakePort::new();
    port.state.lock().unwrap().fail_spawn = true;
    let mut adapter = adapter(port);
    let error = adapter.ensure_terminal(request()).unwrap_err();
    assert!(matches!(
        error.class,
        sheeps_core::chat::AdapterErrorClass::Adapter
    ));
}

#[test]
fn binding_preserves_generation() {
    let port = FakePort::new();
    let mut adapter = adapter(port.clone());
    let binding: TerminalBinding = adapter.ensure_terminal(request()).unwrap();
    assert_eq!(binding.generation, 1);
    assert_eq!(binding.terminal_id, "t1");
    assert_eq!(binding.core_id, "core-1");
    assert_eq!(port.state.lock().unwrap().spawned, 1);
}

#[test]
fn chat_terminal_carries_sheep_identity_but_is_never_a_run() {
    let port = FakePort::new();
    let mut adapter = adapter(port.clone());
    let sheep = BotId::from_ulid(Ulid::new());
    let mut request = request();
    request.sheep_bot_id = Some(sheep);
    adapter.ensure_terminal(request).unwrap();

    let labels = port.state.lock().unwrap().labels.clone();
    assert_eq!(labels.get(BOT_LABEL), Some(&sheep.to_string()));
    assert_eq!(labels.get("sheeps.bot").map(String::as_str), Some("mimosa"));
    assert!(
        RunOwnership::from_labels(&labels).unwrap().is_none(),
        "a partial label set must never read as run ownership"
    );
}

#[test]
fn chat_terminal_without_identity_has_no_bot_label() {
    let port = FakePort::new();
    let mut adapter = adapter(port.clone());
    adapter.ensure_terminal(request()).unwrap();

    let labels = port.state.lock().unwrap().labels.clone();
    assert!(!labels.contains_key(BOT_LABEL));
    assert!(labels.contains_key("sheeps.session"));
}

#[test]
fn terminal_opened_before_pinning_is_reused_and_gets_its_identity() {
    let port = FakePort::new();
    let mut adapter = adapter(port.clone());
    let session = SessionId::from_ulid(Ulid::new());
    // Opened before the sheep was registered: no identity label yet.
    let mut first = request();
    first.session_id = session;
    adapter.ensure_terminal(first).unwrap();

    // Same session, now with a pinned identity.
    let sheep = BotId::from_ulid(Ulid::new());
    let mut pinned = request();
    pinned.session_id = session;
    pinned.sheep_bot_id = Some(sheep);
    adapter.ensure_terminal(pinned).unwrap();

    let state = port.state.lock().unwrap();
    assert_eq!(
        state.spawned, 1,
        "the live terminal is reused, not respawned"
    );
    assert_eq!(state.labels.get(BOT_LABEL), Some(&sheep.to_string()));
}

#[test]
fn a_different_identity_already_on_the_terminal_is_never_overwritten() {
    let port = FakePort::new();
    let mut adapter = adapter(port.clone());
    let session = SessionId::from_ulid(Ulid::new());
    let first = BotId::from_ulid(Ulid::new());
    let mut spawn = request();
    spawn.session_id = session;
    spawn.sheep_bot_id = Some(first);
    adapter.ensure_terminal(spawn).unwrap();

    let other = BotId::from_ulid(Ulid::new());
    let mut again = request();
    again.session_id = session;
    again.sheep_bot_id = Some(other);
    adapter.ensure_terminal(again).unwrap();

    let state = port.state.lock().unwrap();
    assert_eq!(state.spawned, 1, "the terminal is reused");
    assert_eq!(
        state.labels.get(BOT_LABEL),
        Some(&first.to_string()),
        "an existing identity label is kept"
    );
}

#[test]
fn health_without_core_is_unavailable() {
    let port = FakePort::new();
    let mut adapter = adapter(port);
    assert!(matches!(
        adapter.health(),
        AdapterHealth::Unavailable { .. }
    ));
}
