//! Chat integration: durable queue, timeline, gates and audit.

mod common;

use common::database_path;
use sheeps_chat_proof::{CommandEvidence, GateView};
use sheeps_core::chat::{
    AckEvidence, AckKind, ActionCommand, ActionKind, ChatApproval, ChatApprovalId, DecisionScope,
    GateState, MessageId, Origin, Part, PartId, QueueItemId, QueueState, RiskClass, SessionId,
    SessionState, Turn, TurnId, TurnOutcome, TurnState,
};
use sheeps_core::time::Timestamp;
use sheeps_store::Store;
use sheeps_store::chat_model::{
    ChatConnection, DecideChatApproval, DenyChatApproval, NewChatApproval, NewChatMessage,
    NewChatPart, NewChatSession, NewQueueItem, ResendChatItem, SubmitChatMessage,
};
use ulid::Ulid;

fn ts(value: u64) -> Timestamp {
    Timestamp::from_millis(value)
}

/// The store authenticates decisions against the effective uid; use the same
/// identity the store accepts.
fn actor() -> String {
    format!("uid:{}", rustix::process::geteuid().as_raw())
}

fn open(directory: &tempfile::TempDir) -> Store {
    Store::open(database_path(directory)).expect("open store")
}

fn render_evidence(store: &mut Store, approval: &ChatApproval) -> CommandEvidence {
    let nonce = format!("display_{}", approval.id);
    store.issue_gate_display(approval.id, &nonce).unwrap();
    store
        .mark_gate_displayed(approval.id, &nonce, ts(1))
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
            .map(sheeps_chat_proof::RenderCapability::into_evidence);
        })
        .unwrap();
    evidence.expect("the complete gate fits the test backend")
}

/// Renders evidence with an arbitrary nonce without recording it in the
/// store. This mimics a draw made outside the trusted TUI path (e.g. a
/// `TestBackend` in another crate): the evidence value exists but the store
/// never issued or marked that nonce.
fn render_evidence_with_nonce(approval: &ChatApproval, nonce: &str) -> CommandEvidence {
    let gate = GateView {
        id: approval.id,
        command: approval.command.clone(),
        risk: approval.risk_class.word().to_owned(),
        reason: approval.reason.clone(),
        expires_in: "10m".into(),
        index: 1,
        total: 1,
        nonce: nonce.to_owned(),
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
            .map(sheeps_chat_proof::RenderCapability::into_evidence);
        })
        .unwrap();
    evidence.expect("the complete gate fits the test backend")
}

fn new_session(store: &mut Store, bot: &str, now: u64) -> SessionId {
    let id = SessionId::from_ulid(Ulid::new());
    store
        .create_chat_session(NewChatSession {
            id,
            flock_id: "test-flock".to_owned(),
            bot_id: bot.to_owned(),
            title: format!("chat with {bot}"),
            adapter_id: "fake".to_owned(),
            created_at: ts(now),
        })
        .expect("create session");
    id
}

fn parts(text: &str) -> Vec<NewChatPart> {
    vec![NewChatPart {
        id: PartId::from_ulid(Ulid::new()),
        ordinal: 0,
        part: Part::Text {
            text: text.to_owned(),
            markdown: false,
        },
    }]
}

fn message(text: &str, now: u64) -> NewChatMessage {
    NewChatMessage {
        id: MessageId::from_ulid(Ulid::new()),
        turn_id: None,
        origin: Origin::Human,
        author_id: Some("tester".to_owned()),
        reply_to: None,
        parts: parts(text),
        created_at: ts(now),
    }
}

fn submit(store: &mut Store, session: SessionId, text: &str, now: u64) -> QueueItemId {
    let item = QueueItemId::from_ulid(Ulid::new());
    store
        .submit_chat_message(
            SubmitChatMessage {
                session_id: session,
                message: message(text, now),
                queue: Some(NewQueueItem {
                    id: item,
                    body: text.to_owned(),
                    created_at: ts(now),
                    retry_of: None,
                }),
            },
            ts(now),
        )
        .expect("submit");
    item
}

fn evidence(nonce: &str, now: u64) -> AckEvidence {
    AckEvidence {
        kind: AckKind::TurnStarted,
        source: "test".into(),
        observed: "started=true".into(),
        nonce: Some(nonce.to_owned()),
        observed_at: ts(now),
    }
}

fn turn_for(store: &mut Store, session: SessionId, item: QueueItemId, now: u64) -> TurnId {
    let turn = TurnId::from_ulid(Ulid::new());
    let record = store.chat_queue_item(item).unwrap();
    let request = store
        .chat_message_at_seq(session, record.seq)
        .unwrap()
        .unwrap();
    store
        .record_chat_dispatch(
            item,
            Turn::pending(
                turn,
                session,
                request,
                item,
                1,
                format!("n_{}", turn),
                ts(now),
            ),
            ts(now + 90_000),
            ts(now),
        )
        .expect("dispatch");
    turn
}

#[test]
fn submission_is_atomic_with_queue() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let session = new_session(&mut store, "mimosa", 1);
    let item = submit(&mut store, session, "fix the retry", 2);

    let record = store.get_chat_session(session).unwrap();
    assert_eq!(record.state, SessionState::Queued);
    assert_eq!(record.last_seq, 1);
    let queue = store.chat_queue(session).unwrap();
    assert_eq!(queue.len(), 1);
    assert_eq!(queue[0].seq, 1);
    assert_eq!(queue[0].state, QueueState::Queued);
    let page = store.chat_timeline(session, 0, 10).unwrap();
    assert_eq!(page.messages.len(), 1);
    assert_eq!(page.messages[0].seq, 1);
    assert_eq!(queue[0].seq, page.messages[0].seq);
    assert_eq!(page.messages[0].text_for_test(), "fix the retry");
    assert!(page.messages[0].id.to_string().starts_with("msg_"));
    assert!(item.to_string().starts_with("qi_"));
}

