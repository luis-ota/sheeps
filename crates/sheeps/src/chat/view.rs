//! Chat view model. The UI only draws this: no state is computed on screen.
//!
//! Every absent field is `None` and its text is `—` with the reason. Palette
//! actions and bindings come from the same registry.

use std::collections::BTreeMap;
use std::path::Path;

use sheeps_core::chat::{
    ActionStatus, ChatApproval, Manifest, Part, QueueState, SessionId, SessionState,
};

use sheeps_core::time::Timestamp;
use sheeps_store::Store;
use sheeps_store::chat_model::{ChatMessageRecord, QueueItemRecord};

use crate::chat::coordinator::ComposerAttachment;
use crate::chat::keys::ComposerAction;

/// Optional metric. `None` never becomes zero.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Metric {
    pub value: Option<String>,
    pub reason: &'static str,
}

impl Metric {
    pub fn reported(value: impl Into<String>) -> Self {
        Self {
            value: Some(value.into()),
            reason: "",
        }
    }

    pub fn unreported(reason: &'static str) -> Self {
        Self {
            value: None,
            reason,
        }
    }

    pub fn display(&self) -> &str {
        self.value.as_deref().unwrap_or("—")
    }
}

/// Flock sidebar row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSummary {
    pub id: SessionId,
    pub bot: String,
    pub role: String,
    pub state: SessionState,
    pub gate_count: u32,
    pub queue_depth: u32,
    pub active: bool,
    pub archived: bool,
}

/// Capability-aware metrics snapshot passed from the coordinator.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AdapterMetricsView {
    pub tokens: Option<u64>,
    pub cost_usd: Option<f64>,
    pub context_used: Option<u64>,
    pub context_limit: Option<u64>,
}

/// Summary of a persisted chat artifact for the active session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactSummary {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub size_bytes: u64,
}

/// Semantic style of a part (color only reinforces it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartStyle {
    Text,
    System,
    ActionOk,
    ActionFailed,
    ActionUnknown,
    ActionRunning,
    Artifact,
}

/// Part already flattened into terminal lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderPart {
    pub style: PartStyle,
    pub lines: Vec<String>,
}

/// Message ready to draw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderMessage {
    pub author: String,
    pub time: String,
    pub parts: Vec<RenderPart>,
    pub is_human: bool,
}

pub use sheeps_chat_proof::GateView;

/// Inline prompt shown when a bot hits a rate or quota limit while
/// auto-continue is disabled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutoContinuePromptView {
    pub bot: String,
    pub limit: String,
}

impl AutoContinuePromptView {
    /// Lowercase inline prompt text shown to the user.
    pub fn prompt_line(&self) -> String {
        format!(
            "{}: hit {}. auto-continue when it resets? [1] this time · [2] always · [3] keep manual",
            self.bot.to_lowercase(),
            self.limit.to_lowercase()
        )
    }
}

/// Queue row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueRow {
    pub seq: u64,
    pub state: QueueState,
    pub age: String,
    pub preview: String,
    pub retry_of: Option<u64>,
}

/// Active session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveView {
    pub id: SessionId,
    pub bot: String,
    pub role: String,
    pub title: String,
    pub state: SessionState,
    pub state_reason: Option<String>,
    pub gate_count: u32,
    pub queue_depth: u32,
    pub turn_elapsed: Metric,
    pub tokens: Metric,
    pub cost: Metric,
    pub context: Metric,
    pub adapter_id: String,
    pub limited_adapter: bool,
    pub ungated: bool,
    pub unconfirmed_note: Option<String>,
    pub timeline: Vec<RenderMessage>,
    pub gate: Option<GateView>,
    pub auto_continue_prompt: Option<AutoContinuePromptView>,
    pub queue: Vec<QueueRow>,
    pub artifacts: Vec<ArtifactSummary>,
    pub pending_attachments: Vec<ComposerAttachment>,
    pub draft_body: String,
    pub draft_cursor: usize,
    pub palette: Vec<PaletteEntry>,
}

