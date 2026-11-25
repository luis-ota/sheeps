//! Coordenador do chat: composição de store durável, política e adaptador.
//!
//! Ele é o único componente que escreve a fila. A TUI envia comandos e lê um
//! view model; nunca fala com o `hc` nem interpreta terminal.

use std::collections::HashSet;
use std::path::PathBuf;

use sheeps_core::chat::{
    ActionCommand, ChatAdapter, ChatApproval, ChatApprovalId, DecisionKey, FencePolicy, GateState,
    Manifest, MessageId, Origin, Part, PartId, PolicyOutcome, QueueState, RiskClass, SessionId,
    SessionState, TurnId, TurnObservation,
};
use sheeps_core::ports::{Clock, IdGenerator, UlidIdGenerator};
use sheeps_core::time::Timestamp;
use sheeps_store::Store;
use sheeps_store::chat_model::{
    ChatConnection, ChatSessionRecord, ChatTimelinePage, DecideChatApproval, DenyChatApproval,
    NewChatApproval, NewChatMessage, NewChatPart, NewChatSession, NewChatTurn, NewQueueItem,
    SubmitChatMessage,
};
use ulid::Ulid;

use super::view::{ChatSnapshot, ViewContext, build_snapshot};

const ACK_TIMEOUT_MS: u64 = 90_000;
const TURN_TIMEOUT_MS: u64 = 30 * 60 * 1_000;
const GATE_TTL_MS: u64 = 10 * 60 * 1_000;
const MAX_INFLIGHT_PER_FLOCK: usize = 4;
/// Health checks, deadline sweeps and turn polling are expensive (`hc` calls);
/// they run at most once per second while dispatch stays per tick.
const SWEEP_INTERVAL_MS: u64 = 1_000;

/// Configuração passada pela CLI.
#[derive(Debug, Clone)]
pub struct ChatOptions {
    pub bot: String,
    pub role: String,
    pub cwd: PathBuf,
    pub command: Vec<String>,
    pub flock_id: String,
    pub adapter_id: String,
    pub session: Option<String>,
    pub plain: bool,
}

/// Resultado de uma submissão do composer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubmitResult {
    Dispatched,
    Queued,
    Blocked(String),
    Empty,
}

/// Resultado de uma ação estruturada pedida pelo adaptador.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionGate {
    Gated(ChatApprovalId),
    Allowed(&'static str),
    Denied(&'static str),
}

#[derive(Debug, Default)]
struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Timestamp {
        let millis = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_millis() as u64)
            .unwrap_or(0);
        Timestamp::from_millis(millis)
    }
}

/// O coordenador vivo de uma sessão de chat.
pub struct ChatCoordinator {
    store: Store,
    adapter: Box<dyn ChatAdapter>,
    ids: Box<dyn IdGenerator>,
    clock: Box<dyn Clock>,
    flock_id: String,
    bot: String,
    role: String,
    cwd: PathBuf,
    command: Vec<String>,
    adapter_id: String,
    policy: FencePolicy,
    actor: String,
    session: SessionId,
    notice: Option<String>,
    waiting_notified: HashSet<TurnId>,
    metrics_manifest: Manifest,
    last_sweep: Option<Timestamp>,
}