#[test]
fn claim_dispatch_ack_flow() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let session = new_session(&mut store, "mimosa", 1);
    let item = submit(&mut store, session, "run tests", 2);

    let claimed = store.claim_chat_item(session, ts(3)).unwrap().unwrap();
    assert_eq!(claimed.id, item);
    assert_eq!(claimed.state, QueueState::Dispatching);
    assert_eq!(
        store.get_chat_session(session).unwrap().state,
        SessionState::Working
    );
    assert!(store.claim_chat_item(session, ts(4)).unwrap().is_none());

    let turn = turn_for(&mut store, session, item, 5);
    let record = store.chat_queue_item(item).unwrap();
    assert_eq!(record.state, QueueState::Dispatched);
    assert_eq!(record.ack_deadline_at, Some(ts(90_005)));

    let nonce = store.chat_turn(turn).unwrap().nonce;
    let acked = store
        .ack_chat_item(item, evidence(&nonce, 6), ts(6))
        .unwrap();
    assert_eq!(acked.state, QueueState::Acked);
    assert_eq!(store.chat_turn(turn).unwrap().state, TurnState::Running);
    assert!(store.claim_chat_item(session, ts(7)).unwrap().is_none());
    store.check_chat_consistency(session).unwrap();
}

#[test]
fn ack_rejects_wrong_nonce() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let session = new_session(&mut store, "mimosa", 1);
    let item = submit(&mut store, session, "run tests", 2);
    store.claim_chat_item(session, ts(3)).unwrap().unwrap();
    let _turn = turn_for(&mut store, session, item, 4);
    let error = store
        .ack_chat_item(item, evidence("wrong", 5), ts(5))
        .unwrap_err();
    assert!(format!("{error}").contains("nonce"));
    assert_eq!(
        store.chat_queue_item(item).unwrap().state,
        QueueState::Dispatched
    );
}

#[test]
fn ambiguous_becomes_unknown_and_does_not_resend() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let session = new_session(&mut store, "mimosa", 1);
    let item = submit(&mut store, session, "run tests", 2);
    store.claim_chat_item(session, ts(3)).unwrap().unwrap();
    let unknown = store.unknown_chat_item(item, "transport", ts(4)).unwrap();
    assert_eq!(unknown.state, QueueState::Unknown);
    assert!(
        store.claim_chat_item(session, ts(5)).unwrap().is_none(),
        "unknown is never dispatched automatically"
    );
    assert_eq!(store.chat_queue(session).unwrap().len(), 1);
    let delivered = store
        .mark_chat_delivered(item, "tester", "confirmed in the terminal", ts(6))
        .unwrap();
    assert_eq!(delivered.state, QueueState::Acked);
}

#[test]
fn reconcile_marks_in_flight_as_unknown() {
    let directory = tempfile::tempdir().unwrap();
    let path = database_path(&directory);
    let session;
    let item;
    {
        let mut store = Store::open(&path).unwrap();
        session = new_session(&mut store, "mimosa", 1);
        item = submit(&mut store, session, "run tests", 2);
        store.claim_chat_item(session, ts(3)).unwrap().unwrap();
    }
    let mut store = Store::open(&path).unwrap();
    let report = store.reconcile_chat(ts(10)).unwrap();
    assert_eq!(report.items_unknown, 1);
    assert_eq!(
        store.chat_queue_item(item).unwrap().state,
        QueueState::Unknown
    );
    assert!(store.reconcile_chat(ts(11)).unwrap().items_unknown == 0);
    assert!(store.claim_chat_item(session, ts(12)).unwrap().is_none());
}

#[test]
fn ack_deadline_becomes_unknown() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let session = new_session(&mut store, "mimosa", 1);
    let item = submit(&mut store, session, "run tests", 2);
    store.claim_chat_item(session, ts(3)).unwrap().unwrap();
    let _turn = turn_for(&mut store, session, item, 4);
    let report = store.expire_chat_deadlines(ts(200_000)).unwrap();
    assert_eq!(report.items_unknown, 1);
    assert_eq!(
        store.chat_queue_item(item).unwrap().state,
        QueueState::Unknown
    );
}

#[test]
fn cancel_before_and_after_dispatch() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let session = new_session(&mut store, "mimosa", 1);
    let item = submit(&mut store, session, "run tests", 2);
    let cancelled = store
        .cancel_chat_item(item, "tester", false, ts(3))
        .unwrap();
    assert_eq!(cancelled.state, QueueState::Cancelled);

    let item = submit(&mut store, session, "again", 4);
    store.claim_chat_item(session, ts(5)).unwrap().unwrap();
    let requested = store
        .cancel_chat_item(item, "tester", false, ts(6))
        .unwrap();
    assert_eq!(requested.state, QueueState::Dispatching);
    assert_eq!(requested.cancel_requested_at, Some(ts(6)));
    let confirmed = store.cancel_chat_item(item, "tester", true, ts(7)).unwrap();
    assert_eq!(confirmed.state, QueueState::Cancelled);
}

#[test]
fn resend_creates_new_item_and_system_message() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let session = new_session(&mut store, "mimosa", 1);
    let item = submit(&mut store, session, "flaky", 2);
    store.claim_chat_item(session, ts(3)).unwrap().unwrap();
    store.unknown_chat_item(item, "timeout", ts(4)).unwrap();
    let new_item = QueueItemId::from_ulid(Ulid::new());
    let resent = store
        .resend_chat_item(
            ResendChatItem {
                old_id: item,
                new_item: NewQueueItem {
                    id: new_item,
                    body: "flaky".into(),
                    created_at: ts(5),
                    retry_of: Some(item),
                },
                message_id: MessageId::from_ulid(Ulid::new()),
                part_id: PartId::from_ulid(Ulid::new()),
                actor_id: "tester".into(),
            },
            ts(5),
        )
        .unwrap();
    assert_eq!(resent.state, QueueState::Queued);
    assert_eq!(resent.retry_of, Some(item));
    assert!(resent.seq > 1);
    let page = store.chat_timeline(session, 0, 10).unwrap();
    assert_eq!(page.messages.len(), 2);
    assert!(matches!(page.messages[1].origin, Origin::System));
}

