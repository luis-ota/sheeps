//! State machine for the dedicated first-run screen.
//!
//! The screen owns the terminal until the first team is confirmed. It is a
//! state machine, not a wizard with a back stack: `esc` defers and keeps the
//! resume point, `enter` accepts the default on every question.

use std::time::{Duration, Instant};

use ratatui::layout::{Position, Rect};
use sheeps_core::models::{ModelPlan, ModelTier, can_serve_tiers, options_for};
use sheeps_core::onboarding::{DetectionReport, DetectionState, EngineScore};
use sheeps_core::proposal::SetupProposal;

use super::chat::{self, Message};
use super::persist::Context;

const ACTIVATION_HOLD: Duration = Duration::from_millis(800);
const WALK_FRAME: u64 = 120;
const HOP_FRAME: u64 = 180;
const TYPE_FRAME: u64 = 25;
const WALK_CELLS: u64 = 5;
const HOP_FRAMES: u64 = 3;
pub(crate) const CLI_VISIBLE: usize = 6;
pub(crate) const PICKER_VISIBLE: usize = 8;

/// One screen of the first run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stage {
    Arriving,
    Welcome,
    CliSelect,
    Blocked,
    WaitingInput,
    Brain,
    Activating,
    TeamChat,
    Proposal,
    Adjusting,
    BotsTalk,
    SheepBrain,
    SheepChannel,
    Confirming,
    Creating,
    Done,
    Failed,
}

impl Stage {
    /// Persisted resume name.
    pub fn resume_name(self) -> &'static str {
        match self {
            Self::Arriving | Self::Welcome => "welcome",
            Self::CliSelect | Self::Blocked | Self::WaitingInput => "cli_select",
            Self::Brain | Self::Activating => "brain",
            Self::TeamChat | Self::Adjusting => "team_chat",
            Self::Proposal | Self::BotsTalk | Self::SheepBrain | Self::SheepChannel => "proposal",
            Self::Confirming | Self::Creating | Self::Failed => "confirming",
            Self::Done => "setup_done",
        }
    }

    /// Step counter shown in the header, when there is one.
    pub fn counter(self) -> Option<&'static str> {
        match self {
            Self::Arriving | Self::Welcome => None,
            Self::CliSelect | Self::Blocked | Self::WaitingInput => Some("1/3"),
            Self::Brain => Some("2/3"),
            _ => Some("3/3"),
        }
    }

    /// Whether the stage is a chat with the composer.
    pub fn is_chat(self) -> bool {
        matches!(
            self,
            Self::TeamChat
                | Self::Adjusting
                | Self::BotsTalk
                | Self::SheepBrain
                | Self::SheepChannel
        )
    }

    fn from_resume(name: &str) -> Option<Self> {
        match name {
            "welcome" => Some(Self::Welcome),
            "cli_select" => Some(Self::CliSelect),
            "brain" => Some(Self::Brain),
            "team_chat" => Some(Self::TeamChat),
            "proposal" => Some(Self::Proposal),
            "confirming" => Some(Self::Confirming),
            "setup_done" => Some(Self::Done),
            _ => None,
        }
    }
}

/// Arrival clock: five cells of walk, one hop and then the typed bubble.
#[derive(Debug, Clone)]
pub(crate) struct Arrival {
    start: Instant,
    instant: bool,
}

/// One frame of the arrival animation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ArrivalFrame {
    /// Cells walked from the left edge of the content area.
    pub x: u16,
    /// One row up while hopping.
    pub hop: u16,
    /// Characters of the bubble already typed.
    pub typed: usize,
}

impl Arrival {
    pub fn new(now: Instant, instant: bool) -> Self {
        Self {
            start: now,
            instant,
        }
    }

    pub fn complete(&mut self) {
        self.instant = true;
    }

