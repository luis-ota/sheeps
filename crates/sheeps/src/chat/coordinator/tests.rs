//! Coordinator tests: a lost terminal must not absorb the session forever.

use std::sync::{Arc, Mutex};

use sheeps_chat_proof::{CommandEvidence, GateView};
use sheeps_core::chat::{
    AckEvidence, AckKind, ActionCommand, ActionKind, AdapterError, AdapterErrorClass,
    AdapterHealth, AdapterObservation, ChatAdapter, ChatApproval, ChatApprovalId, DecisionKey,
    DeliveryEnvelope, DeliveryReceipt, EnsureTerminalRequest, Manifest, MessageId, Origin, Part,
    PartId, QueueItemId, RequestedAction, RiskClass, SessionId, SessionState, TerminalBinding,
    TurnState,
};
use sheeps_core::time::Timestamp;
use sheeps_store::Store;
use sheeps_store::chat_model::{
    NewChatApproval, NewChatMessage, NewChatPart, NewChatSession, NewQueueItem, SubmitChatMessage,
};
use ulid::Ulid;

use super::{ChatCoordinator, ChatOptions};

#[derive(Debug, Default)]
struct FakeState {
    ready: bool,
    spawned: u32,
    sent: u32,
    action_polls: u32,
}

struct FakeAdapter {
    state: Arc<Mutex<FakeState>>,
    manifest: Manifest,
}

impl ChatAdapter for FakeAdapter {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn health(&mut self) -> AdapterHealth {
        let state = self.state.lock().unwrap();
        if state.ready {
            AdapterHealth::Ready {
                core_id: "fake-core".into(),
            }
        } else {
            AdapterHealth::Unavailable {
                class: AdapterErrorClass::Transport,
                message: "fake adapter is down".into(),
            }
        }
    }

    fn ensure_terminal(
        &mut self,
        request: EnsureTerminalRequest,
    ) -> Result<TerminalBinding, AdapterError> {
        let mut state = self.state.lock().unwrap();
        if !state.ready {
            return Err(AdapterError::new(
                AdapterErrorClass::Transport,
                "fake adapter is down",
            ));
        }
        state.spawned += 1;
        TerminalBinding::new(
            "fake-core",
            None,
            format!("term-{}", state.spawned),
            request.generation.max(1),
        )
    }

    fn send(&mut self, _binding: &TerminalBinding, envelope: &DeliveryEnvelope) -> DeliveryReceipt {
        self.state.lock().unwrap().sent += 1;
        DeliveryReceipt::Accepted {
            evidence: AckEvidence {
                kind: AckKind::TurnStarted,
                source: "fake".into(),
                observed: "started=true".into(),
                nonce: Some(envelope.nonce.clone()),
                observed_at: Timestamp::from_millis(0),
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
        Ok(String::new())
    }

    fn interrupt(&mut self, _binding: &TerminalBinding) -> Result<(), AdapterError> {
        Ok(())
    }

    fn take_requested_actions(&mut self) -> Vec<RequestedAction> {
        self.state.lock().unwrap().action_polls += 1;
        Vec::new()
    }
}

/// Simulates the in-process TUI path: issue a display nonce, mark the gate
/// displayed through the trusted store method, then render into a TestBackend.
fn render_evidence(store: &mut Store, approval: &ChatApproval) -> CommandEvidence {
    let nonce = format!("display_{}", approval.id);
    store.issue_gate_display(approval.id, &nonce).unwrap();
    store
        .mark_gate_displayed(approval.id, &nonce, Timestamp::from_millis(1))
        .unwrap();
    let gate = GateView {
        id: approval.id,
        command: approval.command.clone(),
        risk: approval.risk_class.word().to_owned(),
        reason: approval.reason.clone(),
        expires_in: "10m".into(),
        index: 1,
        total: 1,
        nonce: nonce.clone(),
    };
    let backend = ratatui::backend::TestBackend::new(120, 24);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    let mut evidence = None;
    terminal
        .draw(|frame| {
            evidence = sheeps_chat_proof::render_gate(
                frame,
                frame.area(),
                approval.session_id,
                "mimosa",
                &gate,
                true,
            )
            .map(|capability| capability.into_evidence());
        })
        .unwrap();
    evidence.expect("the complete gate fits the test backend")
}

fn seed_queued(store: &mut Store, session: SessionId, now: Timestamp) {
    store
        .create_chat_session(NewChatSession {
            id: session,
            flock_id: "flock_test".into(),
            bot_id: "mimosa".into(),
            title: "chat with mimosa".into(),
            adapter_id: "fake".into(),
            created_at: now,
        })
        .unwrap();
    store
        .submit_chat_message(
            SubmitChatMessage {
                session_id: session,
                message: NewChatMessage {
                    id: MessageId::from_ulid(Ulid::new()),
                    turn_id: None,
                    origin: Origin::Human,
                    author_id: Some("tester".into()),
                    reply_to: None,
                    parts: vec![NewChatPart {
                        id: PartId::from_ulid(Ulid::new()),
                        ordinal: 0,
                        part: Part::Text {
                            text: "run the tests".into(),
                            markdown: false,
                        },
                    }],
                    created_at: now,
                },
                queue: Some(NewQueueItem {
                    id: QueueItemId::from_ulid(Ulid::new()),
                    body: "run the tests".into(),
                    created_at: now,
                    retry_of: None,
                }),
            },
            now,
        )
        .unwrap();
}

#[test]
fn unavailable_then_ready_dispatches_the_queued_item() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = Store::open(directory.path().join("state.sqlite3")).unwrap();
    let session = SessionId::from_ulid(Ulid::new());
    seed_queued(&mut store, session, Timestamp::from_millis(1));

    let state = Arc::new(Mutex::new(FakeState::default()));
    let adapter = FakeAdapter {
        state: state.clone(),
        manifest: Manifest::minimal("fake"),
    };
    let mut coordinator = ChatCoordinator::open(
        ChatOptions {
            bot: "mimosa".into(),
            role: "implementer".into(),
            cwd: directory.path().to_path_buf(),
            command: vec!["fake".into()],
            flock_id: "flock_test".into(),
            adapter_id: "fake".into(),
            session: Some(session.to_string()),
            plain: true,
        },
        Box::new(adapter),
        store,
    )
    .unwrap();

    let offline = coordinator.snapshot().unwrap();
    assert_eq!(offline.active.state, SessionState::Disconnected);
    assert_eq!(offline.active.queue.len(), 1);

    // The adapter comes back: the next tick must clear the stale connection,
    // ensure a terminal and dispatch the item already waiting in the queue.
    state.lock().unwrap().ready = true;
    coordinator.tick().unwrap();

    let online = coordinator.snapshot().unwrap();
    assert_eq!(
        online.active.state,
        SessionState::Working,
        "reconnect must dispatch instead of staying disconnected"
    );
    assert_eq!(
        online.active.queue.len(),
        0,
        "the accepted item left the queue"
    );
    let fake = state.lock().unwrap();
    assert_eq!(fake.spawned, 1, "dispatch must ensure a fresh terminal");
    assert_eq!(fake.sent, 1);
    assert_eq!(fake.action_polls, 0, "action mediation must stay disabled");
    assert!(
        coordinator.policy.rules.is_empty(),
        "the live allowlist must stay empty"
    );
}

#[test]
fn unavailable_identity_refuses_gate_decisions_without_a_grant() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = Store::open(directory.path().join("state.sqlite3")).unwrap();
    let session = SessionId::from_ulid(Ulid::new());
    seed_queued(&mut store, session, Timestamp::from_millis(1));
    let state = Arc::new(Mutex::new(FakeState::default()));
    let adapter = FakeAdapter {
        state,
        manifest: Manifest::minimal("fake"),
    };
    let mut coordinator = ChatCoordinator::open(
        ChatOptions {
            bot: "mimosa".into(),
            role: "implementer".into(),
            cwd: directory.path().to_path_buf(),
            command: vec!["fake".into()],
            flock_id: "flock_test".into(),
            adapter_id: "fake".into(),
            session: Some(session.to_string()),
            plain: true,
        },
        Box::new(adapter),
        store,
    )
    .unwrap();