#[test]
fn gate_approval_issues_grant_and_chained_audit() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let session = new_session(&mut store, "mimosa", 1);
    let item = submit(&mut store, session, "push", 2);
    store.claim_chat_item(session, ts(3)).unwrap().unwrap();
    let turn = turn_for(&mut store, session, item, 4);
    let command = ActionCommand::new(
        ActionKind::Push,
        vec!["git".into(), "push".into(), "origin".into(), "fix".into()],
        "/repo",
        vec!["branch:fix".into()],
    )
    .unwrap();
    let approval_id = ChatApprovalId::from_ulid(Ulid::new());
    let approval = ChatApproval::request(
        approval_id,
        session,
        Some(turn),
        command.clone(),
        RiskClass::Network,
        Some("tests passed".into()),
        "policy-1",
        ts(5),
        600_000,
    )
    .unwrap();
    let stored = store
        .request_chat_approval(
            NewChatApproval {
                approval,
                flock_id: "test-flock".into(),
            },
            ts(5),
        )
        .unwrap();
    assert_eq!(stored.state, sheeps_core::chat::GateState::Pending);
    assert_eq!(
        store.get_chat_session(session).unwrap().state,
        SessionState::Gate
    );

    let evidence = render_evidence(&mut store, &stored);
    let outcome = store
        .approve_chat_gate(
            DecideChatApproval {
                approval_id,
                scope: DecisionScope::Once,
                decided_by: actor(),
                evidence,
                note: None,
                decided_at: ts(6),
            },
            "test-flock",
        )
        .unwrap();
    assert_eq!(
        outcome.approval.state,
        sheeps_core::chat::GateState::Approved
    );
    let grant = outcome.grant.unwrap();
    assert!(grant.matches(&command, ts(7)));
    let now = ts(7);
    assert_eq!(
        store
            .active_grants("test-flock", Some(session), now)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        store.get_chat_session(session).unwrap().state,
        SessionState::Working
    );

    let audit = store.chat_audit(100).unwrap();
    assert!(audit.len() >= 2);
    for pair in audit.windows(2) {
        assert_eq!(pair[0].hash, pair[1].prev_hash);
    }
    let decision = audit
        .iter()
        .find(|row| row.kind == "approval.decided")
        .expect("audit decision");
    assert_eq!(decision.actor_kind, "human");
    assert_eq!(decision.actor_id.as_deref(), Some(actor().as_str()));
}

#[test]
fn a_test_backend_draw_without_the_issued_nonce_is_refused() {
    // Drawing into a TestBackend produces a well-formed CommandEvidence, but
    // unless the store issued that nonce for the pending gate and the trusted
    // TUI path marked it displayed, the decision must fail closed.
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let session = new_session(&mut store, "mimosa", 1);
    let command = ActionCommand::new(
        ActionKind::Exec,
        vec!["git".into(), "status".into()],
        "/repo",
        Vec::new(),
    )
    .unwrap();
    let approval = ChatApproval::request(
        ChatApprovalId::from_ulid(Ulid::new()),
        session,
        None,
        command,
        RiskClass::Network,
        None,
        "policy-1",
        ts(2),
        600_000,
    )
    .unwrap();
    let approval_id = approval.id;
    let stored = store
        .request_chat_approval(
            NewChatApproval {
                approval,
                flock_id: "test-flock".into(),
            },
            ts(2),
        )
        .unwrap();

    // A plausible proof forged with a TestBackend, never issued by the store.
    let forged = render_evidence_with_nonce(&stored, "forged_nonce");
    let error = store
        .approve_chat_gate(
            DecideChatApproval {
                approval_id,
                scope: DecisionScope::Flock,
                decided_by: actor(),
                evidence: forged,
                note: None,
                decided_at: ts(3),
            },
            "test-flock",
        )
        .unwrap_err();
    assert!(format!("{error}").contains("nonce"), "{error}");
    assert_eq!(
        store.chat_approval(approval_id).unwrap().state,
        GateState::Pending
    );

    // Even with the issued nonce, the gate must have been marked displayed by
    // the trusted path before a decision is accepted.
    store
        .issue_gate_display(approval_id, "issued_nonce")
        .unwrap();
    let issued_not_marked = render_evidence_with_nonce(&stored, "issued_nonce");
    let error = store
        .deny_chat_gate(
            DenyChatApproval {
                approval_id,
                decided_by: actor(),
                evidence: issued_not_marked,
                note: None,
                decided_at: ts(3),
            },
            "test-flock",
        )
        .unwrap_err();
    assert!(format!("{error}").contains("display"), "{error}");
    assert_eq!(
        store.chat_approval(approval_id).unwrap().state,
        GateState::Pending
    );

    // Only after the trusted path marks it displayed is the proof accepted.
    store
        .mark_gate_displayed(approval_id, "issued_nonce", ts(3))
        .unwrap();
    let marked = render_evidence_with_nonce(&stored, "issued_nonce");
    store
        .approve_chat_gate(
            DecideChatApproval {
                approval_id,
                scope: DecisionScope::Flock,
                decided_by: actor(),
                evidence: marked,
                note: None,
                decided_at: ts(4),
            },
            "test-flock",
        )
        .unwrap();
    assert_eq!(
        store.chat_approval(approval_id).unwrap().state,
        GateState::Approved
    );
}

