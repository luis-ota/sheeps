//! Coordinator tests: a lost terminal must not absorb the session forever.

use std::sync::{Arc, Mutex};

use sheeps_chat_proof::{CommandEvidence, GateView};
use sheeps_core::chat::{
    AckEvidence, AckKind, ActionCommand, ActionKind, AdapterError, AdapterErrorClass,
    AdapterHealth, AdapterObservation, ApprovalMode, ChatAdapter, ChatApproval, ChatApprovalId,
    DecisionKey, DeliveryEnvelope, DeliveryReceipt, EnsureTerminalRequest, Manifest, MessageId,
    Origin, Part, PartId, QueueItemId, RequestedAction, RiskClass, SessionId, SessionState,
    TerminalBinding, TurnId, TurnOutcome, TurnState,
};
use sheeps_core::time::Timestamp;
use sheeps_store::chat_model::{
    NewChatApproval, NewChatMessage, NewChatPart, NewChatSession, NewQueueItem, SubmitChatMessage,
};
use sheeps_store::{AuditDecision, AuditEventInput, Store};
use ulid::Ulid;

use super::{ActionPolicy, ActionRule, ChatCoordinator, ChatOptions};

#[derive(Debug, Default)]
struct FakeState {
    ready: bool,
    spawned: u32,
    sent: u32,
    action_polls: u32,
    actions: Vec<RequestedAction>,
    preserve_action_provenance: bool,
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
        let mut state = self.state.lock().unwrap();
        state.sent += 1;
        if !state.preserve_action_provenance {
            for action in &mut state.actions {
                action.session_id = envelope.session_id;
                action.turn_id = envelope.turn_id;
            }
        }
        drop(state);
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
        let mut state = self.state.lock().unwrap();
        state.action_polls += 1;
        std::mem::take(&mut state.actions)
    }
}

fn read_action(cwd: &std::path::Path) -> RequestedAction {
    RequestedAction {
        session_id: SessionId::from_ulid(Ulid::new()),
        turn_id: TurnId::from_ulid(Ulid::new()),
        command: ActionCommand::new(
            ActionKind::Exec,
            vec!["/usr/bin/ls".into(), "-a".into()],
            cwd.display().to_string(),
            Vec::new(),
        )
        .unwrap(),
        risk: RiskClass::Read,
        reason: Some("inspect the worktree".into()),
    }
}

fn display_and_confirm(coordinator: &mut ChatCoordinator, policy: &ActionPolicy) -> String {
    let review = coordinator.begin_action_policy_review().unwrap().unwrap();
    assert_eq!(
        review.fingerprint,
        policy.fingerprint().unwrap().to_string()
    );
    assert_eq!(review.rules.len(), policy.rules.len());
    let backend = ratatui::backend::TestBackend::new(240, 40);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    let mut evidence = None;
    terminal
        .draw(|frame| {
            evidence = sheeps_chat_proof::render_policy_review(frame, frame.area(), &review, true)
                .map(|capability| capability.into_evidence());
        })
        .unwrap();
    let evidence = evidence.expect("full review fits trusted test display");
    coordinator.mark_action_policy_displayed(&evidence).unwrap();
    let nonce = evidence.nonce().to_owned();
    coordinator.confirm_action_policy(&evidence).unwrap();
    nonce
}

fn mediation_policy() -> ActionPolicy {
    ActionPolicy {
        schema_version: super::actions::ACTION_POLICY_SCHEMA_VERSION,
        version: "policy-mediation-1".into(),
        workspace_id: "flock_test".into(),
        sheep_id: "mimosa".into(),
        generated_by: "capataz".into(),
        rules: vec![ActionRule {
            action_kind: ActionKind::Exec,
            argv: vec!["/usr/bin/ls".into(), "-a".into()],
        }],
        confirmed_by: format!("uid:{}", rustix::process::geteuid().as_raw()),
        confirmed_at_ms: 1,
    }
}

