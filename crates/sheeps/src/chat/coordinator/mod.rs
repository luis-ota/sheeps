//! Chat coordinator: composition of the durable store, policy and adapter.
//!
//! It is the only component that writes the queue. The TUI sends commands and
//! reads a view model; it never talks to `hc` nor interprets a terminal.

mod actions;
mod delivery;
mod gates;
mod health;
mod turns;

use std::collections::HashSet;
use std::path::PathBuf;

use sheeps_core::accounts::{AutoContinueChoice, should_auto_continue};
use sheeps_core::chat::{
    ChatApproval, ChatApprovalId, Fence, FencePolicy, GateState, Manifest, MessageId, Origin, Part,
    PartId, QueueState, SessionId, SessionState, TrustedExecutables, TurnId,
};
use sheeps_core::ports::{Clock, IdGenerator, UlidIdGenerator};
use sheeps_core::time::Timestamp;
use sheeps_store::chat_model::{
    ChatConnection, ChatSessionRecord, ChatTimelinePage, NewChatMessage, NewChatPart,
    NewChatSession, NewQueueItem, SubmitChatMessage,
};
use sheeps_store::{SetWaitAutoContinue, Store};

use super::view::{AutoContinuePromptView, ChatSnapshot, ViewContext, build_snapshot};
use actions::ActiveActionPolicy;

#[allow(unused_imports)]
pub use actions::{ActionPolicy, ActionRule};

pub(crate) const ACK_TIMEOUT_MS: u64 = 90_000;
pub(crate) const TURN_TIMEOUT_MS: u64 = 30 * 60 * 1_000;
pub(crate) const GATE_TTL_MS: u64 = 10 * 60 * 1_000;
pub(crate) const MAX_INFLIGHT_PER_FLOCK: usize = 4;
/// Health checks, deadline sweeps and turn polling are expensive (`hc` calls);
/// they run at most once per second while dispatch stays per tick.
pub(crate) const SWEEP_INTERVAL_MS: u64 = 1_000;

/// Configuration passed by the CLI.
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
    /// Operator-authored allowlist. Absent means no action mediation at all.
    pub action_policy: Option<ActionPolicy>,
}

/// Result of a composer submission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubmitResult {
    Dispatched,
    Queued,
    Blocked(String),
    Empty,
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

/// Local decision maker identity, taken from the effective uid syscall.
///
/// There is no `$USER` or `/proc` fallback. If the platform cannot provide an
/// effective uid, decisions fail closed instead of using a placeholder actor.
fn real_actor() -> Result<String, &'static str> {
    #[cfg(unix)]
    {
        Ok(format!("uid:{}", rustix::process::geteuid().as_raw()))
    }
    #[cfg(not(unix))]
    {
        Err("effective uid is unavailable on this platform")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PendingAutoContinuePrompt {
    session: SessionId,
    bot: String,
    limit: String,
    ticket_id: Option<String>,
}

/// Detects a 5h, weekly, or tool/engine rate/quota limit in adapter or tool output.
pub fn detect_rate_limit_label(text: &str) -> Option<&'static str> {
    let lower = text.to_ascii_lowercase();
    let mentions_limit = lower.contains("limit")
        || lower.contains("quota")
        || lower.contains("rate")
        || lower.contains("reset")
        || lower.contains("exceeded");
    if (lower.contains("5h") || lower.contains("5-hour") || lower.contains("5 hour"))
        && mentions_limit
    {
        return Some("5h limit");
    }
    if lower.contains("weekly") && mentions_limit {
        return Some("weekly limit");
    }
    if lower.contains("rate limit")
        || lower.contains("rate_limit")
        || lower.contains("too many requests")
        || lower.contains("429")
        || lower.contains("quota exceeded")
        || lower.contains("quota limit")
        || lower.contains("usage limit")
    {
        return Some("rate limit");
    }
    None
}