impl ChatCoordinator {
    /// Abre o store real e usa o adaptador real já construído.
    pub fn open(
        options: ChatOptions,
        adapter: Box<dyn ChatAdapter>,
        store: Store,
    ) -> Result<Self, String> {
        let clock = SystemClock;
        let mut ids = UlidIdGenerator;
        let now = clock.now();
        let mut store = store;
        store
            .reconcile_chat(now)
            .map_err(|error| format!("chat reconcile: {error}"))?;
        store
            .expire_chat_approvals(now)
            .map_err(|error| format!("chat approvals: {error}"))?;

        let flock_id = options.flock_id.clone();
        let session = match options.session.as_deref() {
            Some(raw) => {
                let session = SessionId::parse(raw)
                    .map_err(|_| "invalid session id; expected sess_<ULID>".to_owned())?;
                let record = store
                    .get_chat_session(session)
                    .map_err(|error| format!("session: {error}"))?;
                if record.flock_id != flock_id {
                    return Err("session belongs to another flock".to_owned());
                }
                session
            }
            None => {
                let existing = store
                    .list_chat_sessions(&flock_id)
                    .map_err(|error| format!("sessions: {error}"))?;
                match existing
                    .iter()
                    .find(|record| record.bot_id == options.bot && record.archived_at.is_none())
                {
                    Some(record) => record.id,
                    None => {
                        let id = ids
                            .session_id()
                            .map_err(|_| "id generation failed".to_owned())?;
                        store
                            .create_chat_session(NewChatSession {
                                id,
                                flock_id: flock_id.clone(),
                                bot_id: options.bot.clone(),
                                title: format!("chat with {}", options.bot),
                                adapter_id: options.adapter_id.clone(),
                                created_at: now,
                            })
                            .map_err(|error| format!("create session: {error}"))?;
                        id
                    }
                }
            }
        };

        let actor = std::env::var("USER")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| "local".to_owned());
        let mut coordinator = Self {
            store,
            adapter,
            ids: Box::new(ids),
            clock: Box::new(clock),
            flock_id,
            bot: options.bot,
            role: options.role,
            cwd: options.cwd,
            command: options.command,
            adapter_id: options.adapter_id,
            policy: FencePolicy::restrictive("policy-1"),
            actor,
            session,
            notice: None,
            waiting_notified: HashSet::new(),
            metrics_manifest: Manifest::minimal("stub"),
            last_sweep: None,
        };
        coordinator.metrics_manifest = coordinator.adapter.manifest().clone();
        coordinator.refresh_health();
        Ok(coordinator)
    }

    pub fn session(&self) -> SessionId {
        self.session
    }

    pub fn flock_id(&self) -> &str {
        &self.flock_id
    }

    pub fn actor(&self) -> &str {
        &self.actor
    }

    pub fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    pub fn set_notice(&mut self, notice: impl Into<String>) {
        self.notice = Some(notice.into());
    }

    pub fn clear_notice(&mut self) {
        self.notice = None;
    }

    fn now(&self) -> Timestamp {
        self.clock.now()
    }

    fn system_message(&mut self, text: &str, turn: Option<TurnId>) -> Result<(), String> {
        let message_id: MessageId = self
            .ids
            .message_id()
            .map_err(|_| "id generation failed".to_owned())?;
        let part_id: PartId = self
            .ids
            .part_id()
            .map_err(|_| "id generation failed".to_owned())?;
        let now = self.now();
        self.store
            .append_chat_message(
                self.session,
                NewChatMessage {
                    id: message_id,
                    turn_id: turn,
                    origin: Origin::System,
                    author_id: None,
                    reply_to: None,
                    parts: vec![NewChatPart {
                        id: part_id,
                        ordinal: 0,
                        part: Part::System {
                            text: text.to_owned(),
                        },
                    }],
                    created_at: now,
                },
                now,
            )
            .map_err(|error| format!("append message: {error}"))?;
        Ok(())
    }

    /// Troca a sessão ativa dentro do mesmo flock.
    pub fn switch_session(&mut self, session: SessionId) -> Result<(), String> {
        let record = self
            .store
            .get_chat_session(session)
            .map_err(|error| format!("session: {error}"))?;
        if record.flock_id != self.flock_id {
            return Err("session belongs to another flock".to_owned());
        }
        self.session = session;
        self.waiting_notified.clear();
        Ok(())
    }

    /// Sessões do flock, mais recentes primeiro.
    pub fn sessions(&mut self) -> Result<Vec<ChatSessionRecord>, String> {
        self.store
            .list_chat_sessions(&self.flock_id)
            .map_err(|error| format!("sessions: {error}"))
    }

    /// Submete uma mensagem. `force_queue` corresponde a `ctrl+enter`.
    pub fn submit(&mut self, text: &str, force_queue: bool) -> Result<SubmitResult, String> {
        let body = text.trim();
        if body.is_empty() {
            return Ok(SubmitResult::Empty);
        }
        if body.len() > 65_536 {
            return Ok(SubmitResult::Blocked(
                "message exceeds 65536 bytes".to_owned(),
            ));
        }
        let record = self
            .store
            .get_chat_session(self.session)
            .map_err(|error| format!("session: {error}"))?;
        if self
            .store
            .visible_chat_gate(self.session)
            .map_err(|error| format!("gate: {error}"))?
            .is_some()
        {
            return Ok(SubmitResult::Blocked("resolve the gate".to_owned()));
        }
        if record.archived_at.is_some() {
            return Ok(SubmitResult::Blocked("session archived".to_owned()));
        }
        if record.paused {
            return Ok(SubmitResult::Blocked("session paused".to_owned()));
        }
        if record.connection == ChatConnection::Disconnected && !force_queue {
            return Ok(SubmitResult::Blocked(
                "adapter disconnected; ctrl+enter queues".to_owned(),
            ));
        }

        let queued_only = force_queue || record.state == SessionState::Working;
        let now = self.now();
        let message_id = self
            .ids
            .message_id()
            .map_err(|_| "id generation failed".to_owned())?;
        let part_id = self
            .ids
            .part_id()
            .map_err(|_| "id generation failed".to_owned())?;
        let item_id = self
            .ids
            .queue_item_id()
            .map_err(|_| "id generation failed".to_owned())?;
        let submission = SubmitChatMessage {
            session_id: self.session,
            message: NewChatMessage {
                id: message_id,
                turn_id: None,
                origin: Origin::Human,
                author_id: Some(self.actor.clone()),
                reply_to: None,
                parts: vec![NewChatPart {
                    id: part_id,
                    ordinal: 0,
                    part: Part::Text {
                        text: body.to_owned(),
                        markdown: true,
                    },
                }],
                created_at: now,
            },
            queue: Some(NewQueueItem {
                id: item_id,
                body: body.to_owned(),
                created_at: now,
                retry_of: None,
            }),
        };
        self.store
            .submit_chat_message(submission, now)
            .map_err(|error| format!("submit: {error}"))?;
        self.store
            .save_chat_draft(self.session, "", 0, now)
            .map_err(|error| format!("draft: {error}"))?;
        if !queued_only {
            self.tick()?;
        }
        let item = self
            .store
            .chat_queue_item(item_id)
            .map_err(|error| format!("queue: {error}"))?;
        if matches!(item.state, QueueState::Queued) {
            Ok(SubmitResult::Queued)
        } else {
            Ok(SubmitResult::Dispatched)
        }
    }

    /// Salva o rascunho; a UI chama em edições e ao sair.
    pub fn save_draft(&mut self, body: &str, cursor: usize) {
        let now = self.now();
        if let Err(error) = self.store.save_chat_draft(self.session, body, cursor, now) {
            self.notice = Some(format!("draft: {error}"));
        }
    }

    /// Rascunho persistido da sessão.
    pub fn draft(&mut self) -> Result<Option<sheeps_store::ChatDraftRecord>, String> {
        self.store
            .chat_draft(self.session)
            .map_err(|error| format!("draft: {error}"))
    }

    /// Tick do coordenador: prazos, saúde, gates, dispatch e turnos.
    pub fn tick(&mut self) -> Result<(), String> {
        let now = self.now();
        let sweep_due = self.last_sweep.is_none_or(|last| {
            now.as_millis().saturating_sub(last.as_millis()) >= SWEEP_INTERVAL_MS
        });
        if sweep_due {
            self.store
                .expire_chat_deadlines(now)
                .map_err(|error| format!("deadlines: {error}"))?;
            self.store
                .expire_chat_approvals(now)
                .map_err(|error| format!("gate expiry: {error}"))?;
            self.refresh_health();
            self.collect_requested_actions()?;
            self.poll_turns(now)?;
            self.last_sweep = Some(now);
        }
        self.dispatch(now)?;
        Ok(())
    }

    fn refresh_health(&mut self) {
        let sessions = match self.store.list_chat_sessions(&self.flock_id) {
            Ok(sessions) => sessions,
            Err(error) => {
                self.notice = Some(format!("sessions: {error}"));
                return;
            }
        };
        let health = self.adapter.health();
        let now = self.now();
        match health {
            sheeps_core::chat::AdapterHealth::Ready { .. } => {
                self.notice = None;
                for session in sessions {
                    if session.connection != ChatConnection::Ok {
                        let _ = self
                            .store
                            .set_chat_connection(session.id, ChatConnection::Ok, now);
                    }
                }
            }
            sheeps_core::chat::AdapterHealth::Unavailable { class, message } => {
                self.notice = Some(format!("adapter unavailable ({class:?}): {message}"));
                for session in sessions {
                    if session.connection != ChatConnection::Disconnected {
                        let _ = self.store.set_chat_connection(
                            session.id,
                            ChatConnection::Disconnected,
                            now,
                        );
                    }
                }
            }
        }
    }

    fn collect_requested_actions(&mut self) -> Result<(), String> {
        let actions = self.adapter.take_requested_actions();
        for action in actions {
            let _ = self.request_action(action.command, action.risk)?;
        }
        Ok(())
    }

    /// Avalia uma ação estruturada e cria gate quando a política exige.
    pub fn request_action(
        &mut self,
        command: ActionCommand,
        risk: RiskClass,
    ) -> Result<ActionGate, String> {
        let now = self.now();
        let grants = self
            .store
            .active_grants(&self.flock_id, Some(self.session), now)
            .map_err(|error| format!("grants: {error}"))?;
        let context = sheeps_core::chat::policy::Evaluation {
            adapter_compatible: true,
            inside_fence: true,
            grants: &grants,
        };
        let outcome =
            sheeps_core::chat::policy::evaluate(&command, risk, &context, &self.policy, now);
        match outcome {
            PolicyOutcome::Deny { reason } => {
                self.store
                    .record_chat_policy_denial(
                        self.session,
                        &command,
                        risk,
                        reason,
                        &self.policy.version,
                        now,
                    )
                    .map_err(|error| format!("audit: {error}"))?;
                self.system_message(&format!("action denied by policy: {reason}"), None)?;
                Ok(ActionGate::Denied(reason))
            }
            PolicyOutcome::Allow { reason } => {
                self.system_message(&format!("action allowed by policy: {reason}"), None)?;
                Ok(ActionGate::Allowed(reason))
            }
            PolicyOutcome::Gate { risk } => {
                let approval_id = self
                    .ids
                    .chat_approval_id()
                    .map_err(|_| "id generation failed".to_owned())?;
                let turn = self
                    .store
                    .running_chat_turn(self.session)
                    .map_err(|error| format!("turn: {error}"))?
                    .map(|turn| turn.id);
                let approval = ChatApproval::request(
                    approval_id,
                    self.session,
                    turn,
                    command,
                    risk,
                    None,
                    &self.policy.version,
                    now,
                    GATE_TTL_MS,
                )
                .map_err(|error| format!("gate request: {error}"))?;
                self.store
                    .request_chat_approval(
                        NewChatApproval {
                            approval,
                            flock_id: self.flock_id.clone(),
                        },
                        now,
                    )
                    .map_err(|error| format!("request approval: {error}"))?;
                Ok(ActionGate::Gated(approval_id))
            }
        }
    }

    fn poll_turns(&mut self, now: Timestamp) -> Result<(), String> {
        let sessions = self
            .store
            .list_chat_sessions(&self.flock_id)
            .map_err(|error| format!("sessions: {error}"))?;
        for session in sessions {
            let Some(turn) = self
                .store
                .running_chat_turn(session.id)
                .map_err(|error| format!("turn: {error}"))?
            else {
                continue;
            };
            let binding = session
                .terminal_binding
                .as_ref()
                .and_then(|value| serde_json::from_value(value.clone()).ok());
            let observation = match binding {
                Some(binding) => self.adapter.observe(&binding, &turn.nonce),
                None => TurnObservation::Unknown,
            };
            let timed_out = turn.started_at.is_some_and(|started| {
                now.as_millis().saturating_sub(started.as_millis()) > TURN_TIMEOUT_MS
            });
            let previous_session = self.session;
            self.session = session.id;
            let result = match observation {
                TurnObservation::Succeeded => {
                    self.finish_turn(turn.id, sheeps_store::TurnOutcome::Succeeded, None, None)
                }
                TurnObservation::Failed => self.finish_turn(
                    turn.id,
                    sheeps_store::TurnOutcome::Failed,
                    None,
                    Some("adapter_failed"),
                ),
                TurnObservation::Cancelled => {
                    self.finish_turn(turn.id, sheeps_store::TurnOutcome::Cancelled, None, None)
                }
                TurnObservation::Exited { code } => self.finish_turn(
                    turn.id,
                    sheeps_store::TurnOutcome::Unknown,
                    code,
                    Some("exit_without_outcome"),
                ),
                TurnObservation::Lost => {
                    let _ = self.store.set_chat_connection(
                        session.id,
                        ChatConnection::Disconnected,
                        now,
                    );
                    self.finish_turn(
                        turn.id,
                        sheeps_store::TurnOutcome::Unknown,
                        None,
                        Some("terminal_lost"),
                    )
                }
                TurnObservation::WaitingHuman => {
                    if self.waiting_notified.insert(turn.id) {
                        self.system_message(
                            "waiting for you in the terminal; attach to answer",
                            Some(turn.id),
                        )
                    } else {
                        Ok(())
                    }
                }
                TurnObservation::Running | TurnObservation::Unknown if timed_out => self
                    .finish_turn(
                        turn.id,
                        sheeps_store::TurnOutcome::Unknown,
                        None,
                        Some("turn_timeout"),
                    ),
                TurnObservation::Running | TurnObservation::Unknown => {
                    // Deadline de ack não confirma nada; apenas não inventa.
                    Ok(())
                }
            };
            self.session = previous_session;
            result?;
        }
        Ok(())
    }

    fn finish_turn(
        &mut self,
        turn: TurnId,
        outcome: sheeps_store::TurnOutcome,
        exit_code: Option<i32>,
        error_class: Option<&'static str>,
    ) -> Result<(), String> {
        let now = self.now();
        self.store
            .finish_chat_turn(turn, outcome, exit_code, error_class, now)
            .map_err(|error| format!("finish turn: {error}"))?;
        let text = match outcome {
            sheeps_store::TurnOutcome::Succeeded => "turn completed by the adapter",
            sheeps_store::TurnOutcome::Failed => "turn failed by the adapter",
            sheeps_store::TurnOutcome::Cancelled => "turn cancelled",
            sheeps_store::TurnOutcome::Unknown => {
                "turn outcome unknown; the adapter did not confirm completion"
            }
        };
        self.system_message(text, Some(turn))
    }

    fn dispatch(&mut self, now: Timestamp) -> Result<(), String> {
        let sessions = self
            .store
            .list_chat_sessions(&self.flock_id)
            .map_err(|error| format!("sessions: {error}"))?;
        let mut sends = 0_usize;
        for session in sessions {
            if sends >= MAX_INFLIGHT_PER_FLOCK {
                break;
            }
            let previous = self.session;
            self.session = session.id;
            let result = self.dispatch_one(&session, now);
            self.session = previous;
            if result? {
                sends += 1;
            }
        }
        Ok(())
    }

    fn dispatch_one(
        &mut self,
        session: &ChatSessionRecord,
        now: Timestamp,
    ) -> Result<bool, String> {
        let Some(item) = self
            .store
            .claim_chat_item(session.id, now)
            .map_err(|error| format!("claim: {error}"))?
        else {
            return Ok(false);
        };
        let message = self
            .store
            .chat_message_at_seq(session.id, item.seq)
            .map_err(|error| format!("message: {error}"))?;
        let Some(request_message_id) = message else {
            self.store
                .fail_chat_item(item.id, "missing_message", now)
                .map_err(|error| format!("fail item: {error}"))?;
            return Ok(false);
        };
        let previous_binding: Option<sheeps_core::chat::TerminalBinding> = session
            .terminal_binding
            .as_ref()
            .and_then(|value| serde_json::from_value(value.clone()).ok());
        let requested_generation = previous_binding
            .as_ref()
            .map(|binding| binding.generation.max(1))
            .unwrap_or(1);
        let binding = match self
            .adapter
            .ensure_terminal(sheeps_core::chat::EnsureTerminalRequest {
                session_id: session.id,
                bot_id: session.bot_id.clone(),
                flock_id: self.flock_id.clone(),
                generation: requested_generation,
                argv: self.command.clone(),
                cwd: self.cwd.display().to_string(),
            }) {
            Ok(binding) => binding,
            Err(error) => {
                let class = format!("{:?}", error.class).to_ascii_lowercase();
                self.store
                    .fail_chat_item(item.id, &class, now)
                    .map_err(|store_error| format!("fail item: {store_error}"))?;
                let connection = match error.class {
                    sheeps_core::chat::AdapterErrorClass::TerminalLost
                    | sheeps_core::chat::AdapterErrorClass::Transport => {
                        ChatConnection::Disconnected
                    }
                    _ => ChatConnection::Unknown,
                };
                let _ = self.store.set_chat_connection(session.id, connection, now);
                self.notice = Some(format!("terminal unavailable: {}", error.message));
                self.system_message(&format!("delivery failed: {class}"), None)?;
                return Ok(false);
            }
        };
        let generation = match &previous_binding {
            Some(previous) if previous.terminal_id != binding.terminal_id => {
                previous.generation.saturating_add(1)
            }
            Some(previous) => previous.generation.max(1),
            None => 1,
        };
        let binding = sheeps_core::chat::TerminalBinding {
            generation,
            ..binding
        };
        self.store
            .set_chat_binding(
                session.id,
                Some(&binding),
                generation,
                ChatConnection::Ok,
                now,
            )
            .map_err(|error| format!("binding: {error}"))?;
        let turn_id: TurnId = self
            .ids
            .turn_id()
            .map_err(|_| "id generation failed".to_owned())?;
        let nonce = format!("n_{}", Ulid::new());
        let deadline = Timestamp::from_millis(now.as_millis().saturating_add(ACK_TIMEOUT_MS));
        let turn = NewChatTurn {
            id: turn_id,
            session_id: session.id,
            request_message_id,
            queue_item_id: item.id,
            attempt: item.dispatch_attempts.max(1),
            nonce: nonce.clone(),
            created_at: now,
        };
        let (_, _turn_record) = self
            .store
            .record_chat_dispatch(item.id, turn, deadline, now)
            .map_err(|error| format!("dispatch: {error}"))?;
        let envelope = sheeps_core::chat::DeliveryEnvelope {
            queue_item_id: item.id,
            nonce,
            text: item.body.clone(),
            turn_id,
            session_id: session.id,
        };
        let receipt = self.adapter.send(&binding, &envelope);
        match receipt {
            sheeps_core::chat::DeliveryReceipt::Accepted { evidence } => {
                self.store
                    .ack_chat_item(item.id, evidence, now)
                    .map_err(|error| format!("ack: {error}"))?;
            }
            sheeps_core::chat::DeliveryReceipt::Ambiguous { class } => {
                self.store
                    .unknown_chat_item(item.id, &format!("{class:?}"), now)
                    .map_err(|error| format!("unknown: {error}"))?;
                self.system_message(
                    "delivery unknown: the adapter did not confirm the start",
                    Some(turn_id),
                )?;
            }
            sheeps_core::chat::DeliveryReceipt::Rejected { class } => {
                self.store
                    .fail_chat_item(item.id, &format!("{class:?}"), now)
                    .map_err(|error| format!("fail: {error}"))?;
                self.system_message("delivery failed before acceptance", Some(turn_id))?;
            }
        }
        Ok(true)
    }

    /// Requests interruption of the current turn or cancels the next queued item.
    pub fn cancel(&mut self) -> Result<(), String> {
        let now = self.now();
        let record = self
            .store
            .get_chat_session(self.session)
            .map_err(|error| format!("session: {error}"))?;
        let binding: Option<sheeps_core::chat::TerminalBinding> = record
            .terminal_binding
            .as_ref()
            .and_then(|value| serde_json::from_value(value.clone()).ok());
        if let Some(turn) = self
            .store
            .running_chat_turn(self.session)
            .map_err(|error| format!("turn: {error}"))?
        {
            let item = self
                .store
                .chat_queue_item(turn.queue_item_id)
                .map_err(|error| format!("queue: {error}"))?;
            if matches!(
                item.state,
                QueueState::Queued | QueueState::Dispatching | QueueState::Dispatched
            ) {
                self.store
                    .cancel_chat_item(turn.queue_item_id, &self.actor, false, now)
                    .map_err(|error| format!("cancel request: {error}"))?;
            }
            let binding = binding.as_ref().ok_or("terminal binding unavailable")?;
            self.adapter
                .interrupt(binding)
                .map_err(|error| format!("interrupt: {error:?}"))?;
            return Ok(());
        }
        let items = self
            .store
            .chat_queue(self.session)
            .map_err(|error| format!("queue: {error}"))?;
        if let Some(item) = items.iter().find(|item| item.state == QueueState::Queued) {
            self.store
                .cancel_chat_item(item.id, &self.actor, false, now)
                .map_err(|error| format!("cancel: {error}"))?;
            return Ok(());
        }
        Ok(())
    }

    /// Decides only the gate whose complete command was rendered.
    pub fn decide(&mut self, key: DecisionKey, visible_gate: &str) -> Result<(), String> {
        let Some(gate) = self
            .store
            .visible_chat_gate(self.session)
            .map_err(|error| format!("gate: {error}"))?
        else {
            return Err("no gate pending".to_owned());
        };
        if gate.id.to_string() != visible_gate {
            return Err("gate changed; review the command before deciding".to_owned());
        }
        let now = self.now();
        match key.scope() {
            Some(scope) => {
                let outcome = self
                    .store
                    .approve_chat_gate(
                        DecideChatApproval {
                            approval_id: gate.id,
                            scope,
                            decided_by: self.actor.clone(),
                            command_visible: true,
                            note: None,
                            decided_at: now,
                        },
                        &self.flock_id,
                    )
                    .map_err(|error| format!("approve: {error}"))?;
                let _ = outcome;
                self.system_message(&format!("approved {} by you", scope.word()), gate.turn_id)?;
            }
            None => {
                self.store
                    .deny_chat_gate(DenyChatApproval {
                        approval_id: gate.id,
                        decided_by: self.actor.clone(),
                        command_visible: true,
                        note: None,
                        decided_at: now,
                    })
                    .map_err(|error| format!("deny: {error}"))?;
                self.system_message("denied by you", gate.turn_id)?;
            }
        }
        self.tick()
    }

    /// Snapshot para a TUI. Falha de leitura é um erro explícito.
    pub fn snapshot(&mut self) -> Result<ChatSnapshot, String> {
        let now = self.now();
        build_snapshot(
            &mut self.store,
            self.session,
            now,
            &ViewContext {
                flock_id: &self.flock_id,
                manifest: &self.metrics_manifest,
                policy_version: &self.policy.version,
                role: &self.role,
            },
        )
        .map_err(|error| format!("view: {error}"))
    }

    /// Última página da timeline, para carregar mensagens antigas.
    pub fn timeline(&mut self, after_seq: u64, limit: u32) -> Result<ChatTimelinePage, String> {
        self.store
            .chat_timeline(self.session, after_seq, limit)
            .map_err(|error| format!("timeline: {error}"))
    }

    /// Gates pendentes (contagem e detalhe para `/diag`).
    pub fn pending_gates(&mut self) -> Result<Vec<ChatApproval>, String> {
        self.store
            .pending_chat_approvals(self.session)
            .map_err(|error| format!("gates: {error}"))
    }

    /// Estado do gate para diagnóstico.
    pub fn gate_state(&mut self, id: ChatApprovalId) -> Result<GateState, String> {
        self.store
            .chat_approval(id)
            .map(|approval| approval.state)
            .map_err(|error| format!("gate: {error}"))
    }

    /// Manifesto do adaptador (para `/diag`).
    pub fn manifest(&self) -> &Manifest {
        self.adapter.manifest()
    }

    /// Id do adaptador configurado.
    pub fn adapter_id(&self) -> &str {
        &self.adapter_id
    }

    /// Alvo do bot, para o header.
    pub fn bot(&self) -> &str {
        &self.bot
    }

    pub fn role(&self) -> &str {
        &self.role
    }
}