fn action_manifest() -> Manifest {
    let mut manifest = Manifest::minimal("fake");
    manifest.capabilities.approvals = ApprovalMode::Sheeps;
    manifest.capabilities.actions = vec![ActionKind::Exec];
    manifest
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
            action_policy: None,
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
            action_policy: None,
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

fn open_mediating(
    directory: &std::path::Path,
    session: SessionId,
    state: Arc<Mutex<FakeState>>,
    policy: Option<ActionPolicy>,
    store: Store,
) -> ChatCoordinator {
    ChatCoordinator::open(
        ChatOptions {
            bot: "mimosa".into(),
            role: "implementer".into(),
            cwd: directory.to_path_buf(),
            command: vec!["fake".into()],
            flock_id: "flock_test".into(),
            adapter_id: "fake".into(),
            session: Some(session.to_string()),
            plain: true,
            action_policy: policy,
        },
        Box::new(FakeAdapter {
            state,
            manifest: action_manifest(),
        }),
        store,
    )
    .unwrap()
}

/// Drives the production path up to an approved `once` grant.
fn gate_then_approve(
    coordinator: &mut ChatCoordinator,
    action: &RequestedAction,
) -> (sheeps_core::chat::ChatApproval, TurnId) {
    let session = coordinator.session();
    coordinator.tick().unwrap();
    let gates = coordinator.pending_gates().unwrap();
    assert_eq!(gates.len(), 1, "one gate per proposed action");
    let gate = gates[0].clone();
    let turn = gate.turn_id.expect("gate belongs to a turn");
    let hash = action.command.hash().unwrap();
    assert_eq!(gate.command_hash, hash);
    let proof = render_evidence(&mut coordinator.store, &gate);
    coordinator
        .decide(DecisionKey::ApproveOnce, &proof)
        .map_err(|error| format!("approve: {error}"))
        .unwrap();
    let now = coordinator.now();
    let active = coordinator
        .store
        .active_grants("flock_test", Some(session), now)
        .unwrap();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].turn_id, Some(turn));
    assert_eq!(active[0].scope, sheeps_core::chat::DecisionScope::Once);
    (gate, turn)
}

fn action_audit(coordinator: &mut ChatCoordinator, action: &str) -> Vec<serde_json::Value> {
    let session = coordinator.session().to_string();
    coordinator
        .store
        .list_audit("chat_action", &session, 100)
        .unwrap()
        .into_iter()
        .filter(|row| row.action == action)
        .map(|row| row.payload)
        .collect()
}

#[test]
fn empty_allowlist_never_polls_or_gates_actions() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = Store::open(directory.path().join("state.sqlite3")).unwrap();
    let session = SessionId::from_ulid(Ulid::new());
    seed_queued(&mut store, session, Timestamp::from_millis(1));
    let state = Arc::new(Mutex::new(FakeState {
        ready: true,
        actions: vec![read_action(directory.path())],
        ..FakeState::default()
    }));
    let mut empty_policy = mediation_policy();
    empty_policy.rules.clear();
    let mut coordinator = open_mediating(
        directory.path(),
        session,
        state.clone(),
        Some(empty_policy),
        store,
    );

    coordinator.tick().unwrap();

    assert_eq!(state.lock().unwrap().action_polls, 0);
    assert!(coordinator.pending_gates().unwrap().is_empty());
    assert!(action_audit(&mut coordinator, "action.allowed").is_empty());
    assert!(
        coordinator.policy.rules.is_empty(),
        "the default fence stays restrictive"
    );
}