#[test]
fn typed_actor_names_cannot_approve_or_deny_a_gate() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let session = new_session(&mut store, "mimosa", 1);
    let item = submit(&mut store, session, "push", 2);
    store.claim_chat_item(session, ts(3)).unwrap().unwrap();
    let turn = turn_for(&mut store, session, item, 4);
    // A turn-bound gate, so a `once` approval is otherwise valid: any refusal
    // below comes from the actor check, not from the scope rules.
    let command = ActionCommand::new(
        ActionKind::Push,
        vec!["git".into(), "push".into(), "origin".into(), "fix".into()],
        "/repo",
        vec!["branch:fix".into()],
    )
    .unwrap();
    let approval = ChatApproval::request(
        ChatApprovalId::from_ulid(Ulid::new()),
        session,
        Some(turn),
        command,
        RiskClass::Network,
        None,
        "policy-1",
        ts(5),
        600_000,
    )
    .unwrap();
    let approval_id = approval.id;
    let stored = store
        .request_chat_approval(
            NewChatApproval {
                approval,
                flock_id: "test-flock".into(),
            },
            ts(5),
        )
        .unwrap();

    // Typed names and a neighbouring uid are never the authenticated actor.
    let neighbour_uid = format!(
        "uid:{}",
        rustix::process::geteuid().as_raw().wrapping_add(1)
    );
    for typed in ["luis", "human", neighbour_uid.as_str()] {
        let evidence = render_evidence(&mut store, &stored);
        let approved = store.approve_chat_gate(
            DecideChatApproval {
                approval_id,
                scope: DecisionScope::Once,
                decided_by: typed.to_owned(),
                evidence,
                note: None,
                decided_at: ts(6),
            },
            "test-flock",
        );
        assert!(approved.is_err(), "approve accepted typed actor {typed:?}");
        let evidence = render_evidence(&mut store, &stored);
        let denied = store.deny_chat_gate(
            DenyChatApproval {
                approval_id,
                decided_by: typed.to_owned(),
                evidence,
                note: None,
                decided_at: ts(6),
            },
            "test-flock",
        );
        assert!(denied.is_err(), "deny accepted typed actor {typed:?}");
    }
    // A refused decision leaves the gate pending and issues no grant.
    assert_eq!(store.pending_chat_approvals(session).unwrap().len(), 1);
    assert!(
        store
            .active_grants("test-flock", Some(session), ts(4))
            .unwrap()
            .is_empty()
    );

    // The authenticated uid still decides normally.
    let evidence = render_evidence(&mut store, &stored);
    let outcome = store
        .approve_chat_gate(
            DecideChatApproval {
                approval_id,
                scope: DecisionScope::Once,
                decided_by: actor(),
                evidence,
                note: None,
                decided_at: ts(7),
            },
            "test-flock",
        )
        .unwrap();
    assert_eq!(
        outcome.approval.state,
        sheeps_core::chat::GateState::Approved
    );
    assert!(outcome.grant.is_some());
}

#[test]
fn gate_denied_without_grant_and_gate_expired() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let session = new_session(&mut store, "mimosa", 1);
    let command =
        ActionCommand::new(ActionKind::Exec, vec!["deploy".into()], "/repo", Vec::new()).unwrap();
    let approval = ChatApproval::request(
        ChatApprovalId::from_ulid(Ulid::new()),
        session,
        None,
        command.clone(),
        RiskClass::Destructive,
        None,
        "policy-1",
        ts(2),
        600_000,
    )
    .unwrap();
    let approval_id = approval.id;
    let stored = store
        .request_chat_approval(
            NewChatApproval {
                approval,
                flock_id: "test-flock".into(),
            },
            ts(2),
        )
        .unwrap();
    let evidence = render_evidence(&mut store, &stored);
    let denied = store
        .deny_chat_gate(
            DenyChatApproval {
                approval_id,
                decided_by: actor(),
                evidence,
                note: Some("not now".into()),
                decided_at: ts(3),
            },
            "test-flock",
        )
        .unwrap();
    assert_eq!(denied.approval.state, sheeps_core::chat::GateState::Denied);
    assert!(denied.grant.is_none());
    assert!(
        store
            .active_grants("test-flock", Some(session), ts(4))
            .unwrap()
            .is_empty()
    );

    let second = ChatApproval::request(
        ChatApprovalId::from_ulid(Ulid::new()),
        session,
        None,
        command,
        RiskClass::Destructive,
        None,
        "policy-1",
        ts(5),
        1_000,
    )
    .unwrap();
    store
        .request_chat_approval(
            NewChatApproval {
                approval: second,
                flock_id: "test-flock".into(),
            },
            ts(5),
        )
        .unwrap();
    assert_eq!(store.expire_chat_approvals(ts(2_000)).unwrap(), 1);
    let pending = store.pending_chat_approvals(session).unwrap();
    assert!(pending.is_empty());
}

#[test]
fn grant_does_not_apply_to_changed_command() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let session = new_session(&mut store, "mimosa", 1);
    let command = ActionCommand::new(
        ActionKind::Exec,
        vec!["cargo".into(), "test".into()],
        "/repo",
        vec!["branch:fix".into()],
    )
    .unwrap();
    let approval = ChatApproval::request(
        ChatApprovalId::from_ulid(Ulid::new()),
        session,
        None,
        command.clone(),
        RiskClass::Network,
        None,
        "policy-1",
        ts(2),
        600_000,
    )
    .unwrap();
    let approval_id = approval.id;
    let stored = store
        .request_chat_approval(
            NewChatApproval {
                approval,
                flock_id: "test-flock".into(),
            },
            ts(2),
        )
        .unwrap();
    let evidence = render_evidence(&mut store, &stored);
    let outcome = store
        .approve_chat_gate(
            DecideChatApproval {
                approval_id,
                scope: DecisionScope::Flock,
                decided_by: actor(),
                evidence,
                note: None,
                decided_at: ts(3),
            },
            "test-flock",
        )
        .unwrap();
    let grant = outcome.grant.unwrap();
    let mut changed = command.clone();
    changed.paths.push("branch:main".into());
    assert!(!grant.matches(&changed, ts(4)));
    let mut moved = command;
    moved.cwd = "/other".into();
    assert!(!grant.matches(&moved, ts(4)));
}