/// Complete snapshot handed to the TUI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatSnapshot {
    pub flock_id: String,
    pub sessions: Vec<SessionSummary>,
    pub active: ActiveView,
}

/// Palette section group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteGroup {
    Messages,
    Approvals,
    Review,
    Session,
    System,
}

impl PaletteGroup {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Messages => "messages",
            Self::Approvals => "approvals",
            Self::Review => "review",
            Self::Session => "session",
            Self::System => "system",
        }
    }
}

/// Palette entry: group, id, label, shortcut, availability and reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteEntry {
    pub group: PaletteGroup,
    pub id: &'static str,
    pub title: &'static str,
    pub shortcut: &'static str,
    pub enabled: bool,
    pub reason: &'static str,
}

/// Fixed session context for metrics and labels.
pub struct ViewContext<'a> {
    pub flock_id: &'a str,
    pub manifest: &'a Manifest,
    pub policy_version: &'a str,
    pub role: &'a str,
    pub limited_adapter: bool,
    pub ungated: bool,
    pub metrics: &'a AdapterMetricsView,
    pub pending_attachments: &'a [ComposerAttachment],
}

fn clock_text(at: Timestamp) -> String {
    let seconds = at.as_millis() / 1_000;
    let hour = (seconds / 3_600) % 24;
    let minute = (seconds / 60) % 60;
    format!("{hour:02}:{minute:02}")
}

fn age_text(at: Timestamp, now: Timestamp) -> String {
    let millis = now.as_millis().saturating_sub(at.as_millis());
    if millis < 60_000 {
        format!("{}s", millis / 1_000)
    } else if millis < 3_600_000 {
        format!("{}m", millis / 60_000)
    } else {
        format!("{}h", millis / 3_600_000)
    }
}

fn short(text: &str, width: usize) -> String {
    let clean = text.replace('\n', " ");
    if clean.chars().count() <= width {
        clean
    } else {
        let mut value: String = clean.chars().take(width.saturating_sub(1)).collect();
        value.push('…');
        value
    }
}

fn render_part(part: &Part) -> Option<RenderPart> {
    match part {
        Part::Text { text, .. } => Some(RenderPart {
            style: PartStyle::Text,
            lines: text.lines().map(str::to_owned).collect(),
        }),
        Part::System { text } => Some(RenderPart {
            style: PartStyle::System,
            lines: text.lines().map(str::to_owned).collect(),
        }),
        Part::Artifact(reference) => Some(RenderPart {
            style: PartStyle::Artifact,
            lines: vec![format!("[{}]", reference.label)],
        }),
        Part::Reasoning { text, expanded } => {
            let lines = if *expanded {
                text.lines().map(str::to_owned).collect()
            } else {
                vec!["reasoning (hidden)".to_owned()]
            };
            Some(RenderPart {
                style: PartStyle::System,
                lines,
            })
        }
        Part::Action(card) => {
            let style = match card.status {
                ActionStatus::Ok => PartStyle::ActionOk,
                ActionStatus::Failed => PartStyle::ActionFailed,
                ActionStatus::Unknown => PartStyle::ActionUnknown,
                ActionStatus::Running => PartStyle::ActionRunning,
                ActionStatus::Cancelled => PartStyle::System,
            };
            let mut lines = vec![card.headline()];
            if let Some(cwd) = &card.cwd {
                lines.push(cwd.clone());
            }
            lines.extend(card.output_excerpt(4));
            Some(RenderPart { style, lines })
        }
    }
}

fn render_message(message: &ChatMessageRecord) -> RenderMessage {
    RenderMessage {
        author: match &message.origin {
            sheeps_core::chat::Origin::Human => "you".to_owned(),
            sheeps_core::chat::Origin::Sheep => message
                .author_id
                .clone()
                .unwrap_or_else(|| "sheep".to_owned()),
            sheeps_core::chat::Origin::System => "system".to_owned(),
            sheeps_core::chat::Origin::SheepToSheep { from, to } => {
                format!("{from} → {to}")
            }
        },
        time: clock_text(message.created_at),
        parts: message
            .parts
            .iter()
            .filter_map(|part| render_part(&part.part))
            .collect(),
        is_human: message.origin.is_human(),
    }
}