    pub fn frame(&self, now: Instant, bubble: &str) -> ArrivalFrame {
        if self.instant {
            return ArrivalFrame {
                x: WALK_CELLS as u16,
                hop: 0,
                typed: bubble.chars().count(),
            };
        }
        let elapsed = now.saturating_duration_since(self.start).as_millis() as u64;
        let walk_ms = WALK_CELLS * WALK_FRAME;
        let hop_ms = HOP_FRAMES * HOP_FRAME;
        if elapsed < walk_ms {
            return ArrivalFrame {
                x: (elapsed / WALK_FRAME) as u16,
                hop: 0,
                typed: 0,
            };
        }
        if elapsed < walk_ms + hop_ms {
            let hop_step = (elapsed - walk_ms) / HOP_FRAME;
            return ArrivalFrame {
                x: WALK_CELLS as u16,
                hop: u16::from(hop_step < 2),
                typed: 0,
            };
        }
        let typed = ((elapsed - walk_ms - hop_ms) / TYPE_FRAME) as usize;
        ArrivalFrame {
            x: WALK_CELLS as u16,
            hop: 0,
            typed: typed.min(bubble.chars().count()),
        }
    }

    /// Motion is over once the sheep landed; typing may continue after it.
    pub fn motion_done(&self, now: Instant) -> bool {
        self.instant
            || now.saturating_duration_since(self.start).as_millis() as u64
                >= WALK_CELLS * WALK_FRAME + HOP_FRAMES * HOP_FRAME
    }

    pub fn typing_done(&self, now: Instant, bubble: &str) -> bool {
        self.frame(now, bubble).typed >= bubble.chars().count()
    }

    /// Next instant at which the frame changes.
    pub fn next_deadline(&self, now: Instant, bubble: &str) -> Option<Instant> {
        if self.instant || self.typing_done(now, bubble) {
            return None;
        }
        let elapsed = now.saturating_duration_since(self.start).as_millis() as u64;
        let walk_ms = WALK_CELLS * WALK_FRAME;
        let hop_ms = HOP_FRAMES * HOP_FRAME;
        let step = if elapsed < walk_ms {
            WALK_FRAME
        } else if elapsed < walk_ms + hop_ms {
            HOP_FRAME
        } else {
            TYPE_FRAME
        };
        Some(self.start + Duration::from_millis(elapsed / step * step + step))
    }
}

/// Editable single-field composer with a cursor.
#[derive(Debug, Clone, Default)]
pub(crate) struct TextInput {
    pub text: String,
    cursor: usize,
}

impl TextInput {
    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty()
    }

    pub fn take(&mut self) -> String {
        let value = self.text.trim().to_owned();
        self.text.clear();
        self.cursor = 0;
        value
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
    }

    pub fn insert(&mut self, ch: char) {
        self.cursor = self.cursor.min(self.text.len());
        self.text.insert(self.cursor, ch);
        self.cursor += ch.len_utf8();
    }

    pub fn newline(&mut self) {
        self.insert('\n');
    }

    pub fn backspace(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let previous = self.text[..self.cursor]
            .chars()
            .next_back()
            .map(char::len_utf8)
            .unwrap_or(0);
        let cursor = self.cursor - previous;
        self.text.replace_range(cursor..self.cursor, "");
        self.cursor = cursor;
    }

    pub fn delete(&mut self) {
        if self.cursor >= self.text.len() {
            return;
        }
        let next = self.text[self.cursor..]
            .chars()
            .next()
            .map(char::len_utf8)
            .unwrap_or(0);
        self.text.replace_range(self.cursor..self.cursor + next, "");
    }

    pub fn left(&mut self) {
        if let Some((index, _)) = self.text[..self.cursor].char_indices().next_back() {
            self.cursor = index;
        }
    }

    pub fn right(&mut self) {
        if let Some(ch) = self.text[self.cursor..].chars().next() {
            self.cursor += ch.len_utf8();
        }
    }

    pub fn home(&mut self) {
        self.cursor = 0;
    }

    pub fn end(&mut self) {
        self.cursor = self.text.len();
    }
}

/// One clickable area of the current frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HitArea {
    pub rect: Rect,
    pub action: Action,
}