#[test]
fn unconfirmed_policy_never_polls_and_a_change_needs_a_new_confirmation() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = Store::open(directory.path().join("state.sqlite3")).unwrap();
    let session = SessionId::from_ulid(Ulid::new());
    seed_queued(&mut store, session, Timestamp::from_millis(1));
    let policy = mediation_policy();
    let state = Arc::new(Mutex::new(FakeState {
        ready: true,
        actions: vec![read_action(directory.path())],
        ..FakeState::default()
    }));
    let mut coordinator = open_mediating(
        directory.path(),
        session,
        state.clone(),
        Some(policy),
        store,
    );

    coordinator.tick().unwrap();
    assert_eq!(state.lock().unwrap().action_polls, 0);
    let denials = coordinator
        .store
        .list_audit("chat_action_policy", "flock_test/mimosa", 100)
        .unwrap();
    assert!(
        denials
            .iter()
            .any(|row| row.action == "action_policy.unconfirmed")
    );

    let original_policy = mediation_policy();
    let review = coordinator.begin_action_policy_review().unwrap().unwrap();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(240, 40)).unwrap();
    let mut evidence = None;
    terminal
        .draw(|frame| {
            evidence = sheeps_chat_proof::render_policy_review(frame, frame.area(), &review, true)
                .map(|capability| capability.into_evidence());
        })
        .unwrap();
    assert!(
        coordinator
            .confirm_action_policy(&evidence.unwrap())
            .is_err()
    );
    display_and_confirm(&mut coordinator, &original_policy);
    drop(coordinator);
    drop(state);

    let mut changed = mediation_policy();
    changed.version = "policy-mediation-2".into();
    let state = Arc::new(Mutex::new(FakeState {
        ready: true,
        actions: vec![read_action(directory.path())],
        ..FakeState::default()
    }));
    let store = Store::open(directory.path().join("state.sqlite3")).unwrap();
    let mut coordinator = open_mediating(
        directory.path(),
        session,
        state.clone(),
        Some(changed),
        store,
    );
    coordinator.tick().unwrap();
    assert_eq!(state.lock().unwrap().action_polls, 0);
    let denials = coordinator
        .store
        .list_audit("chat_action_policy", "flock_test/mimosa", 100)
        .unwrap();
    assert!(
        denials
            .iter()
            .any(|row| row.action == "action_policy.changed")
    );
}

#[test]
fn second_coordinator_confirmation_invalidates_the_first_in_memory_policy() {
    let directory = tempfile::tempdir().unwrap();
    let database = directory.path().join("shared.sqlite3");
    let session = SessionId::from_ulid(Ulid::new());
    let mut seed = Store::open(&database).unwrap();
    seed_queued(&mut seed, session, Timestamp::from_millis(1));
    let old_state = Arc::new(Mutex::new(FakeState::default()));
    let mut old = open_mediating(
        directory.path(),
        session,
        old_state,
        Some(mediation_policy()),
        seed,
    );
    display_and_confirm(&mut old, &mediation_policy());
    let now = old.now();
    assert!(old.ensure_action_policy_current(now).unwrap());

    let mut replacement = mediation_policy();
    replacement.version = "policy-mediation-replacement".into();
    // Store deliberately enforces a single writer process, so simulate the
    // second coordinator's durable confirmation through the same writer handle.
    let now = old.now();
    old.store
        .record_audit(AuditEventInput {
            event_id: Ulid::new(),
            actor: replacement.confirmed_by.clone(),
            action: "action_policy.confirmed".into(),
            resource_type: "chat_action_policy".into(),
            resource_id: "flock_test/mimosa".into(),
            decision: AuditDecision::Allowed,
            policy_version: Some(replacement.version.clone()),
            payload: serde_json::json!({
                "policy_hash": replacement.fingerprint().unwrap().to_string(),
                "version": replacement.version,
                "workspace_id": replacement.workspace_id,
                "sheep_id": replacement.sheep_id,
                "rule_count": replacement.rules.len(),
                "confirmed_by": replacement.confirmed_by,
                "display_nonce": "confirmed-by-second-coordinator"
            }),
            correlation_id: None,
            occurred_at_ms: now.as_millis() as i64,
        })
        .unwrap();

    let now = old.now();
    assert!(!old.ensure_action_policy_current(now).unwrap());
    assert!(!old.action_policy_active);
}