/// The live coordinator of one chat session.
pub struct ChatCoordinator {
    store: Store,
    adapter: Box<dyn sheeps_core::chat::ChatAdapter>,
    ids: Box<dyn IdGenerator>,
    clock: Box<dyn Clock>,
    flock_id: String,
    bot: String,
    role: String,
    cwd: PathBuf,
    command: Vec<String>,
    adapter_id: String,
    policy: FencePolicy,
    fence: Fence,
    executables: TrustedExecutables,
    actor: Result<String, &'static str>,
    /// The loaded policy is kept even when unconfirmed, so a human can confirm
    /// it without reloading the file. It never enables behavior on its own.
    action_policy: Option<ActionPolicy>,
    action_policy_active: bool,
    pending_action_policy_confirmation: Option<(String, String, bool, Option<i64>)>,
    session: SessionId,
    notice: Option<String>,
    waiting_notified: HashSet<TurnId>,
    metrics_manifest: Manifest,
    last_sweep: Option<Timestamp>,
    config_path: Option<PathBuf>,
    auto_continue_once_sessions: HashSet<SessionId>,
    pending_auto_continue: Option<PendingAutoContinuePrompt>,
}

impl ChatCoordinator {
    /// Opens the real store and uses the adapter already built.
    pub fn open(
        options: ChatOptions,
        adapter: Box<dyn sheeps_core::chat::ChatAdapter>,
        store: Store,
    ) -> Result<Self, String> {
        sheeps_core::chat::validate_flock_id(&options.flock_id)
            .map_err(|error| format!("flock id: {error}"))?;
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

        // Pin the sheep's registered identity while the session is opened. The
        // lookup is by the session's own display name, which equals `--bot` on
        // the name path. An unregistered or archived name pins nothing and the
        // session runs as before, with no canvas identity.
        let session_name = store
            .get_chat_session(session)
            .map_err(|error| format!("session: {error}"))?
            .bot_id;
        if let Some(sheep) = store
            .active_bot_id_by_name(&session_name)
            .map_err(|error| format!("sheep identity: {error}"))?
        {
            store
                .pin_chat_sheep_bot_id(session, sheep)
                .map_err(|error| format!("sheep identity: {error}"))?;
        }

        let cwd = options
            .cwd
            .canonicalize()
            .map_err(|error| format!("working directory: {error}"))?;
        let executables = TrustedExecutables::system()
            .map_err(|error| format!("trusted executables: {error}"))?;
        let fence = Fence::new(cwd.display().to_string(), executables.clone())
            .map_err(|error| format!("fence: {error}"))?;
        let actor = real_actor();
        let policy_file = options.action_policy.clone();
        let bot = options.bot.clone();
        let active_policy = ActiveActionPolicy::prepare(
            &mut store,
            policy_file.clone(),
            &flock_id,
            &bot,
            actor.as_deref().ok(),
            &executables,
            now,
        )?;
        let policy = active_policy
            .as_ref()
            .map(|active| active.fence_policy.clone())
            .unwrap_or_else(|| FencePolicy::restrictive("policy-1", executables.clone()));
        let mut coordinator = Self {
            store,
            adapter,
            ids: Box::new(ids),
            clock: Box::new(clock),
            flock_id,
            bot,
            role: options.role,
            cwd,
            command: options.command,
            adapter_id: options.adapter_id,
            policy,
            fence,
            executables,
            actor,
            action_policy: policy_file,
            action_policy_active: active_policy.is_some(),
            pending_action_policy_confirmation: None,
            session,
            notice: None,
            waiting_notified: HashSet::new(),
            metrics_manifest: Manifest::minimal("stub"),
            last_sweep: None,
            config_path: crate::config_store::config_file(),
            auto_continue_once_sessions: HashSet::new(),
            pending_auto_continue: None,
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

    pub fn actor(&self) -> Result<&str, &'static str> {
        self.actor
            .as_ref()
            .map(String::as_str)
            .map_err(|reason| *reason)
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

    pub(crate) fn now(&self) -> Timestamp {
        self.clock.now()
    }

    pub(crate) fn system_message(
        &mut self,
        text: &str,
        turn: Option<TurnId>,
    ) -> Result<(), String> {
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

    /// Switches the active session inside the same flock.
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

    /// Sessions of the flock, newest first.
    pub fn sessions(&mut self) -> Result<Vec<ChatSessionRecord>, String> {
        self.store
            .list_chat_sessions(&self.flock_id)
            .map_err(|error| format!("sessions: {error}"))
    }

    /// Submits a message. `force_queue` corresponds to `ctrl+enter`.
    ///
    /// A pending gate is a queue barrier: the composer stays blocked and the
    /// already queued items resume on the tick after the human decides.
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
        let actor = match self.actor() {
            Ok(actor) => actor.to_owned(),
            Err(reason) => {
                return Ok(SubmitResult::Blocked(format!(
                    "human identity unavailable: {reason}"
                )));
            }
        };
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
                author_id: Some(actor),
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
        if item.state == QueueState::Queued {
            Ok(SubmitResult::Queued)
        } else {
            Ok(SubmitResult::Dispatched)
        }
    }

    /// Saves the draft; the UI calls it on edits and on exit.
    pub fn save_draft(&mut self, body: &str, cursor: usize) {
        let now = self.now();
        if let Err(error) = self.store.save_chat_draft(self.session, body, cursor, now) {
            self.notice = Some(format!("draft: {error}"));
        }
    }

    /// Persisted draft of the session.
    pub fn draft(&mut self) -> Result<Option<sheeps_store::ChatDraftRecord>, String> {
        self.store
            .chat_draft(self.session)
            .map_err(|error| format!("draft: {error}"))
    }

    /// Coordinator tick: deadlines, health, gates, dispatch and turns.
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
            self.poll_turns(now)?;
            self.last_sweep = Some(now);
        }
        self.dispatch(now)?;
        // Mediation follows dispatch: a proposed action belongs to the turn
        // that the delivery just opened. Default deny lives in
        // `mediate_requested_actions`: without a confirmed, non-empty operator
        // allowlist this does not even poll the adapter for actions.
        self.mediate_requested_actions(now)?;
        Ok(())
    }