fn state_reason(state: SessionState) -> Option<String> {
    match state {
        SessionState::Disconnected => Some("adapter or terminal is gone".to_owned()),
        SessionState::Unknown => Some("the adapter cannot confirm the state".to_owned()),
        SessionState::Paused => Some("paused by you".to_owned()),
        SessionState::Archived => Some("archived".to_owned()),
        _ => None,
    }
}

fn gate_view(gate: &ChatApproval, index: u32, total: u32, now: Timestamp) -> GateView {
    let remaining = gate.expires_at.as_millis().saturating_sub(now.as_millis());
    GateView {
        id: gate.id,
        command: gate.command.clone(),
        risk: gate.risk_class.word().to_owned(),
        reason: gate.reason.clone(),
        expires_in: format!("{}m", remaining / 60_000),
        index,
        total,
        // The coordinator replaces this with a freshly issued nonce before the
        // snapshot reaches the TUI; a placeholder keeps the view model total.
        nonce: String::new(),
    }
}

fn queue_rows(items: &[QueueItemRecord], now: Timestamp) -> Vec<QueueRow> {
    let seqs: BTreeMap<_, _> = items.iter().map(|item| (item.id, item.seq)).collect();
    items
        .iter()
        .filter(|item| !matches!(item.state, QueueState::Acked | QueueState::Cancelled))
        .map(|item| QueueRow {
            seq: item.seq,
            state: item.state,
            age: age_text(item.created_at, now),
            preview: short(&item.body, 48),
            retry_of: item.retry_of.and_then(|old| seqs.get(&old).copied()),
        })
        .collect()
}

fn unfinished_timeline(messages: &[ChatMessageRecord]) -> Vec<RenderMessage> {
    messages.iter().map(render_message).collect()
}