#[test]
fn latest_confirmation_after_more_than_two_hundred_events_blocks_policy_rollback() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = Store::open(directory.path().join("state.sqlite3")).unwrap();
    let session = SessionId::from_ulid(Ulid::new());
    seed_queued(&mut store, session, Timestamp::from_millis(1));
    let first_policy = mediation_policy();
    let state = Arc::new(Mutex::new(FakeState {
        ready: true,
        ..FakeState::default()
    }));
    let mut coordinator = open_mediating(
        directory.path(),
        session,
        state.clone(),
        Some(first_policy.clone()),
        store,
    );
    display_and_confirm(&mut coordinator, &first_policy);

    for index in 0..205 {
        coordinator
            .store
            .record_audit(AuditEventInput {
                event_id: Ulid::new(),
                actor: "system".into(),
                action: "action_policy.denied".into(),
                resource_type: "chat_action_policy".into(),
                resource_id: "flock_test/mimosa".into(),
                decision: AuditDecision::Denied,
                policy_version: Some("noise".into()),
                payload: serde_json::json!({ "index": index }),
                correlation_id: None,
                occurred_at_ms: 10 + index,
            })
            .unwrap();
    }

    let mut newer_policy = first_policy;
    newer_policy.version = "policy-mediation-2".into();
    drop(coordinator);

    let replacement_state = Arc::new(Mutex::new(FakeState {
        ready: true,
        ..FakeState::default()
    }));
    let mut replacement_coordinator = open_mediating(
        directory.path(),
        session,
        replacement_state,
        Some(newer_policy.clone()),
        Store::open(directory.path().join("state.sqlite3")).unwrap(),
    );
    display_and_confirm(&mut replacement_coordinator, &newer_policy);
    drop(replacement_coordinator);

    let state = Arc::new(Mutex::new(FakeState {
        ready: true,
        actions: vec![read_action(directory.path())],
        ..FakeState::default()
    }));
    let store = Store::open(directory.path().join("state.sqlite3")).unwrap();
    let mut coordinator = open_mediating(
        directory.path(),
        session,
        state.clone(),
        Some(mediation_policy()),
        store,
    );
    coordinator.tick().unwrap();

    assert_eq!(state.lock().unwrap().action_polls, 0);
    let policy_events = coordinator
        .store
        .list_audit("chat_action_policy", "flock_test/mimosa", 500)
        .unwrap();
    assert!(policy_events.iter().any(|row| {
        row.action == "action_policy.changed"
            && row.payload["reason"] == "policy changed after confirmation"
    }));
}

#[test]
fn approved_action_uses_only_a_grant_from_its_own_turn() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = Store::open(directory.path().join("state.sqlite3")).unwrap();
    let session = SessionId::from_ulid(Ulid::new());
    seed_queued(&mut store, session, Timestamp::from_millis(1));
    let action = read_action(directory.path());
    let policy = mediation_policy();
    let state = Arc::new(Mutex::new(FakeState {
        ready: true,
        actions: vec![action.clone()],
        ..FakeState::default()
    }));
    let mut coordinator = open_mediating(directory.path(), session, state, Some(policy), store);
    display_and_confirm(&mut coordinator, &mediation_policy());

    let (gate, turn) = gate_then_approve(&mut coordinator, &action);
    let mut action = action;
    action.session_id = session;
    action.turn_id = turn;
    assert_eq!(gate.policy_version, "policy-mediation-1");
    let now = coordinator.now();

    coordinator
        .mediate_action_in_turn(
            action.clone(),
            turn,
            Timestamp::from_millis(now.as_millis() + 2),
        )
        .unwrap();
    let allowed = action_audit(&mut coordinator, "action.allowed");
    assert_eq!(
        allowed.len(),
        1,
        "a human-approved grant releases one action"
    );
    assert_eq!(allowed[0]["reason"], "grant_used");
    assert_eq!(allowed[0]["turn_id"], serde_json::json!(turn.to_string()));
    let checked_at = coordinator.now();
    assert!(
        coordinator
            .store
            .active_grants("flock_test", Some(session), checked_at)
            .unwrap()
            .is_empty(),
        "a once grant is single use"
    );

    coordinator
        .mediate_action_in_turn(
            action.clone(),
            turn,
            Timestamp::from_millis(now.as_millis() + 3),
        )
        .unwrap();
    assert_eq!(
        action_audit(&mut coordinator, "action.allowed").len(),
        1,
        "a consumed grant cannot authorize a second action"
    );
    assert_eq!(
        coordinator.pending_gates().unwrap().len(),
        1,
        "a new gate is required"
    );
}