#[test]
fn store_rejects_forbidden_transitions() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let session = new_session(&mut store, "mimosa", 1);
    let item = submit(&mut store, session, "run tests", 2);
    let request = store
        .chat_message_at_seq(session, 1)
        .unwrap()
        .expect("message");
    let early = TurnId::from_ulid(Ulid::new());
    let error = store
        .record_chat_dispatch(
            item,
            Turn::pending(early, session, request, item, 1, "n_early", ts(4)),
            ts(4 + 90_000),
            ts(4),
        )
        .unwrap_err();
    assert!(
        format!("{error}").contains("dispatching"),
        "dispatch before claim must be rejected: {error}"
    );
    assert_eq!(
        store.chat_queue_item(item).unwrap().state,
        QueueState::Queued
    );

    store.claim_chat_item(session, ts(5)).unwrap().unwrap();
    let turn = turn_for(&mut store, session, item, 6);
    let nonce = store.chat_turn(turn).unwrap().nonce;
    store
        .ack_chat_item(item, evidence(&nonce, 7), ts(7))
        .unwrap();
    for error in [
        store.fail_chat_item(item, "late", ts(8)).unwrap_err(),
        store.unknown_chat_item(item, "late", ts(8)).unwrap_err(),
    ] {
        assert!(
            format!("{error}").contains("terminal"),
            "terminal item must not move: {error}"
        );
    }
    assert_eq!(
        store.chat_queue_item(item).unwrap().state,
        QueueState::Acked
    );
}

#[test]
fn grant_is_consumed_once_by_a_turn() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let session = new_session(&mut store, "mimosa", 1);
    let item = submit(&mut store, session, "cargo test", 2);
    store.claim_chat_item(session, ts(3)).unwrap().unwrap();
    let turn = turn_for(&mut store, session, item, 4);
    let command = ActionCommand::new(
        ActionKind::Exec,
        vec!["cargo".into(), "test".into()],
        "/repo",
        Vec::new(),
    )
    .unwrap();
    let approval = ChatApproval::request(
        ChatApprovalId::from_ulid(Ulid::new()),
        session,
        Some(turn),
        command.clone(),
        RiskClass::Execute,
        None,
        "policy-1",
        ts(5),
        600_000,
    )
    .unwrap();
    let approval_id = approval.id;
    let stored = store
        .request_chat_approval(
            NewChatApproval {
                approval,
                flock_id: "test-flock".into(),
            },
            ts(5),
        )
        .unwrap();
    let evidence = render_evidence(&mut store, &stored);
    store
        .approve_chat_gate(
            DecideChatApproval {
                approval_id,
                scope: DecisionScope::Once,
                decided_by: actor(),
                evidence,
                note: None,
                decided_at: ts(6),
            },
            "test-flock",
        )
        .unwrap();
    assert_eq!(
        store
            .active_grants("test-flock", Some(session), ts(7))
            .unwrap()
            .len(),
        1
    );
    assert!(
        store
            .consume_grant_for("test-flock", session, &command, turn, ts(7))
            .unwrap()
            .is_some()
    );
    assert!(
        store
            .consume_grant_for("test-flock", session, &command, turn, ts(8))
            .unwrap()
            .is_none(),
        "a grant is single-use"
    );
    assert!(
        store
            .active_grants("test-flock", Some(session), ts(8))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn grant_consumption_requires_turn_session_and_flock_to_match() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);

    // Session A in test-flock, with an open turn and an approved once grant.
    let session_a = new_session(&mut store, "mimosa", 1);
    let item_a = submit(&mut store, session_a, "cargo test", 2);
    store.claim_chat_item(session_a, ts(3)).unwrap().unwrap();
    let turn_a = turn_for(&mut store, session_a, item_a, 4);
    let command = ActionCommand::new(
        ActionKind::Exec,
        vec!["cargo".into(), "test".into()],
        "/repo",
        Vec::new(),
    )
    .unwrap();
    let approval = ChatApproval::request(
        ChatApprovalId::from_ulid(Ulid::new()),
        session_a,
        Some(turn_a),
        command.clone(),
        RiskClass::Execute,
        None,
        "policy-1",
        ts(5),
        600_000,
    )
    .unwrap();
    let approval_id = approval.id;
    let stored = store
        .request_chat_approval(
            NewChatApproval {
                approval,
                flock_id: "test-flock".into(),
            },
            ts(5),
        )
        .unwrap();
    let evidence = render_evidence(&mut store, &stored);
    store
        .approve_chat_gate(
            DecideChatApproval {
                approval_id,
                scope: DecisionScope::Once,
                decided_by: actor(),
                evidence,
                note: None,
                decided_at: ts(6),
            },
            "test-flock",
        )
        .unwrap();

    // Session B, same flock, with its own open turn.
    let session_b = new_session(&mut store, "bison", 1);
    let item_b = submit(&mut store, session_b, "other", 2);
    store.claim_chat_item(session_b, ts(3)).unwrap().unwrap();
    let turn_b = turn_for(&mut store, session_b, item_b, 4);

    // A's grant must not be consumable against B's turn, even though the
    // caller passes session A and the flock is the same.
    assert!(
        store
            .consume_grant_for("test-flock", session_a, &command, turn_b, ts(7))
            .unwrap()
            .is_none(),
        "a turn from another session must not consume the grant"
    );
    assert!(
        store
            .active_grants_for_turn("test-flock", session_a, turn_b, ts(7))
            .unwrap()
            .is_empty(),
        "active_grants_for_turn must bind the turn to the session"
    );
    // The legitimate turn still consumes it.
    assert!(
        store
            .consume_grant_for("test-flock", session_a, &command, turn_a, ts(7))
            .unwrap()
            .is_some()
    );

    // A grant issued in one flock is not visible through another flock, even
    // with a session and turn that both belong to that other flock.
    let other_session = SessionId::from_ulid(Ulid::new());
    store
        .create_chat_session(NewChatSession {
            id: other_session,
            flock_id: "other-flock".into(),
            bot_id: "other".into(),
            title: "other flock".into(),
            adapter_id: "fake".into(),
            created_at: ts(1),
        })
        .unwrap();
    let other_item = submit(&mut store, other_session, "task", 2);
    store
        .claim_chat_item(other_session, ts(3))
        .unwrap()
        .unwrap();
    let other_turn = turn_for(&mut store, other_session, other_item, 4);
    // Approve another grant, this time in test-flock but consumed via other-flock.
    let approval2 = ChatApproval::request(
        ChatApprovalId::from_ulid(Ulid::new()),
        session_a,
        Some(turn_a),
        command.clone(),
        RiskClass::Execute,
        None,
        "policy-1",
        ts(5),
        600_000,
    )
    .unwrap();
    let approval2_id = approval2.id;
    let stored2 = store
        .request_chat_approval(
            NewChatApproval {
                approval: approval2,
                flock_id: "test-flock".into(),
            },
            ts(5),
        )
        .unwrap();
    let evidence2 = render_evidence(&mut store, &stored2);
    store
        .approve_chat_gate(
            DecideChatApproval {
                approval_id: approval2_id,
                scope: DecisionScope::Once,
                decided_by: actor(),
                evidence: evidence2,
                note: None,
                decided_at: ts(6),
            },
            "test-flock",
        )
        .unwrap();
    assert!(
        store
            .consume_grant_for("other-flock", other_session, &command, other_turn, ts(7))
            .unwrap()
            .is_none(),
        "a flock mismatch must not consume the grant"
    );
}