    /// Interrupts the current turn or cancels the next queued item.
    pub fn cancel(&mut self) -> Result<(), String> {
        let now = self.now();
        let actor = self
            .actor()
            .map_err(|reason| format!("human identity unavailable: {reason}"))?
            .to_owned();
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
            if item.state.in_flight() {
                self.store
                    .cancel_chat_item(turn.queue_item_id, &actor, false, now)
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
                .cancel_chat_item(item.id, &actor, false, now)
                .map_err(|error| format!("cancel: {error}"))?;
            return Ok(());
        }
        Ok(())
    }

    /// Snapshot for the TUI. A read failure is an explicit error.
    ///
    /// For the displayed gate the coordinator ensures a display nonce exists
    /// and puts that same nonce in the view model. The nonce is minted once per
    /// pending gate and stays stable across refreshes, so evidence drawn under
    /// it remains valid until the gate is decided. The TUI render path binds
    /// the nonce into the evidence and marks the gate displayed in the store;
    /// only then will a decision be accepted.
    pub fn snapshot(&mut self) -> Result<ChatSnapshot, String> {
        let now = self.now();
        let mut snapshot = build_snapshot(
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
        .map_err(|error| format!("view: {error}"))?;
        if let Some(gate) = &mut snapshot.active.gate {
            let candidate = ulid::Ulid::new().to_string();
            self.store
                .issue_gate_display(gate.id, &candidate)
                .map_err(|error| format!("gate nonce: {error}"))?;
            let issued = self
                .store
                .gate_display_nonce(gate.id)
                .map_err(|error| format!("gate nonce: {error}"))?
                .ok_or_else(|| "gate has no display nonce".to_owned())?;
            gate.nonce = issued;
        }
        snapshot.active.auto_continue_prompt = self
            .pending_auto_continue
            .as_ref()
            .filter(|prompt| prompt.session == self.session)
            .map(|prompt| AutoContinuePromptView {
                bot: prompt.bot.clone(),
                limit: prompt.limit.clone(),
            });
        Ok(snapshot)
    }

    #[cfg(test)]
    pub(crate) fn set_config_path(&mut self, path: PathBuf) {
        self.config_path = Some(path);
    }

    /// Whether auto-continue is armed for the active session (either globally in
    /// `config.toml` or one-shot for this session).
    pub fn auto_continue_armed(&self) -> bool {
        let config_enabled =
            crate::config_store::auto_continue_enabled(self.config_path.as_deref())
                .unwrap_or(false);
        should_auto_continue(
            config_enabled,
            self.auto_continue_once_sessions.contains(&self.session),
        )
    }

    /// Records a rate/quota limit hit for the active bot.
    ///
    /// Returns `Ok(true)` when an interactive prompt was opened (because
    /// auto-continue is off), or `Ok(false)` when auto-continue is already armed.
    pub fn notify_rate_limit(
        &mut self,
        limit: impl Into<String>,
        ticket_id: Option<String>,
    ) -> Result<bool, String> {
        let limit = limit.into().to_lowercase();
        let bot = self.bot.to_lowercase();
        if self.auto_continue_armed() {
            self.notice = Some(format!("{bot}: hit {limit}; auto-continue armed"));
            return Ok(false);
        }
        self.pending_auto_continue = Some(PendingAutoContinuePrompt {
            session: self.session,
            bot,
            limit,
            ticket_id,
        });
        Ok(true)
    }

    /// Inspects adapter/tool text for a rate or quota limit and opens the prompt
    /// when auto-continue is disabled.
    pub fn observe_limit_text(
        &mut self,
        text: &str,
        ticket_id: Option<String>,
    ) -> Result<bool, String> {
        match detect_rate_limit_label(text) {
            Some(label) => self.notify_rate_limit(label, ticket_id),
            None => Ok(false),
        }
    }

    /// Applies the user's answer (`[1]` once, `[2]` always, `[3]`/`esc` manual)
    /// to a pending rate-limit auto-continue prompt.
    pub fn decide_auto_continue(&mut self, choice: AutoContinueChoice) -> Result<(), String> {
        let prompt = self
            .pending_auto_continue
            .clone()
            .ok_or_else(|| "no auto-continue prompt is pending".to_owned())?;
        let ticket_once = matches!(
            choice,
            AutoContinueChoice::Once | AutoContinueChoice::Always
        );
        if let Some(ticket_id) = prompt.ticket_id {
            let current = self
                .store
                .wait_ticket(&ticket_id)
                .map_err(|error| format!("wait ticket: {error}"))?;
            let actor = self
                .actor
                .as_deref()
                .map(str::to_owned)
                .unwrap_or_else(|_| "chat".to_owned());
            let now_ms = i64::try_from(self.now().as_millis()).unwrap_or(0);
            self.store
                .set_wait_auto_continue(SetWaitAutoContinue {
                    ticket_id,
                    expected_generation: current.generation,
                    auto_continue_once: ticket_once,
                    actor,
                    now_ms,
                })
                .map_err(|error| format!("wait auto-continue: {error}"))?;
        }
        if matches!(choice, AutoContinueChoice::Always) {
            crate::config_store::set_auto_continue(self.config_path.as_deref(), true)?;
        }
        let (notice, system_text) = match choice {
            AutoContinueChoice::Once => (
                "auto-continue armed for this time",
                "auto-continue armed for this time (config.toml unchanged)",
            ),
            AutoContinueChoice::Always => (
                "auto-continue enabled always in config.toml",
                "auto-continue enabled always in config.toml",
            ),
            AutoContinueChoice::Manual => ("keeping manual resume", "keeping manual resume"),
        };
        self.system_message(system_text, None)?;
        match choice {
            AutoContinueChoice::Once | AutoContinueChoice::Always => {
                self.auto_continue_once_sessions.insert(prompt.session);
            }
            AutoContinueChoice::Manual => {
                self.auto_continue_once_sessions.remove(&prompt.session);
            }
        }
        self.notice = Some(notice.to_owned());
        self.pending_auto_continue = None;
        Ok(())
    }

    /// Latest timeline page, to load older messages.
    pub fn timeline(&mut self, after_seq: u64, limit: u32) -> Result<ChatTimelinePage, String> {
        self.store
            .chat_timeline(self.session, after_seq, limit)
            .map_err(|error| format!("timeline: {error}"))
    }

    /// Pending gates (count and detail for `/diag`).
    pub fn pending_gates(&mut self) -> Result<Vec<ChatApproval>, String> {
        self.store
            .pending_chat_approvals(self.session)
            .map_err(|error| format!("gates: {error}"))
    }

    /// Gate state for diagnostics.
    pub fn gate_state(&mut self, id: ChatApprovalId) -> Result<GateState, String> {
        self.store
            .chat_approval(id)
            .map(|approval| approval.state)
            .map_err(|error| format!("gate: {error}"))
    }

    /// Adapter manifest (for `/diag`).
    pub fn manifest(&self) -> &Manifest {
        self.adapter.manifest()
    }

    /// Configured adapter id.
    pub fn adapter_id(&self) -> &str {
        &self.adapter_id
    }

    /// Bot target, for the header.
    pub fn bot(&self) -> &str {
        &self.bot
    }

    pub fn role(&self) -> &str {
        &self.role
    }
}

#[cfg(test)]
mod auto_continue_tests;
#[cfg(test)]
mod identity_tests;
#[cfg(test)]
mod tests;