/// Every action reachable by mouse and keyboard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Action {
    Start,
    CliRow(usize),
    CliConfirm,
    CliRescan,
    ExplainCli,
    ExplainBrain,
    ExplainWelcome,
    ExplainProblem,
    BrainAccept,
    Defer,
    Tier(ModelTier),
    FallbackRow,
    PickerRow(usize),
    PickerClose,
    ProposalCreate,
    ProposalAdjust,
    ProposalRestart,
    ProposalDetails,
    SheepLine(usize),
    BotsNo,
    BotsYes,
    SheepRow(usize),
    ConfirmCreate,
    ConfirmDeny,
    ConfirmDetails,
    Composer,
    Done,
    CloseDetail,
}

/// What a picker is choosing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PickerKind {
    Tier(ModelTier),
    Fallback,
    SheepCli(usize),
    SheepChannel(usize),
}

/// Inline picker over a filtered list.
#[derive(Debug, Clone)]
pub(crate) struct Picker {
    pub kind: PickerKind,
    pub query: String,
    pub selected: usize,
    pub scroll: usize,
}

impl Picker {
    pub(super) fn new(kind: PickerKind) -> Self {
        Self {
            kind,
            query: String::new(),
            selected: 0,
            scroll: 0,
        }
    }
}

/// A blocking overlay with one short explanation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Detail {
    pub title: String,
    pub lines: Vec<String>,
}

/// The onboarding screen and its draft.
pub(crate) struct Screen {
    pub ctx: Context,
    pub palette: crate::tui::theme::Palette,
    pub unicode: bool,
    pub stage: Stage,
    pub report: DetectionReport,
    pub cli_ids: Vec<String>,
    pub cli_selected: usize,
    pub cli_scroll: usize,
    pub engine: Option<String>,
    pub plan: ModelPlan,
    pub degraded_models: bool,
    pub fallback: Option<String>,
    pub brain_focus: usize,
    pub picker: Option<Picker>,
    pub project: String,
    pub proposal: Option<SetupProposal>,
    pub bots_talk: bool,
    pub bots_answered: bool,
    pub sheep_question: usize,
    pub sheep_phase: SheepPhase,
    pub sheep_focus: usize,
    pub adjust_rounds: u8,
    pub messages: Vec<Message>,
    pub input: TextInput,
    pub timeline_scroll: usize,
    pub detail: Option<Detail>,
    pub problem: Option<String>,
    pub toast: Option<String>,
    pub deferred_once: bool,
    pub arrival: Arrival,
    pub activating_at: Option<Instant>,
    pub hits: Vec<HitArea>,
    pub hover: Option<Action>,
    pub needs_redraw: bool,
    pub quit: bool,
    pub(super) last_click: Option<(Action, Instant)>,
}

/// Which per-sheep question is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SheepPhase {
    Brain,
    Channel,
}