/// Builds the snapshot reading only the store and the manifest.
pub fn build_snapshot(
    store: &mut Store,
    session: SessionId,
    now: Timestamp,
    context: &ViewContext<'_>,
) -> Result<ChatSnapshot, sheeps_store::StoreError> {
    let record = store.get_chat_session(session)?;
    let sessions = store.list_chat_sessions(context.flock_id)?;
    let page = store.chat_timeline_latest(session, 200)?;
    let queue = store.chat_queue(session)?;
    let pending = store.pending_chat_approvals(session)?;
    let gate = store.visible_chat_gate(session)?;
    let draft = store.chat_draft(session)?;
    let running_turn = store.running_chat_turn(session)?;

    let summaries = {
        let mut rows = Vec::with_capacity(sessions.len());
        for session in &sessions {
            let (gate_count, queue_depth) = if session.id == record.id {
                (
                    pending.len() as u32,
                    queue
                        .iter()
                        .filter(|item| item.state == QueueState::Queued)
                        .count() as u32,
                )
            } else {
                let other_queue = store.chat_queue(session.id)?;
                let other_gates = store.pending_chat_approvals(session.id)?;
                (
                    other_gates.len() as u32,
                    other_queue
                        .iter()
                        .filter(|item| item.state == QueueState::Queued)
                        .count() as u32,
                )
            };
            rows.push(SessionSummary {
                id: session.id,
                bot: session.bot_id.clone(),
                role: context.role.to_owned(),
                state: session.state,
                gate_count,
                queue_depth,
                active: session.id == record.id,
                archived: session.archived_at.is_some(),
            });
        }
        rows
    };

    let turn_elapsed = match running_turn.and_then(|turn| turn.started_at) {
        Some(started) => Metric::reported(format!(
            "{}s",
            now.as_millis().saturating_sub(started.as_millis()) / 1_000
        )),
        None => Metric::unreported("no turn running"),
    };
    let tokens = if context.manifest.capabilities.tokens {
        match context.metrics.tokens {
            Some(total) => Metric::reported(total.to_string()),
            None => Metric::unreported("no token sample yet"),
        }
    } else {
        Metric::unreported("adapter does not report")
    };
    let cost = if context.manifest.capabilities.cost {
        match context.metrics.cost_usd {
            Some(usd) => Metric::reported(format!("${usd:.4}")),
            None => Metric::unreported("no cost sample yet"),
        }
    } else {
        Metric::unreported("adapter does not report")
    };
    let context_metric = if context.manifest.capabilities.context {
        match (context.metrics.context_used, context.metrics.context_limit) {
            (Some(used), Some(limit)) => Metric::reported(format!("{used}/{limit}")),
            (Some(used), None) => Metric::reported(used.to_string()),
            _ => Metric::unreported("no context sample yet"),
        }
    } else {
        Metric::unreported("adapter does not report")
    };

    let palette = palette_for(
        !pending.is_empty(),
        record.state,
        queue
            .iter()
            .any(|item| !matches!(item.state, QueueState::Acked | QueueState::Cancelled)),
        queue.iter().any(|item| item.state.in_flight()),
    );

    let active = ActiveView {
        id: record.id,
        bot: record.bot_id.clone(),
        role: context.role.to_owned(),
        title: record.title.clone(),
        state: record.state,
        state_reason: state_reason(record.state),
        gate_count: pending.len() as u32,
        queue_depth: queue
            .iter()
            .filter(|item| item.state == QueueState::Queued)
            .count() as u32,
        turn_elapsed,
        tokens,
        cost,
        context: context_metric,
        adapter_id: record.adapter_id.clone(),
        limited_adapter: context.limited_adapter,
        ungated: context.ungated,
        unconfirmed_note: record
            .terminal_binding
            .as_ref()
            .map(|_| "delivery is proven by adapter evidence, never by terminal bytes".to_owned()),
        timeline: unfinished_timeline(&page.messages),
        gate: gate
            .as_ref()
            .map(|gate| gate_view(gate, 1, pending.len() as u32, now)),
        auto_continue_prompt: None,
        queue: queue_rows(&queue, now),
        artifacts: Vec::new(),
        pending_attachments: context.pending_attachments.to_vec(),
        draft_body: draft
            .as_ref()
            .map(|draft| draft.body.clone())
            .unwrap_or_default(),
        draft_cursor: draft.as_ref().map(|draft| draft.cursor).unwrap_or(0),
        palette,
    };

    Ok(ChatSnapshot {
        flock_id: context.flock_id.to_owned(),
        sessions: summaries,
        active,
    })
}