#[test]
fn thousand_items_in_fifty_sessions_keep_order() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let mut sessions = Vec::new();
    for index in 0..50 {
        let session = new_session(&mut store, &format!("bot-{index}"), 1);
        for item in 0_u64..20 {
            submit(&mut store, session, &format!("message {item}"), 2 + item);
        }
        sessions.push(session);
    }
    for (index, session) in sessions.iter().enumerate() {
        let claimed = store
            .claim_chat_item(*session, ts(10 + index as u64))
            .unwrap()
            .expect("one claim per session");
        assert_eq!(claimed.seq, 1);
        assert!(store.claim_chat_item(*session, ts(20)).unwrap().is_none());
        store.check_chat_consistency(*session).unwrap();
    }
    let page = store.chat_timeline(sessions[0], 0, 500).unwrap();
    assert_eq!(page.messages.len(), 20);
    let seqs: Vec<u64> = page.messages.iter().map(|message| message.seq).collect();
    let mut sorted = seqs.clone();
    sorted.sort_unstable();
    assert_eq!(seqs, sorted);
}

#[test]
fn draft_roundtrip_and_cursor_limit() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let session = new_session(&mut store, "mimosa", 1);
    store
        .save_chat_draft(session, "fix the retry", 4, ts(2))
        .unwrap();
    let draft = store.chat_draft(session).unwrap().unwrap();
    assert_eq!(draft.body, "fix the retry");
    assert_eq!(draft.cursor, 4);
    assert!(store.save_chat_draft(session, "small", 99, ts(3)).is_err());
}

#[test]
fn disconnected_session_does_not_dispatch() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let session = new_session(&mut store, "mimosa", 1);
    submit(&mut store, session, "run tests", 2);
    store
        .set_chat_connection(session, ChatConnection::Disconnected, ts(3))
        .unwrap();
    assert_eq!(
        store.get_chat_session(session).unwrap().state,
        SessionState::Disconnected
    );
    assert!(store.claim_chat_item(session, ts(4)).unwrap().is_none());
}

trait TextForTest {
    fn text_for_test(&self) -> String;
}

