//! Chat coordinator: composition of the durable store, policy and adapter.
//!
//! It is the only component that writes the queue. The TUI sends commands and
//! reads a view model; it never talks to `hc` nor interprets a terminal.

mod actions;
mod artifacts;
mod delivery;
mod gates;
mod health;
mod hooks;
mod turns;

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;

use sheeps_core::accounts::{AutoContinueChoice, should_auto_continue};
use sheeps_core::chat::{
    AdapterHealth, ApprovalMode, ChatApproval, ChatApprovalId, EnsureTerminalRequest, Fence,
    FencePolicy, GateState, Grant, GrantId, Manifest, MessageId, Origin, Part, PartId, QueueState,
    SessionId, SessionState, TerminalBinding, TrustedExecutables, TurnEndMode, TurnId,
};
use sheeps_core::memory::EpisodeId;
use sheeps_core::ports::{Clock, IdGenerator, UlidIdGenerator};
use sheeps_core::time::Timestamp;
use sheeps_herdr::PROTOCOL_GENERATION;
use sheeps_store::chat_model::{
    ChatConnection, ChatSessionRecord, ChatTimelinePage, NewChatMessage, NewChatPart,
    NewChatSession, NewQueueItem, ResendChatItem, SubmitChatMessage,
};
use sheeps_store::{SetWaitAutoContinue, Store};

use super::view::{
    AdapterMetricsView, ArtifactSummary, AutoContinuePromptView, ChatSnapshot, ViewContext,
    build_snapshot,
};
use actions::ActiveActionPolicy;