#[test]
fn a_grant_from_another_turn_or_session_is_refused() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = Store::open(directory.path().join("state.sqlite3")).unwrap();
    let session = SessionId::from_ulid(Ulid::new());
    seed_queued(&mut store, session, Timestamp::from_millis(1));
    let action = read_action(directory.path());
    let policy = mediation_policy();
    let state = Arc::new(Mutex::new(FakeState {
        ready: true,
        actions: vec![action.clone()],
        ..FakeState::default()
    }));
    let mut coordinator = open_mediating(directory.path(), session, state, Some(policy), store);
    display_and_confirm(&mut coordinator, &mediation_policy());
    let (_gate, turn) = gate_then_approve(&mut coordinator, &action);
    let mut action = action;
    action.session_id = session;
    action.turn_id = turn;
    let now = coordinator.now();

    let other_turn = TurnId::from_ulid(Ulid::new());
    coordinator
        .mediate_action_in_turn(
            action.clone(),
            other_turn,
            Timestamp::from_millis(now.as_millis() + 2),
        )
        .unwrap();
    assert!(
        action_audit(&mut coordinator, "action.allowed").is_empty(),
        "a grant never crosses turn boundaries"
    );
    let checked_at = coordinator.now();
    assert_eq!(
        coordinator
            .store
            .active_grants("flock_test", Some(session), checked_at)
            .unwrap()
            .len(),
        1
    );

    let other_session = SessionId::from_ulid(Ulid::new());
    seed_queued(
        &mut coordinator.store,
        other_session,
        Timestamp::from_millis(1),
    );
    coordinator.switch_session(other_session).unwrap();
    coordinator.tick().unwrap();
    let other_turn = coordinator
        .store
        .running_chat_turn(other_session)
        .unwrap()
        .unwrap()
        .id;
    coordinator
        .mediate_action_in_turn(
            action,
            other_turn,
            Timestamp::from_millis(now.as_millis() + 3),
        )
        .unwrap();
    assert!(
        action_audit(&mut coordinator, "action.allowed").is_empty(),
        "a grant never crosses session boundaries"
    );
    let checked_at = coordinator.now();
    assert_eq!(
        coordinator
            .store
            .active_grants("flock_test", Some(session), checked_at)
            .unwrap()
            .len(),
        1,
        "the sheep that did not ask must not consume the grant"
    );
}

#[test]
fn a_delayed_action_from_a_previous_turn_is_rejected_before_grant_evaluation() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = Store::open(directory.path().join("state.sqlite3")).unwrap();
    let session = SessionId::from_ulid(Ulid::new());
    seed_queued(&mut store, session, Timestamp::from_millis(1));
    let old_turn = TurnId::from_ulid(Ulid::new());
    let mut delayed = read_action(directory.path());
    delayed.session_id = session;
    delayed.turn_id = old_turn;
    let state = Arc::new(Mutex::new(FakeState {
        ready: true,
        actions: vec![delayed],
        preserve_action_provenance: true,
        ..FakeState::default()
    }));
    let mut coordinator = open_mediating(
        directory.path(),
        session,
        state.clone(),
        Some(mediation_policy()),
        store,
    );
    display_and_confirm(&mut coordinator, &mediation_policy());

    coordinator.tick().unwrap();

    let current_turn = coordinator
        .store
        .running_chat_turn(session)
        .unwrap()
        .unwrap()
        .id;
    assert_ne!(old_turn, current_turn);
    assert_eq!(state.lock().unwrap().action_polls, 1);
    assert!(coordinator.pending_gates().unwrap().is_empty());
    assert!(
        action_audit(&mut coordinator, "action.denied")
            .iter()
            .any(|event| event["reason"] == "action_provenance_mismatch")
    );
    assert!(action_audit(&mut coordinator, "action.allowed").is_empty());
}

#[test]
fn ending_a_turn_revokes_its_unused_grants() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = Store::open(directory.path().join("state.sqlite3")).unwrap();
    let session = SessionId::from_ulid(Ulid::new());
    seed_queued(&mut store, session, Timestamp::from_millis(1));
    let action = read_action(directory.path());
    let policy = mediation_policy();
    let state = Arc::new(Mutex::new(FakeState {
        ready: true,
        actions: vec![action.clone()],
        ..FakeState::default()
    }));
    let mut coordinator = open_mediating(directory.path(), session, state, Some(policy), store);
    display_and_confirm(&mut coordinator, &mediation_policy());
    let (_gate, turn) = gate_then_approve(&mut coordinator, &action);
    let now = coordinator.now();

    coordinator
        .finish_turn(turn, TurnOutcome::Succeeded, None, None)
        .unwrap();

    assert!(
        coordinator
            .store
            .active_grants("flock_test", Some(session), now)
            .unwrap()
            .is_empty(),
        "no grant survives the turn that asked for it"
    );
    let revocations: Vec<_> = coordinator
        .store
        .chat_audit(100)
        .unwrap()
        .into_iter()
        .filter(|row| row.kind == "grant.revoked_turn_end")
        .collect();
    assert_eq!(revocations.len(), 1);
    assert_eq!(
        revocations[0].subject["turn_id"],
        serde_json::json!(turn.to_string())
    );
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