impl TextForTest for sheeps_store::ChatMessageRecord {
    fn text_for_test(&self) -> String {
        self.parts
            .iter()
            .filter_map(|part| match &part.part {
                Part::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[test]
fn closed_turn_rejects_new_outcome() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let session = new_session(&mut store, "mimosa", 1);
    let item = submit(&mut store, session, "run tests", 2);
    store.claim_chat_item(session, ts(3)).unwrap().unwrap();
    let turn = turn_for(&mut store, session, item, 4);
    store
        .finish_chat_turn(turn, TurnOutcome::Succeeded, Some(0), None, ts(5))
        .unwrap();
    assert!(
        store
            .finish_chat_turn(turn, TurnOutcome::Failed, None, None, ts(6))
            .is_err()
    );
}

fn turn_approval(
    store: &mut Store,
    session: SessionId,
    turn: TurnId,
    now: u64,
) -> (ChatApprovalId, ActionCommand) {
    let command = ActionCommand::new(
        ActionKind::Exec,
        vec!["cargo".into(), "test".into()],
        "/repo",
        Vec::new(),
    )
    .unwrap();
    let approval = ChatApproval::request(
        ChatApprovalId::from_ulid(Ulid::new()),
        session,
        Some(turn),
        command.clone(),
        RiskClass::Execute,
        None,
        "policy-1",
        ts(now),
        600_000,
    )
    .unwrap();
    let approval_id = approval.id;
    store
        .request_chat_approval(
            NewChatApproval {
                approval,
                flock_id: "test-flock".into(),
            },
            ts(now),
        )
        .unwrap();
    (approval_id, command)
}

#[test]
fn a_turn_grant_is_bound_and_only_its_turn_can_spend_it() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let session = new_session(&mut store, "mimosa", 1);
    let item = submit(&mut store, session, "cargo test", 2);
    store.claim_chat_item(session, ts(3)).unwrap().unwrap();
    let turn = turn_for(&mut store, session, item, 4);
    let (approval_id, command) = turn_approval(&mut store, session, turn, 5);
    let stored = store.chat_approval(approval_id).unwrap();
    let evidence = render_evidence(&mut store, &stored);
    let outcome = store
        .approve_chat_gate(
            DecideChatApproval {
                approval_id,
                scope: DecisionScope::Turn,
                decided_by: actor(),
                evidence,
                note: None,
                decided_at: ts(6),
            },
            "test-flock",
        )
        .unwrap();
    let grant = outcome.grant.unwrap();
    assert_eq!(grant.turn_id, Some(turn), "the grant records its binding");
    assert_eq!(grant.used_turn_id, None);

    let other = TurnId::from_ulid(Ulid::new());
    assert!(
        store
            .active_grants_for_turn("test-flock", session, other, ts(7))
            .unwrap()
            .is_empty(),
        "another turn must not even see a bound grant"
    );
    assert_eq!(
        store
            .active_grants_for_turn("test-flock", session, turn, ts(7))
            .unwrap()
            .len(),
        1
    );
    assert!(
        store
            .consume_grant_for("test-flock", session, &command, other, ts(7))
            .unwrap()
            .is_none(),
        "another turn cannot spend a bound grant"
    );
    let consumed = store
        .consume_grant_for("test-flock", session, &command, turn, ts(8))
        .unwrap()
        .expect("the bound turn can spend it");
    assert_eq!(consumed.used_turn_id, Some(turn));
}

#[test]
fn session_turn_bound_grant_rejects_another_existing_session_turn_pair() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);

    let grant_session = new_session(&mut store, "grant-owner", 1);
    let grant_item = submit(&mut store, grant_session, "cargo test", 2);
    store
        .claim_chat_item(grant_session, ts(3))
        .unwrap()
        .unwrap();
    let grant_turn = turn_for(&mut store, grant_session, grant_item, 4);
    let (approval_id, command) = turn_approval(&mut store, grant_session, grant_turn, 5);
    let approval = store.chat_approval(approval_id).unwrap();
    let evidence = render_evidence(&mut store, &approval);
    let grant = store
        .approve_chat_gate(
            DecideChatApproval {
                approval_id,
                scope: DecisionScope::Turn,
                decided_by: actor(),
                evidence,
                note: None,
                decided_at: ts(6),
            },
            "test-flock",
        )
        .unwrap()
        .grant
        .unwrap();
    assert_eq!(grant.session_id, grant_session);
    assert_eq!(grant.turn_id, Some(grant_turn));

    let caller_session = new_session(&mut store, "other-bot", 7);
    let caller_item = submit(&mut store, caller_session, "other action", 8);
    store
        .claim_chat_item(caller_session, ts(9))
        .unwrap()
        .unwrap();
    let caller_turn = turn_for(&mut store, caller_session, caller_item, 10);
    assert_ne!(caller_session, grant.session_id);
    assert_ne!(caller_turn, grant_turn);

    assert!(
        store
            .active_grants_for_turn("test-flock", caller_session, caller_turn, ts(11))
            .unwrap()
            .is_empty(),
        "a session/turn pair that differs from the grant cannot list it"
    );
    assert!(
        store
            .consume_grant_for("test-flock", caller_session, &command, caller_turn, ts(11))
            .unwrap()
            .is_none(),
        "a session/turn pair that differs from the grant cannot consume it"
    );
    assert_eq!(
        store
            .active_grants_for_turn("test-flock", grant_session, grant_turn, ts(12))
            .unwrap()
            .iter()
            .filter(|active| active.id == grant.id)
            .count(),
        1,
        "the mismatched consume must leave the original grant unused"
    );
}

#[test]
fn flock_grants_require_turn_session_and_flock_to_match_for_list_and_consume() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let owner_session = new_session(&mut store, "mimosa", 1);
    let item = submit(&mut store, owner_session, "cargo test", 2);
    store
        .claim_chat_item(owner_session, ts(3))
        .unwrap()
        .unwrap();
    let owner_turn = turn_for(&mut store, owner_session, item, 4);
    let (approval_id, command) = turn_approval(&mut store, owner_session, owner_turn, 5);
    let approval = store.chat_approval(approval_id).unwrap();
    let evidence = render_evidence(&mut store, &approval);
    let grant = store
        .approve_chat_gate(
            DecideChatApproval {
                approval_id,
                scope: DecisionScope::Flock,
                decided_by: actor(),
                evidence,
                note: None,
                decided_at: ts(6),
            },
            "test-flock",
        )
        .unwrap()
        .grant
        .unwrap();

    let other_session = new_session(&mut store, "other-bot", 7);
    let other_item = submit(&mut store, other_session, "other command", 8);
    store
        .claim_chat_item(other_session, ts(9))
        .unwrap()
        .unwrap();
    let other_turn = turn_for(&mut store, other_session, other_item, 10);

    assert!(
        store
            .active_grants_for_turn("test-flock", owner_session, other_turn, ts(11))
            .unwrap()
            .is_empty(),
        "an existing turn from another session cannot list a flock grant"
    );
    assert!(
        store
            .consume_grant_for("test-flock", owner_session, &command, other_turn, ts(11))
            .unwrap()
            .is_none(),
        "an existing turn from another session cannot consume the grant"
    );
    assert!(
        store
            .consume_grant_for("test-flock", other_session, &command, owner_turn, ts(11))
            .unwrap()
            .is_none(),
        "a session-divergent UPDATE ... RETURNING must not consume it"
    );

    let other_flock_session = SessionId::from_ulid(Ulid::new());
    store
        .create_chat_session(NewChatSession {
            id: other_flock_session,
            flock_id: "other-flock".to_owned(),
            bot_id: "other-flock-bot".to_owned(),
            title: "other flock".to_owned(),
            adapter_id: "fake".to_owned(),
            created_at: ts(12),
        })
        .unwrap();
    let foreign_item = submit(&mut store, other_flock_session, "foreign command", 13);
    store
        .claim_chat_item(other_flock_session, ts(14))
        .unwrap()
        .unwrap();
    let foreign_turn = turn_for(&mut store, other_flock_session, foreign_item, 15);
    assert!(
        store
            .active_grants_for_turn("test-flock", other_flock_session, foreign_turn, ts(16))
            .unwrap()
            .is_empty(),
        "a turn belonging to another flock cannot list grants"
    );
    assert!(
        store
            .consume_grant_for(
                "test-flock",
                other_flock_session,
                &command,
                foreign_turn,
                ts(16)
            )
            .unwrap()
            .is_none(),
        "a turn belonging to another flock cannot consume grants"
    );

    let still_active = store
        .active_grants_for_turn("test-flock", owner_session, owner_turn, ts(17))
        .unwrap();
    assert_eq!(still_active.len(), 1);
    assert_eq!(still_active[0].id, grant.id);
}