/// Palette and keymap come from here; the test proves there is no orphan action.
pub fn palette_for(
    gate_pending: bool,
    state: SessionState,
    has_queued: bool,
    has_in_flight: bool,
) -> Vec<PaletteEntry> {
    let disconnected = state == SessionState::Disconnected;
    vec![
        // Messages
        PaletteEntry {
            group: PaletteGroup::Messages,
            id: "send",
            title: "send message",
            shortcut: "enter",
            enabled: !gate_pending && state.composer_blocked().is_none(),
            reason: if gate_pending {
                "resolve the gate"
            } else {
                state.composer_blocked().unwrap_or("")
            },
        },
        PaletteEntry {
            group: PaletteGroup::Messages,
            id: "queue",
            title: "queue message",
            shortcut: "ctrl+enter",
            enabled: !gate_pending && state != SessionState::Archived,
            reason: if gate_pending { "resolve the gate" } else { "" },
        },
        PaletteEntry {
            group: PaletteGroup::Messages,
            id: "cancel",
            title: "cancel turn",
            shortcut: "esc esc",
            enabled: has_in_flight,
            reason: if has_in_flight {
                ""
            } else {
                "no turn in flight"
            },
        },
        PaletteEntry {
            group: PaletteGroup::Messages,
            id: "queue-view",
            title: "inspect queue",
            shortcut: "/queue",
            enabled: has_queued,
            reason: if has_queued { "" } else { "queue is empty" },
        },
        PaletteEntry {
            group: PaletteGroup::Messages,
            id: "copy-last",
            title: "copy last reply",
            shortcut: "ctrl+y",
            enabled: true,
            reason: "",
        },
        // Approvals
        PaletteEntry {
            group: PaletteGroup::Approvals,
            id: "approve-once",
            title: "approve once",
            shortcut: "a",
            enabled: gate_pending,
            reason: if gate_pending { "" } else { "no gate pending" },
        },
        PaletteEntry {
            group: PaletteGroup::Approvals,
            id: "approve-turn",
            title: "approve for turn",
            shortcut: "t",
            enabled: gate_pending,
            reason: if gate_pending { "" } else { "no gate pending" },
        },
        PaletteEntry {
            group: PaletteGroup::Approvals,
            id: "approve-flock",
            title: "approve for flock",
            shortcut: "f",
            enabled: gate_pending,
            reason: if gate_pending { "" } else { "no gate pending" },
        },
        PaletteEntry {
            group: PaletteGroup::Approvals,
            id: "deny",
            title: "deny gate",
            shortcut: "d",
            enabled: gate_pending,
            reason: if gate_pending { "" } else { "no gate pending" },
        },
        // Review & Artifacts
        PaletteEntry {
            group: PaletteGroup::Review,
            id: "diff",
            title: "git diff",
            shortcut: "/diff",
            enabled: true,
            reason: "",
        },
        PaletteEntry {
            group: PaletteGroup::Review,
            id: "log",
            title: "terminal log",
            shortcut: "/log",
            enabled: true,
            reason: "",
        },
        PaletteEntry {
            group: PaletteGroup::Review,
            id: "checks",
            title: "checks report",
            shortcut: "/checks",
            enabled: true,
            reason: "",
        },
        PaletteEntry {
            group: PaletteGroup::Review,
            id: "open-artifact",
            title: "open latest artifact",
            shortcut: "/open",
            enabled: true,
            reason: "",
        },
        PaletteEntry {
            group: PaletteGroup::Review,
            id: "export",
            title: "export session",
            shortcut: "/export",
            enabled: true,
            reason: "",
        },
        // Session & Flock
        PaletteEntry {
            group: PaletteGroup::Session,
            id: "sessions",
            title: "sessions picker",
            shortcut: "/sessions",
            enabled: true,
            reason: "",
        },
        PaletteEntry {
            group: PaletteGroup::Session,
            id: "new-session",
            title: "new session",
            shortcut: "/new",
            enabled: true,
            reason: "",
        },
        PaletteEntry {
            group: PaletteGroup::Session,
            id: "bots",
            title: "list bots",
            shortcut: "/bots",
            enabled: true,
            reason: "",
        },
        PaletteEntry {
            group: PaletteGroup::Session,
            id: "archive-session",
            title: "archive / restore session",
            shortcut: "/archive",
            enabled: true,
            reason: "",
        },
        PaletteEntry {
            group: PaletteGroup::Session,
            id: "reconnect",
            title: "reconnect adapter",
            shortcut: "/reconnect",
            enabled: disconnected || state == SessionState::Unknown,
            reason: if disconnected || state == SessionState::Unknown {
                ""
            } else {
                "adapter is connected"
            },
        },
        PaletteEntry {
            group: PaletteGroup::Session,
            id: "resume-session",
            title: "resume session (gen+1)",
            shortcut: "/resume",
            enabled: disconnected || state == SessionState::Unknown,
            reason: if disconnected || state == SessionState::Unknown {
                ""
            } else {
                "terminal is active"
            },
        },
        // System
        PaletteEntry {
            group: PaletteGroup::System,
            id: "toggle-sidebar",
            title: "toggle flock sidebar",
            shortcut: "ctrl+b",
            enabled: true,
            reason: "",
        },
        PaletteEntry {
            group: PaletteGroup::System,
            id: "quiet",
            title: "toggle quiet notifications",
            shortcut: "/quiet",
            enabled: true,
            reason: "",
        },
        PaletteEntry {
            group: PaletteGroup::System,
            id: "help",
            title: "help",
            shortcut: "? /help",
            enabled: true,
            reason: "",
        },
        PaletteEntry {
            group: PaletteGroup::System,
            id: "diag",
            title: "diagnostics & grants",
            shortcut: "/diag",
            enabled: true,
            reason: "",
        },
        PaletteEntry {
            group: PaletteGroup::System,
            id: "quit",
            title: "quit",
            shortcut: "ctrl+q",
            enabled: true,
            reason: "",
        },
    ]
}