#[test]
fn detect_rate_limit_recognizes_5h_weekly_and_tool_limits() {
    assert_eq!(
        super::detect_rate_limit_label("Hit 5h usage limit; resets at 18:00"),
        Some("5h limit")
    );
    assert_eq!(
        super::detect_rate_limit_label("weekly quota exceeded for this account"),
        Some("weekly limit")
    );
    assert_eq!(
        super::detect_rate_limit_label("HTTP 429 Too Many Requests"),
        Some("rate limit")
    );
    assert_eq!(super::detect_rate_limit_label("all tests passed"), None);
}

#[test]
fn chat_auto_continue_prompt_supports_once_always_and_manual() {
    let directory = tempfile::tempdir().unwrap();
    let config_path = directory.path().join("cfg").join("config.toml");
    let mut store = Store::open(directory.path().join("state.sqlite3")).unwrap();
    let session = SessionId::from_ulid(Ulid::new());
    seed_queued(&mut store, session, Timestamp::from_millis(1));
    let state = Arc::new(Mutex::new(FakeState {
        ready: true,
        ..FakeState::default()
    }));
    let mut coordinator = open_mediating(directory.path(), session, state, None, store);
    coordinator.set_config_path(config_path.clone());

    // Initially off: hitting a limit opens the prompt.
    assert!(
        coordinator
            .observe_limit_text("5h limit reached", None)
            .unwrap()
    );
    let snap = coordinator.snapshot().unwrap();
    let prompt = snap
        .active
        .auto_continue_prompt
        .expect("prompt is exposed in snapshot");
    assert_eq!(
        prompt.prompt_line(),
        "mimosa: hit 5h limit. auto-continue when it resets? [1] this time · [2] always · [3] keep manual"
    );

    // [3] keep manual leaves config untouched and auto-continue disarmed.
    coordinator
        .decide_auto_continue(sheeps_core::accounts::AutoContinueChoice::Manual)
        .unwrap();
    assert!(!coordinator.auto_continue_armed());
    assert!(!config_path.exists());
    assert!(
        coordinator
            .snapshot()
            .unwrap()
            .active
            .auto_continue_prompt
            .is_none()
    );

    // [1] this time arms one-shot without writing config.toml.
    assert!(coordinator.notify_rate_limit("weekly limit", None).unwrap());
    coordinator
        .decide_auto_continue(sheeps_core::accounts::AutoContinueChoice::Once)
        .unwrap();
    assert!(coordinator.auto_continue_armed());
    assert!(!config_path.exists());
    // Subsequent limit hit in the same armed session does not re-prompt.
    assert!(!coordinator.notify_rate_limit("5h limit", None).unwrap());

    // Re-open or test [2] always: persists [limits] auto_continue = true.
    let directory2 = tempfile::tempdir().unwrap();
    let config_path2 = directory2.path().join("cfg").join("config.toml");
    let mut store2 = Store::open(directory2.path().join("state.sqlite3")).unwrap();
    let session2 = SessionId::from_ulid(Ulid::new());
    seed_queued(&mut store2, session2, Timestamp::from_millis(1));
    let state2 = Arc::new(Mutex::new(FakeState {
        ready: true,
        ..FakeState::default()
    }));
    let mut coordinator2 = open_mediating(directory2.path(), session2, state2, None, store2);
    coordinator2.set_config_path(config_path2.clone());
    assert!(coordinator2.notify_rate_limit("5h limit", None).unwrap());
    coordinator2
        .decide_auto_continue(sheeps_core::accounts::AutoContinueChoice::Always)
        .unwrap();
    assert!(coordinator2.auto_continue_armed());
    assert!(
        crate::config_store::auto_continue_enabled(Some(&config_path2)).unwrap(),
        "always persists [limits] auto_continue = true"
    );
}