#[test]
fn once_grant_cannot_outlive_its_turn() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let session = new_session(&mut store, "mimosa", 1);
    let first_item = submit(&mut store, session, "first", 2);
    store.claim_chat_item(session, ts(3)).unwrap().unwrap();
    let first_turn = turn_for(&mut store, session, first_item, 4);
    let (approval_id, command) = turn_approval(&mut store, session, first_turn, 5);
    let stored = store.chat_approval(approval_id).unwrap();
    let render_proof = render_evidence(&mut store, &stored);
    let outcome = store
        .approve_chat_gate(
            DecideChatApproval {
                approval_id,
                scope: DecisionScope::Once,
                decided_by: actor(),
                evidence: render_proof,
                note: None,
                decided_at: ts(6),
            },
            "test-flock",
        )
        .unwrap();
    let grant = outcome.grant.unwrap();
    assert_eq!(grant.turn_id, Some(first_turn));

    let nonce = store.chat_turn(first_turn).unwrap().nonce;
    store
        .ack_chat_item(first_item, evidence(&nonce, 7), ts(7))
        .unwrap();
    store
        .finish_chat_turn(first_turn, TurnOutcome::Succeeded, Some(0), None, ts(8))
        .unwrap();
    assert!(
        store
            .active_grants("test-flock", Some(session), ts(9))
            .unwrap()
            .is_empty(),
        "turn end must revoke an unused once grant"
    );

    assert!(
        store
            .consume_grant_for("test-flock", session, &command, first_turn, ts(9))
            .unwrap()
            .is_none(),
        "a closed turn cannot spend its former grant"
    );
    let second_item = submit(&mut store, session, "second", 10);
    store.claim_chat_item(session, ts(11)).unwrap().unwrap();
    let second_turn = turn_for(&mut store, session, second_item, 12);
    assert!(
        store
            .consume_grant_for("test-flock", session, &command, second_turn, ts(13))
            .unwrap()
            .is_none(),
        "a later turn cannot spend a once grant from an earlier turn"
    );
    assert!(
        !store
            .chat_audit(100)
            .unwrap()
            .iter()
            .any(|row| row.kind == "grant.consumed"
                && row.subject["grant_id"] == grant.id.to_string()),
        "a rejected spend must not mutate or consume the grant"
    );
}

#[test]
fn ending_a_turn_cancels_the_gates_it_was_waiting_on() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let session = new_session(&mut store, "mimosa", 1);
    let item = submit(&mut store, session, "cargo test", 2);
    store.claim_chat_item(session, ts(3)).unwrap().unwrap();
    let turn = turn_for(&mut store, session, item, 4);
    let (approval_id, _) = turn_approval(&mut store, session, turn, 5);
    assert_eq!(
        store.get_chat_session(session).unwrap().state,
        SessionState::Gate
    );

    store
        .finish_chat_turn(
            turn,
            TurnOutcome::Unknown,
            None,
            Some("terminal_lost"),
            ts(6),
        )
        .unwrap();
    let cancelled = store.chat_approval(approval_id).unwrap();
    assert_eq!(cancelled.state, sheeps_core::chat::GateState::Cancelled);
    assert_eq!(
        cancelled.decision_note.as_deref(),
        Some("turn ended before decision")
    );
    assert_ne!(
        store.get_chat_session(session).unwrap().state,
        SessionState::Gate,
        "a cancelled gate no longer holds the session"
    );
}

#[test]
fn boot_reconciliation_cancels_gates_of_an_already_closed_turn() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let session = new_session(&mut store, "mimosa", 1);
    let item = submit(&mut store, session, "cargo test", 2);
    store.claim_chat_item(session, ts(3)).unwrap().unwrap();
    let turn = turn_for(&mut store, session, item, 4);
    store
        .finish_chat_turn(turn, TurnOutcome::Unknown, None, Some("crash"), ts(5))
        .unwrap();
    // Simulates a gate written before turn-end cancellation existed.
    let (approval_id, _) = turn_approval(&mut store, session, turn, 6);
    store.reconcile_chat(ts(7)).unwrap();
    let cancelled = store.chat_approval(approval_id).unwrap();
    assert_eq!(cancelled.state, sheeps_core::chat::GateState::Cancelled);
    assert_eq!(
        cancelled.decision_note.as_deref(),
        Some("turn already closed")
    );
}