/// Runs a palette action by id. `None` means an unknown action.
pub fn palette_action(id: &str) -> Option<ComposerAction> {
    match id {
        "send" => Some(ComposerAction::Send),
        "queue" => Some(ComposerAction::Queue),
        "cancel" => Some(ComposerAction::Cancel),
        "queue-view" => Some(ComposerAction::OpenQueue),
        "approve-once" => Some(ComposerAction::ApproveOnce),
        "approve-turn" => Some(ComposerAction::ApproveTurn),
        "approve-flock" => Some(ComposerAction::ApproveFlock),
        "deny" => Some(ComposerAction::Deny),
        "copy-last" => Some(ComposerAction::CopyLast),
        "diff" => Some(ComposerAction::Diff),
        "log" => Some(ComposerAction::Log),
        "checks" => Some(ComposerAction::Checks),
        "open-artifact" => Some(ComposerAction::OpenArtifact),
        "export" => Some(ComposerAction::Export),
        "sessions" => Some(ComposerAction::Sessions),
        "new-session" => Some(ComposerAction::NewSession),
        "bots" => Some(ComposerAction::Bots),
        "archive-session" => Some(ComposerAction::ArchiveSession),
        "reconnect" => Some(ComposerAction::Reconnect),
        "resume-session" => Some(ComposerAction::ResumeSession),
        "toggle-sidebar" => Some(ComposerAction::ToggleSidebar),
        "quiet" => Some(ComposerAction::Quiet),
        "help" => Some(ComposerAction::Help),
        "diag" => Some(ComposerAction::Diag),
        "quit" => Some(ComposerAction::Quit),
        _ => None,
    }
}

/// Generates registry-driven `/help` rows directly from `palette_for(...)`.
pub fn help_lines_from_palette(entries: &[PaletteEntry]) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current_group: Option<PaletteGroup> = None;
    for entry in entries {
        if current_group != Some(entry.group) {
            if current_group.is_some() {
                lines.push(String::new());
            }
            lines.push(format!("[{}]", entry.group.label()));
            current_group = Some(entry.group);
        }
        lines.push(format!("  {:<26} {}", entry.title, entry.shortcut));
    }
    lines
}

/// Relative path shown in the header.
pub fn workspace_label(path: &Path) -> String {
    path.display().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_metric_shows_dash() {
        let metric = Metric::unreported("adapter does not report");
        assert_eq!(metric.display(), "—");
        assert_eq!(metric.reason, "adapter does not report");
    }

    #[test]
    fn palette_disables_with_reason() {
        let entries = palette_for(false, SessionState::Ready, false, false);
        let cancel = entries.iter().find(|entry| entry.id == "cancel").unwrap();
        assert!(!cancel.enabled);
        assert_eq!(cancel.reason, "no turn in flight");
        let send = entries.iter().find(|entry| entry.id == "send").unwrap();
        assert!(send.enabled);
    }

    #[test]
    fn gate_blocks_send_and_queue() {
        let entries = palette_for(true, SessionState::Gate, true, true);
        assert!(
            !entries
                .iter()
                .find(|entry| entry.id == "send")
                .unwrap()
                .enabled
        );
        assert!(
            !entries
                .iter()
                .find(|entry| entry.id == "queue")
                .unwrap()
                .enabled
        );
        assert!(
            entries
                .iter()
                .find(|entry| entry.id == "deny")
                .unwrap()
                .enabled
        );
    }

    #[test]
    fn every_palette_action_is_mapped() {
        for entry in palette_for(true, SessionState::Gate, true, true) {
            assert!(palette_action(entry.id).is_some(), "{}", entry.id);
        }
    }
}
