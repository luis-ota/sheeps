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
use sheeps_herdr::chat::{ChatAdapterConfig, HerdrChatAdapter};
use sheeps_herdr::model::{
    ProgramStatus, SendOutcome, TerminalRead, TerminalRecord, TerminalRef, TerminalSnapshot,
    TerminalState, TerminalStatus,
};
use sheeps_herdr::{HerdrError, HerdrPort};
use ulid::Ulid;

#[derive(Debug, Default)]
struct FakeState {
    spawned: usize,
    sent: Vec<String>,
    started: Option<bool>,
    status: Option<TerminalStatus>,
    exited: Option<i32>,
    finished: bool,
    fail_spawn: bool,
    lost: bool,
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
            labels: BTreeMap::new(),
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

    async fn spawn(&self, _request: sheeps_herdr::SpawnRequest) -> Result<TerminalRef, HerdrError> {
        let mut state = self.state.lock().unwrap();
        if state.fail_spawn {
            return Err(HerdrError::SpawnFailed("fake".into()));
        }
        state.spawned += 1;
        Ok(TerminalRef::local("core-1", "t1"))
    }

    async fn get(&self, terminal: &TerminalRef) -> Result<TerminalRecord, HerdrError> {
        if self.state.lock().unwrap().lost {
            return Err(HerdrError::UnknownTerminal(terminal.clone()));
        }
        Ok(self.record())
    }

    async fn list(
        &self,
        _filter: sheeps_herdr::TerminalFilter,
    ) -> Result<TerminalSnapshot, HerdrError> {
        Ok(TerminalSnapshot {
            terminals: Vec::new(),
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
        _patch: sheeps_herdr::LabelPatch,
    ) -> Result<TerminalRecord, HerdrError> {
        unimplemented!()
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
}

#[test]
fn observation_does_not_invent_completion() {
    let port = FakePort::new();
    let mut adapter = adapter(port.clone());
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
    let binding = adapter.ensure_terminal(request()).unwrap();
    let _ = adapter.send(&binding, &envelope());
    port.state.lock().unwrap().lost = true;
    assert_eq!(
        adapter.observe(&binding, "n_test"),
        AdapterObservation::Lost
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
fn health_without_core_is_unavailable() {
    let port = FakePort::new();
    let mut adapter = adapter(port);
    assert!(matches!(
        adapter.health(),
        AdapterHealth::Unavailable { .. }
    ));
}