#[allow(unused_imports)]
pub use actions::{ActionPolicy, ActionRule};
#[allow(unused_imports)]
pub use artifacts::{
    ComposerAttachment, DiffFileEntry, DiffScope, ExportFormat, ExportOutcome, GitDiffReport,
    redact_sensitive,
};
#[allow(unused_imports)]
pub use hooks::{ActiveAccountLease, FROZEN_CORE_TOKEN_BUDGET, account_codex_home};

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
    pub(crate) write_scopes: artifacts::WriteScopeTracker,
    pub(crate) turn_base_refs: BTreeMap<SessionId, String>,
    pub(crate) pending_attachments: Vec<ComposerAttachment>,
    pub(crate) last_core_id: Option<String>,
    pub(crate) event_seq: u64,
    pub(crate) limited_adapter: bool,
    pub(crate) manifest_hash: Option<String>,
    pub(crate) incompatible_generation: Option<String>,
    pub(crate) reconnect_attempts: u32,
    pub(crate) next_reconnect_at: Option<Timestamp>,
    pub(crate) last_metrics: AdapterMetricsView,
    pub(crate) active_account_lease: Option<ActiveAccountLease>,
    pub(crate) last_episode_id: Option<EpisodeId>,
    pub(crate) frozen_core_context: Option<String>,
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
        let mut adapter = adapter;
        let initial_core_id = match adapter.health() {
            AdapterHealth::Ready { core_id } => Some(core_id),
            AdapterHealth::Unavailable { .. } => None,
        };
        store
            .reconcile_chat_boot(initial_core_id.as_deref(), now)
            .map_err(|error| format!("chat boot reconcile: {error}"))?;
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
        let manifest = adapter.manifest().clone();
        let manifest_hash = manifest.hash().map(|h| h.to_string());
        if let Ok(manifest_json) = serde_json::to_value(&manifest) {
            let _ = store.upsert_adapter_manifest(
                &manifest.adapter_id,
                &manifest.adapter_version,
                manifest_json,
                now,
            );
        }
        let limited_adapter = (manifest.adapter_version == "0"
            || manifest.adapter_version == "0.0.0")
            && manifest.capabilities.approvals == ApprovalMode::None
            && !manifest.capabilities.steer
            && manifest.capabilities.turn_end == TurnEndMode::Timeout;
        let incompatible_generation =
            (manifest.core_generation != PROTOCOL_GENERATION).then(|| {
                format!(
                    "incompatible core_generation {} (expected {})",
                    manifest.core_generation, PROTOCOL_GENERATION
                )
            });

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
            metrics_manifest: manifest,
            last_sweep: None,
            config_path: crate::config_store::config_file(),
            auto_continue_once_sessions: HashSet::new(),
            pending_auto_continue: None,
            write_scopes: artifacts::WriteScopeTracker::default(),
            turn_base_refs: BTreeMap::new(),
            pending_attachments: Vec::new(),
            last_core_id: initial_core_id,
            event_seq: 0,
            limited_adapter,
            manifest_hash,
            incompatible_generation,
            reconnect_attempts: 0,
            next_reconnect_at: None,
            last_metrics: AdapterMetricsView::default(),
            active_account_lease: None,
            last_episode_id: None,
            frozen_core_context: None,
        };
        if let Some(reason) = &coordinator.incompatible_generation {
            coordinator.notice = Some(reason.clone());
        } else {
            coordinator.refresh_health();
            // Do not apply reconnect backoff from the initial startup probe so
            // the first `tick()` can still reconnect and dispatch immediately.
            coordinator.reconnect_attempts = 0;
            coordinator.next_reconnect_at = None;
        }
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
        if let Some(reason) = &self.incompatible_generation
            && !force_queue
        {
            return Ok(SubmitResult::Blocked(reason.clone()));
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
        let mut parts = vec![NewChatPart {
            id: part_id,
            ordinal: 0,
            part: Part::Text {
                text: body.to_owned(),
                markdown: true,
            },
        }];
        let attachments = std::mem::take(&mut self.pending_attachments);
        for (idx, attachment) in attachments.iter().enumerate() {
            let att_part_id = self
                .ids
                .part_id()
                .map_err(|_| "id generation failed".to_owned())?;
            parts.push(NewChatPart {
                id: att_part_id,
                ordinal: (idx + 1) as u32,
                part: attachment.to_part(),
            });
        }
        let submission = SubmitChatMessage {
            session_id: self.session,
            message: NewChatMessage {
                id: message_id,
                turn_id: None,
                origin: Origin::Human,
                author_id: Some(actor),
                reply_to: None,
                parts,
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
            let health_due = self
                .next_reconnect_at
                .is_none_or(|next| now.as_millis() >= next.as_millis());
            if health_due {
                self.refresh_health();
            }
            self.poll_turns(now)?;
            let _ = self.heartbeat_account_lease();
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
        let ungated = self.metrics_manifest.capabilities.approvals == ApprovalMode::None;
        let mut snapshot = build_snapshot(
            &mut self.store,
            self.session,
            now,
            &ViewContext {
                flock_id: &self.flock_id,
                manifest: &self.metrics_manifest,
                policy_version: &self.policy.version,
                role: &self.role,
                limited_adapter: self.limited_adapter,
                ungated,
                metrics: &self.last_metrics,
                pending_attachments: &self.pending_attachments,
            },
        )
        .map_err(|error| format!("view: {error}"))?;
        if let Ok(artifacts) = self.store.list_chat_artifacts(self.session, None, None, 20) {
            snapshot.active.artifacts = artifacts
                .into_iter()
                .map(|art| ArtifactSummary {
                    id: art.id,
                    kind: art.kind.word().to_owned(),
                    title: art.title.unwrap_or_else(|| art.kind.word().to_owned()),
                    size_bytes: art.size_bytes,
                })
                .collect();
        }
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

    pub fn set_limited_adapter(&mut self, limited: bool) {
        self.limited_adapter = limited;
    }

    pub fn set_manifest_hash(&mut self, hash: Option<String>) {
        self.manifest_hash = hash;
    }

    pub fn is_limited_adapter(&self) -> bool {
        self.limited_adapter
    }

    pub fn is_ungated(&self) -> bool {
        self.metrics_manifest.capabilities.approvals == ApprovalMode::None
    }

    pub fn core_id(&self) -> Option<&str> {
        self.last_core_id.as_deref()
    }

    /// Updates capability-aware metrics reported by the adapter.
    pub fn record_metrics(
        &mut self,
        tokens: Option<u64>,
        cost_usd: Option<f64>,
        context_used: Option<u64>,
        context_limit: Option<u64>,
    ) {
        if self.metrics_manifest.capabilities.tokens {
            self.last_metrics.tokens = tokens;
        }
        if self.metrics_manifest.capabilities.cost {
            self.last_metrics.cost_usd = cost_usd;
        }
        if self.metrics_manifest.capabilities.context {
            self.last_metrics.context_used = context_used;
            self.last_metrics.context_limit = context_limit;
        }
    }

    /// Cancels a queued item by its visible sequence number.
    pub fn cancel_queue_item(&mut self, seq: u64) -> Result<(), String> {
        let now = self.now();
        let actor = self
            .actor()
            .map_err(|reason| format!("human identity unavailable: {reason}"))?
            .to_owned();
        let items = self
            .store
            .chat_queue(self.session)
            .map_err(|error| format!("queue: {error}"))?;
        let item = items
            .into_iter()
            .find(|item| item.seq == seq)
            .ok_or_else(|| format!("queue item #{seq} not found"))?;
        self.store
            .cancel_chat_item(item.id, &actor, false, now)
            .map_err(|error| format!("cancel #{seq}: {error}"))?;
        self.notice = Some(format!("cancelled queue item #{seq}"));
        Ok(())
    }

    /// Resends an `unknown` or `failed` queue item (`retry_of`), never auto-retrying.
    pub fn resend_queue_item(&mut self, seq: u64) -> Result<u64, String> {
        let now = self.now();
        let actor = self
            .actor()
            .map_err(|reason| format!("human identity unavailable: {reason}"))?
            .to_owned();
        let items = self
            .store
            .chat_queue(self.session)
            .map_err(|error| format!("queue: {error}"))?;
        let old = items
            .into_iter()
            .find(|item| item.seq == seq)
            .ok_or_else(|| format!("queue item #{seq} not found"))?;
        let new_id = self
            .ids
            .queue_item_id()
            .map_err(|_| "id generation failed".to_owned())?;
        let message_id = self
            .ids
            .message_id()
            .map_err(|_| "id generation failed".to_owned())?;
        let part_id = self
            .ids
            .part_id()
            .map_err(|_| "id generation failed".to_owned())?;
        let created = self
            .store
            .resend_chat_item(
                ResendChatItem {
                    old_id: old.id,
                    new_item: NewQueueItem {
                        id: new_id,
                        body: old.body,
                        created_at: now,
                        retry_of: Some(old.id),
                    },
                    message_id,
                    part_id,
                    actor_id: actor,
                },
                now,
            )
            .map_err(|error| format!("resend #{seq}: {error}"))?;
        self.notice = Some(format!("queued resend #{} of #{seq}", created.seq));
        Ok(created.seq)
    }

    /// Marks an `unknown` queue item as delivered with a human note.
    pub fn mark_queue_item_delivered(&mut self, seq: u64, note: &str) -> Result<(), String> {
        let now = self.now();
        let actor = self
            .actor()
            .map_err(|reason| format!("human identity unavailable: {reason}"))?
            .to_owned();
        let items = self
            .store
            .chat_queue(self.session)
            .map_err(|error| format!("queue: {error}"))?;
        let item = items
            .into_iter()
            .find(|item| item.seq == seq)
            .ok_or_else(|| format!("queue item #{seq} not found"))?;
        self.store
            .mark_chat_delivered(item.id, &actor, note, now)
            .map_err(|error| format!("mark delivered #{seq}: {error}"))?;
        self.notice = Some(format!("marked #{seq} delivered"));
        Ok(())
    }

    /// Creates a new chat session in the same flock and switches to it (`/new`).
    pub fn create_session(
        &mut self,
        bot: Option<&str>,
        title: Option<&str>,
    ) -> Result<SessionId, String> {
        let now = self.now();
        let id = self
            .ids
            .session_id()
            .map_err(|_| "id generation failed".to_owned())?;
        let target_bot = bot
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.bot)
            .to_owned();
        let session_title = title
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("chat with {target_bot}"));
        self.store
            .create_chat_session(NewChatSession {
                id,
                flock_id: self.flock_id.clone(),
                bot_id: target_bot.clone(),
                title: session_title,
                adapter_id: self.adapter_id.clone(),
                created_at: now,
            })
            .map_err(|error| format!("create session: {error}"))?;
        if let Ok(Some(sheep)) = self.store.active_bot_id_by_name(&target_bot) {
            let _ = self.store.pin_chat_sheep_bot_id(id, sheep);
        }
        self.session = id;
        self.waiting_notified.clear();
        self.notice = Some(format!("created session {id} for {target_bot}"));
        Ok(id)
    }

    /// Archives or restores a session in the flock.
    pub fn archive_session(&mut self, session: SessionId, archived: bool) -> Result<(), String> {
        let now = self.now();
        self.store
            .archive_chat_session(session, archived, now)
            .map_err(|error| format!("archive session: {error}"))?;
        self.notice = Some(if archived {
            format!("archived {session}")
        } else {
            format!("restored {session}")
        });
        Ok(())
    }

    /// Active grants for the current session and flock (`/diag`).
    pub fn active_grants(&mut self) -> Result<Vec<Grant>, String> {
        let now = self.now();
        self.store
            .active_grants(&self.flock_id, Some(self.session), now)
            .map_err(|error| format!("active grants: {error}"))
    }

    /// Revokes an active grant by id (`/diag`).
    pub fn revoke_grant(&mut self, grant_id: GrantId) -> Result<(), String> {
        let now = self.now();
        let actor = self
            .actor()
            .map_err(|reason| format!("human identity unavailable: {reason}"))?
            .to_owned();
        self.store
            .revoke_grant(grant_id, &actor, now)
            .map_err(|error| format!("revoke grant: {error}"))?;
        self.notice = Some(format!("revoked grant {grant_id}"));
        Ok(())
    }

    /// Reconnects to the adapter immediately, clearing any pending backoff.
    pub fn reconnect(&mut self) -> Result<(), String> {
        self.reconnect_attempts = 0;
        self.next_reconnect_at = None;
        self.refresh_health();
        Ok(())
    }

    /// Resumes a session whose terminal was lost by bumping `generation + 1` and
    /// calling `ensure_terminal`.
    pub fn resume_session(&mut self) -> Result<(), String> {
        let now = self.now();
        let record = self
            .store
            .get_chat_session(self.session)
            .map_err(|error| format!("session: {error}"))?;
        let next_gen = record.terminal_generation.saturating_add(1).max(1);
        let binding = self
            .adapter
            .ensure_terminal(EnsureTerminalRequest {
                session_id: record.id,
                bot_id: record.bot_id.clone(),
                sheep_bot_id: record.sheep_bot_id,
                flock_id: self.flock_id.clone(),
                generation: next_gen,
                argv: self.command.clone(),
                cwd: self.cwd.display().to_string(),
            })
            .map_err(|error| format!("resume session: {}", error.message))?;
        let binding = TerminalBinding {
            generation: next_gen,
            ..binding
        };
        self.store
            .set_chat_binding(record.id, Some(&binding), next_gen, ChatConnection::Ok, now)
            .map_err(|error| format!("set binding: {error}"))?;
        self.notice = Some(format!("resumed session (generation {next_gen})"));
        Ok(())
    }

    /// Handles an `events.subscribe` gap (`missed` / `events_lost` / `seq_gap`).
    pub fn handle_event_gap(
        &mut self,
        reason: &str,
        expected_seq: u64,
        observed_seq: Option<u64>,
    ) -> Result<(), String> {
        let now = self.now();
        self.store
            .reconcile_chat(now)
            .map_err(|error| format!("reconcile on event gap: {error}"))?;
        if let Some(core_id) = self.last_core_id.as_deref() {
            let seq = observed_seq.unwrap_or(self.event_seq);
            let _ = self.store.set_event_cursor(self.session, core_id, seq);
            self.event_seq = seq;
        }
        self.system_message(
            &format!(
                "reconciled after event gap ({reason}): expected seq {expected_seq}, observed {:?}",
                observed_seq
            ),
            None,
        )?;
        Ok(())
    }

    /// Updates the persisted `event_cursors` row for the active session.
    pub fn update_event_cursor(&mut self, core_id: &str, seq: u64) -> Result<(), String> {
        self.event_seq = seq;
        self.last_core_id = Some(core_id.to_owned());
        self.store
            .set_event_cursor(self.session, core_id, seq)
            .map(|_| ())
            .map_err(|error| format!("event cursor: {error}"))
    }

    /// Returns `Some(reason)` if quitting now could abandon an active turn or gate.
    pub fn can_quit_safely(&mut self) -> Result<Option<String>, String> {
        let record = self
            .store
            .get_chat_session(self.session)
            .map_err(|error| format!("session: {error}"))?;
        let pending = self
            .store
            .pending_chat_approvals(self.session)
            .map_err(|error| format!("gates: {error}"))?;
        if !pending.is_empty() {
            return Ok(Some(format!(
                "{} pending approval gate(s); quit anyway? [y/N]",
                pending.len()
            )));
        }
        if record.state == SessionState::Working {
            return Ok(Some(
                "turn is currently working; quit anyway? [y/N]".to_owned(),
            ));
        }
        Ok(None)
    }

    /// Returns a diagnostic report string for `/diag`.
    pub fn diag_summary(&mut self) -> Result<String, String> {
        let session = self
            .store
            .get_chat_session(self.session)
            .map_err(|error| format!("session: {error}"))?;
        let grants = self.active_grants()?;
        let cursor = self.store.get_event_cursor(self.session).ok().flatten();
        let mut lines = vec![
            format!("session: {}", session.id),
            format!("flock: {}", self.flock_id),
            format!(
                "adapter: {} (v{})",
                self.adapter_id, self.metrics_manifest.adapter_version
            ),
            format!(
                "manifest_hash: {}",
                self.manifest_hash.as_deref().unwrap_or("—")
            ),
            format!("policy_version: {}", self.policy.version),
            format!("core_id: {}", self.last_core_id.as_deref().unwrap_or("—")),
            format!(
                "terminal_binding: {}",
                session
                    .terminal_binding
                    .as_ref()
                    .and_then(|v| v.get("terminal_id").and_then(|t| t.as_str()))
                    .unwrap_or("none")
            ),
            format!(
                "badges: limited_adapter={} ungated={}",
                self.limited_adapter,
                self.is_ungated()
            ),
            format!(
                "event_cursor: {}",
                cursor
                    .map(|c| format!("{}@{}", c.core_id, c.last_core_seq))
                    .unwrap_or_else(|| "none".to_owned())
            ),
            format!("active_grants: {}", grants.len()),
        ];
        for g in &grants {
            lines.push(format!(
                "  - {} [{}] {}",
                g.id,
                g.scope.word(),
                g.command_hash
            ));
        }
        Ok(lines.join("\n"))
    }
}

#[cfg(test)]
mod auto_continue_tests;
#[cfg(test)]
mod identity_tests;
#[cfg(test)]
mod m4_m6_tests;
#[cfg(test)]
mod tests;