impl Screen {
    /// Detects engines and builds the screen at the right resume point.
    pub fn new(ctx: Context, motion: bool, unicode: bool) -> Self {
        let report = super::super::detect::detect(&ctx.env, false);
        let cli_ids = authenticated_ids(&report);
        let engine = ctx
            .existing
            .as_ref()
            .and_then(|config| config.bento.as_ref().map(|bento| bento.engine.clone()))
            .or_else(|| {
                ctx.existing
                    .as_ref()
                    .and_then(|config| config.engine.default.clone())
            })
            .or_else(|| ctx.draft.engine.clone())
            .or_else(|| report.recommended_id().map(str::to_owned));
        let mut degraded_models = false;
        let plan = match (
            &ctx.draft.simple_model,
            &ctx.draft.medium_model,
            &ctx.draft.complex_model,
        ) {
            (Some(simple), Some(medium), Some(complex)) => ModelPlan {
                simple: simple.clone(),
                medium: medium.clone(),
                complex: complex.clone(),
            },
            _ => match engine.as_deref().and_then(ModelPlan::defaults) {
                Some(plan) => plan,
                None => {
                    degraded_models = true;
                    ModelPlan::uniform(engine.as_deref().unwrap_or("engine"))
                }
            },
        };
        let fallback = ctx
            .draft
            .fallback_cli
            .clone()
            .filter(|value| value != "none")
            .or_else(|| {
                engine.as_ref().and_then(|brain| {
                    cli_ids
                        .iter()
                        .find(|id| *id != brain && can_serve_tiers(id))
                        .cloned()
                })
            });
        let proposal = ctx.draft.proposal();
        let bots_answered = ctx.draft.bots_talk.is_some();
        let mut stage = ctx
            .draft
            .stage
            .as_deref()
            .and_then(Stage::from_resume)
            .unwrap_or(if ctx.draft.arrival_seen {
                Stage::Welcome
            } else {
                Stage::Arriving
            });
        if matches!(stage, Stage::CliSelect) && cli_ids.is_empty() {
            stage = if report.state == DetectionState::Blocked {
                Stage::Blocked
            } else {
                Stage::WaitingInput
            };
        }
        if matches!(stage, Stage::Brain) && engine.is_none() {
            stage = Stage::CliSelect;
        }
        if matches!(stage, Stage::Proposal | Stage::Confirming) && proposal.is_none() {
            stage = Stage::TeamChat;
        }
        let project = ctx.draft.project.clone().unwrap_or_default();
        let ctx_bots_talk = ctx.draft.bots_talk.unwrap_or(false);
        let ctx_adjust_rounds = ctx.draft.adjust_rounds;
        let mut screen = Self {
            ctx,
            palette: crate::tui::theme::Palette::new(crate::tui::theme::ColorLevel::NoColor),
            unicode,
            stage,
            report,
            cli_ids,
            cli_selected: 0,
            cli_scroll: 0,
            engine,
            plan,
            degraded_models,
            fallback,
            brain_focus: 0,
            picker: None,
            project,
            proposal,
            bots_talk: ctx_bots_talk,
            bots_answered,
            sheep_question: 0,
            sheep_phase: SheepPhase::Brain,
            sheep_focus: 0,
            adjust_rounds: ctx_adjust_rounds,
            messages: Vec::new(),
            input: TextInput::default(),
            timeline_scroll: 0,
            detail: None,
            problem: None,
            toast: None,
            deferred_once: false,
            arrival: Arrival::new(Instant::now(), !motion),
            activating_at: None,
            hits: Vec::new(),
            hover: None,
            needs_redraw: true,
            quit: false,
            last_click: None,
        };
        if screen.stage == Stage::Welcome {
            screen.mark_arrival_seen();
        }
        screen.seed_conversation();
        screen.sync_selection();
        screen.setup_problem();
        screen
    }

    /// Latest hit map, published by the renderer.
    pub fn publish_frame(&mut self, _area: Rect, hits: Vec<HitArea>) {
        self.hits = hits;
    }

    pub fn action_at(&self, position: Position) -> Option<&Action> {
        self.hits
            .iter()
            .rev()
            .find(|area| area.rect.contains(position))
            .map(|area| &area.action)
    }

    /// Advances timers and returns `true` when the screen must be redrawn.
    pub fn tick(&mut self, now: Instant) -> bool {
        let mut redraw = self.stage == Stage::Arriving;
        if self.stage == Stage::Arriving && self.arrival.typing_done(now, chat::WELCOME) {
            self.stage = Stage::Welcome;
            self.mark_arrival_seen();
            redraw = true;
        }
        if self.stage == Stage::Activating {
            if let Some(started) = self.activating_at {
                if now.saturating_duration_since(started) >= ACTIVATION_HOLD {
                    self.open_chat();
                    redraw = true;
                }
            } else {
                self.activating_at = Some(now);
                redraw = true;
            }
        }
        if redraw {
            self.needs_redraw = true;
        }
        self.needs_redraw
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        match self.stage {
            Stage::Arriving => self.arrival.next_deadline(Instant::now(), chat::WELCOME),
            Stage::Activating => self.activating_at.map(|started| started + ACTIVATION_HOLD),
            _ => None,
        }
    }

    /// Content area used by the arrival animation.
    pub fn arrival_frame(&self) -> ArrivalFrame {
        self.arrival.frame(Instant::now(), chat::WELCOME)
    }