    let now = coordinator.now();
    let command = ActionCommand::new(
        ActionKind::Exec,
        vec!["cargo".into(), "test".into()],
        directory.path().display().to_string(),
        Vec::new(),
    )
    .unwrap();
    let approval = ChatApproval::request(
        ChatApprovalId::from_ulid(Ulid::new()),
        session,
        None,
        command.clone(),
        RiskClass::Execute,
        None,
        "policy-1",
        now,
        600_000,
    )
    .unwrap();
    let approval_id = approval.id;
    coordinator
        .store
        .request_chat_approval(
            NewChatApproval {
                approval: approval.clone(),
                flock_id: "flock_test".into(),
            },
            now,
        )
        .unwrap();
    let proof = render_evidence(&mut coordinator.store, &approval);
    coordinator.actor = Err("effective uid unavailable");

    for key in [DecisionKey::ApproveOnce, DecisionKey::Deny] {
        let error = coordinator.decide(key, &proof).unwrap_err();
        assert!(error.contains("decision refused"), "{error}");
        assert!(error.contains("effective uid unavailable"), "{error}");
    }

    assert_eq!(
        coordinator.store.chat_approval(approval_id).unwrap().state,
        sheeps_core::chat::GateState::Pending
    );
    let checked_at = coordinator.now();
    assert!(
        coordinator
            .store
            .active_grants("flock_test", Some(session), checked_at)
            .unwrap()
            .is_empty()
    );
    let refusals: Vec<_> = coordinator
        .store
        .chat_audit(100)
        .unwrap()
        .into_iter()
        .filter(|row| row.kind == "approval.refused")
        .collect();
    assert_eq!(refusals.len(), 2);
    for refusal in refusals {
        assert_eq!(refusal.actor_kind, "system");
        assert_eq!(refusal.actor_id, None);
        assert_eq!(refusal.subject["reason"], "effective uid unavailable");
        assert_eq!(refusal.subject["actor_id"], serde_json::Value::Null);
    }
}

#[test]
fn boot_reconcile_resets_a_disconnected_connection() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = Store::open(directory.path().join("state.sqlite3")).unwrap();
    let session = SessionId::from_ulid(Ulid::new());
    seed_queued(&mut store, session, Timestamp::from_millis(1));
    store
        .set_chat_connection(
            session,
            sheeps_store::chat_model::ChatConnection::Disconnected,
            Timestamp::from_millis(2),
        )
        .unwrap();

    store.reconcile_chat(Timestamp::from_millis(3)).unwrap();

    assert_eq!(
        store.chat_connection(session).unwrap(),
        sheeps_store::chat_model::ChatConnection::Unknown,
        "a restart must not inherit an absorbing disconnected state"
    );
    assert!(
        store
            .claim_chat_item(session, Timestamp::from_millis(4))
            .unwrap()
            .is_none(),
        "unknown still holds the queue until health confirms the adapter"
    );
}