    /// Engine row ids, in detection rank order.
    pub fn cli_engines(&self) -> Vec<&EngineScore> {
        self.cli_ids
            .iter()
            .filter_map(|id| self.report.engine(id))
            .collect()
    }

    pub fn selected_engine_id(&self) -> Option<String> {
        self.cli_ids.get(self.cli_selected).cloned()
    }

    /// Authenticated CLIs that can serve the three tiers and are not the brain.
    pub fn fallback_candidates(&self) -> Vec<String> {
        let brain = self.engine.as_deref().unwrap_or_default();
        self.cli_ids
            .iter()
            .filter(|id| id.as_str() != brain && can_serve_tiers(id))
            .cloned()
            .collect()
    }

    /// Model options for one tier; the current model is always present.
    pub fn model_options(&self, tier: ModelTier) -> Vec<String> {
        let engine = self.engine.clone().unwrap_or_default();
        let mut options = options_for(&engine, tier)
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let current = self.plan.get(tier).to_owned();
        if !options.contains(&current) {
            options.insert(0, current);
        }
        options
    }

    /// Options of the open picker after the filter.
    pub fn picker_options(&self) -> Vec<String> {
        let Some(picker) = &self.picker else {
            return Vec::new();
        };
        let options = match &picker.kind {
            PickerKind::Tier(tier) => self.model_options(*tier),
            PickerKind::Fallback => {
                let mut options = self.fallback_candidates();
                options.push("none".to_owned());
                options
            }
            PickerKind::SheepCli(_) => self.cli_ids.clone(),
            PickerKind::SheepChannel(index) => {
                let _ = index;
                self.proposal
                    .as_ref()
                    .map(|proposal| proposal.channels.clone())
                    .unwrap_or_default()
            }
        };
        let query = picker.query.to_lowercase();
        options
            .into_iter()
            .filter(|option| query.is_empty() || option.to_lowercase().contains(&query))
            .collect()
    }

    /// Percentage of 30-day sessions represented by one engine.
    pub fn session_share(&self, engine: &EngineScore) -> Option<u32> {
        let total: u32 = self
            .cli_engines()
            .iter()
            .map(|item| item.evidence.sessions_30d)
            .sum();
        (total > 0).then(|| (engine.evidence.sessions_30d * 100 + total / 2) / total)
    }

    /// Evidence line for one CLI row, lowercase and single-line.
    pub fn cli_evidence(&self, engine: &EngineScore, recommended: bool) -> String {
        let share = self
            .session_share(engine)
            .map(|percent| format!("{percent}% of sessions in 30d"))
            .unwrap_or_else(|| "no session in 30d".to_owned());
        let confidence = if recommended {
            self.report
                .confidence
                .map(|value| format!(" · {value}"))
                .unwrap_or_default()
        } else {
            String::new()
        };
        format!("authenticated · {share}{confidence}")
    }
}

impl Screen {
    pub(super) fn seed_conversation(&mut self) {
        let stage = self.stage;
        self.messages = chat::team_chat_intro();
        match stage {
            Stage::Proposal | Stage::BotsTalk | Stage::SheepBrain | Stage::SheepChannel => {
                if let Some(proposal) = self.proposal.clone() {
                    if !self.project.is_empty() {
                        self.messages.push(Message::human(self.project.clone()));
                        self.messages
                            .push(chat::suggestion_message(&self.project, &proposal));
                    }
                    self.messages.push(chat::bots_message(&proposal));
                    if self.bots_answered {
                        self.messages.push(Message::human(if self.bots_talk {
                            "yes"
                        } else {
                            "no"
                        }));
                    }
                }
            }
            Stage::Confirming | Stage::Creating | Stage::Failed => {
                if let Some(proposal) = self.proposal.clone() {
                    if !self.project.is_empty() {
                        self.messages.push(Message::human(self.project.clone()));
                        self.messages
                            .push(chat::suggestion_message(&self.project, &proposal));
                    }
                    self.messages.push(chat::confirm_message(&proposal));
                }
            }
            Stage::Done => {
                if let Some(proposal) = &self.proposal {
                    self.messages.push(chat::done_message(proposal));
                }
            }
            _ => {}
        }
    }

    pub(super) fn mark_arrival_seen(&mut self) {
        if !self.ctx.draft.arrival_seen {
            self.ctx.draft.arrival_seen = true;
            let _ = self.ctx.save_draft(self.stage.resume_name());
        }
    }

    pub(super) fn sync_selection(&mut self) {
        if let Some(engine) = &self.engine {
            if let Some(index) = self.cli_ids.iter().position(|id| id == engine) {
                self.cli_selected = index;
            }
        }
        self.clamp_cli_scroll();
    }

    pub(super) fn clamp_cli_scroll(&mut self) {
        if self.cli_selected < self.cli_scroll {
            self.cli_scroll = self.cli_selected;
        }
        if self.cli_selected >= self.cli_scroll + CLI_VISIBLE {
            self.cli_scroll = self.cli_selected + 1 - CLI_VISIBLE;
        }
    }

    pub(super) fn clamp_picker_scroll(&mut self) {
        if let Some(picker) = self.picker.as_mut() {
            if picker.selected < picker.scroll {
                picker.scroll = picker.selected;
            }
            if picker.selected >= picker.scroll + PICKER_VISIBLE {
                picker.scroll = picker.selected + 1 - PICKER_VISIBLE;
            }
        }
    }

    pub(super) fn setup_problem(&mut self) {
        self.problem = match self.stage {
            Stage::Blocked => Some("! no supported cli is installed · bento explains".to_owned()),
            Stage::WaitingInput => Some("! no authenticated cli · bento explains".to_owned()),
            _ if self.degraded_models => Some(format!(
                "! no model catalog for {} · using {} for all tasks",
                self.engine.as_deref().unwrap_or("this cli"),
                self.plan.simple
            )),
            _ => None,
        };
    }

    pub(super) fn push(&mut self, message: Message) {
        self.messages.push(message);
        self.timeline_scroll = 0;
        self.needs_redraw = true;
    }

    pub(super) fn save_resume(&mut self, stage: &str) {
        let _ = self.ctx.save_draft(stage);
    }

    pub(super) fn fail(&mut self, message: String) {
        self.stage = Stage::Failed;
        self.problem = Some(format!("! {message}"));
        self.messages.push(Message::system(message));
        self.needs_redraw = true;
    }
}

pub(super) fn authenticated_ids(report: &DetectionReport) -> Vec<String> {
    report
        .engines
        .iter()
        .filter(|engine| engine.evidence.authenticated && engine.candidate)
        .map(|engine| engine.id().to_owned())
        .collect()
}

#[cfg(test)]
pub(crate) fn test_screen(stage: Stage) -> Screen {
    use sheeps_core::onboarding::{EngineEvidence, assess};
    use sheeps_core::proposal::GitState;

    let dir = std::env::temp_dir().join(format!(
        "sheeps-view-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let ctx = Context::synthetic(dir, None, super::persist::Draft::default());
    let mut screen = Screen::new(ctx, false, true);
    let now = super::persist::now();
    let evidence = ["opencode", "claude"]
        .iter()
        .map(|id| {
            let mut item = EngineEvidence::new(id);
            item.authenticated = true;
            item.sessions_30d = 4;
            item.sessions_7d = 1;
            item.last_session = Some(now);
            item
        })
        .collect::<Vec<_>>();
    screen.report = assess(&evidence, now, 10);
    screen.cli_ids = authenticated_ids(&screen.report);
    screen.engine = Some("opencode".to_owned());
    screen.plan = ModelPlan::defaults("opencode").expect("catalog");
    screen.fallback = Some("claude".to_owned());
    screen.project = "a terminal control plane".to_owned();
    screen.bots_answered = true;
    screen.proposal = Some(SetupProposal::suggest(
        &screen.project,
        "sheeps",
        Some(GitState::Dirty),
        "opencode",
    ));
    screen.stage = stage;
    screen.sync_selection();
    screen.setup_problem();
    screen.messages.clear();
    screen.seed_conversation();
    screen
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;
