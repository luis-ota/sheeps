//! State machine for the dedicated first-run screen.
//!
//! The screen owns the terminal until the first team is confirmed. It is a
//! state machine, not a wizard with a back stack: `esc` defers and keeps the
//! resume point, `enter` accepts the default on every question.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use sheeps_core::models::{ModelPlan, ModelTier};
use sheeps_core::onboarding::{DetectionReport, DetectionState, EngineScore, OnboardingState};
use sheeps_core::project::ProjectFacts;
use sheeps_core::proposal::SetupProposal;

use super::super::catalog::{self, EngineModels};
use super::chat::{self, Message};
use super::persist::Context;
use crate::clipboard::ScreenSelection;
use crate::text_editor::{DEFAULT_MAX_VISIBLE_ROWS, TextEditor};
use crate::tui::animation::{Fx, Pose};

const ACTIVATION_HOLD: Duration = Duration::from_millis(800);
const HOP_BURST: Duration = Duration::from_millis(320);
const TOAST_HOLD: Duration = Duration::from_millis(2_200);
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
    SheepModel,
    SheepChannel,
    Confirming,
    Creating,
    Done,
    Failed,
}

impl Stage {
    /// The one persisted onboarding state this stage projects.
    pub fn state(self) -> OnboardingState {
        match self {
            Self::Arriving | Self::Welcome => OnboardingState::Welcome,
            Self::CliSelect | Self::Blocked | Self::WaitingInput => OnboardingState::CliSelect,
            Self::Brain | Self::Activating => OnboardingState::Brain,
            Self::TeamChat | Self::Adjusting => OnboardingState::TeamChat,
            Self::Proposal
            | Self::BotsTalk
            | Self::SheepBrain
            | Self::SheepModel
            | Self::SheepChannel => OnboardingState::Proposal,
            Self::Confirming | Self::Creating | Self::Failed => OnboardingState::Confirming,
            Self::Done => OnboardingState::Done,
        }
    }

    /// The stage that resumes at a persisted state.
    pub fn from_state(state: OnboardingState) -> Self {
        match state {
            OnboardingState::Welcome => Self::Welcome,
            OnboardingState::CliSelect => Self::CliSelect,
            OnboardingState::Brain => Self::Brain,
            OnboardingState::TeamChat => Self::TeamChat,
            OnboardingState::Proposal => Self::Proposal,
            OnboardingState::Confirming => Self::Confirming,
            OnboardingState::Done => Self::Done,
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

    /// Whether this stage has a text field to type in. Selection screens
    /// (`bots talk`, per-sheep rows) do not, so they never draw a composer.
    pub fn has_composer(self) -> bool {
        matches!(self, Self::TeamChat | Self::Adjusting)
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

/// Which surface owns an in-progress left-button mouse drag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum MouseDragMode {
    #[default]
    None,
    Composer,
    Screen,
}

/// Geometry and hit targets published by one rendered frame.
#[derive(Debug, Clone, Default)]
pub(crate) struct FrameLayout {
    pub hits: Vec<HitArea>,
    pub composer_rect: Option<Rect>,
    pub composer_text_rect: Option<Rect>,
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
    FallbackClear,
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
    SheepModel(usize),
    SheepChannel(usize),
}

/// One value offered by a picker. `cli default` is a UI choice, never a model id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PickerChoice {
    /// An opaque value from local configuration.
    Value(String),
    /// Delegate model selection to the CLI.
    CliDefault,
}

impl PickerChoice {
    /// Lowercase label; opaque values are shown unchanged.
    pub fn label(&self) -> String {
        match self {
            Self::Value(value) => value.clone(),
            Self::CliDefault => "cli default".to_owned(),
        }
    }

    /// Concrete value, when this is not the CLI-default choice.
    pub fn value(&self) -> Option<String> {
        match self {
            Self::Value(value) => Some(value.clone()),
            Self::CliDefault => None,
        }
    }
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
    pub catalogs: BTreeMap<String, EngineModels>,
    pub facts: Option<ProjectFacts>,
    pub cli_ids: Vec<String>,
    pub cli_selected: usize,
    pub cli_scroll: usize,
    pub engine: Option<String>,
    pub plan: ModelPlan,
    pub degraded_models: bool,
    pub fallback: Option<String>,
    pub brain_focus: usize,
    pub picker: Option<Picker>,
    pub sheep_question: usize,
    pub sheep_phase: SheepPhase,
    pub sheep_focus: usize,
    pub messages: Vec<Message>,
    pub input: TextEditor,
    pub timeline_scroll: usize,
    pub detail: Option<Detail>,
    pub problem: Option<String>,
    pub toast: Option<String>,
    pub toast_until: Option<Instant>,
    pub deferred_once: bool,
    pub motion: bool,
    pub anim_start: Instant,
    pub anim_now: Instant,
    pub anim_frame: u64,
    pub last_anim_step: Instant,
    pub hop_until: Option<Instant>,
    pub arrival: Arrival,
    pub activating_at: Option<Instant>,
    pub activation_status: Option<String>,
    pub(super) team_turn: Option<super::team_brain::Turn>,
    pub hits: Vec<HitArea>,
    pub composer_rect: Option<Rect>,
    pub composer_text_rect: Option<Rect>,
    pub screen_selection: ScreenSelection,
    pub mouse_drag: MouseDragMode,
    pub last_buffer: Option<Buffer>,
    pub pending_copy: Option<String>,
    pub hover: Option<Action>,
    pub needs_redraw: bool,
    pub quit: bool,
    pub(super) last_click: Option<(Action, Instant)>,
}

/// Which per-sheep question is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SheepPhase {
    Brain,
    Model,
    Channel,
}

impl Screen {
    /// Detects engines and builds the screen at the right resume point.
    pub fn new(ctx: Context, motion: bool, unicode: bool) -> Self {
        let report = super::super::detect::detect(&ctx.env, false);
        let catalogs = catalog::discover(&ctx.env, &ctx.workspace_path);
        let facts = ctx
            .draft
            .facts
            .clone()
            .or_else(|| super::super::project::scan(&ctx.workspace_path).ok());
        let cli_ids = selectable_ids(&report);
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
        let existing_plan = ctx
            .existing
            .as_ref()
            .and_then(|config| config.bento.as_ref())
            .filter(|bento| Some(bento.engine.as_str()) == engine.as_deref())
            .and_then(|bento| bento.models.clone());
        let suggested_plan = engine
            .as_ref()
            .and_then(|engine| catalogs.get(engine))
            .map(|models| models.suggested_plan());
        let plan = ctx
            .draft
            .models
            .clone()
            .or(existing_plan)
            .or(suggested_plan)
            .unwrap_or_default();
        let degraded_models = engine
            .as_ref()
            .and_then(|engine| catalogs.get(engine))
            .is_none_or(|models| !models.has_models());
        let fallback = ctx.draft.fallback_cli.clone().or_else(|| {
            engine.as_ref().and_then(|brain| {
                cli_ids
                    .iter()
                    .find(|id| {
                        *id != brain && catalogs.get(*id).is_some_and(|models| models.has_models())
                    })
                    .cloned()
            })
        });
        let mut stage = match ctx.draft.state {
            Some(state) => Stage::from_state(state),
            None if ctx.draft.arrival_seen => Stage::Welcome,
            None => Stage::Arriving,
        };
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
        if matches!(
            stage,
            Stage::Proposal
                | Stage::Confirming
                | Stage::BotsTalk
                | Stage::SheepBrain
                | Stage::SheepModel
                | Stage::SheepChannel
        ) && ctx.draft.proposal.is_none()
        {
            stage = Stage::TeamChat;
        }
        let confirmed = ctx
            .existing
            .as_ref()
            .and_then(|config| config.setup.as_ref())
            .is_some_and(|setup| setup.is_confirmed());
        if stage == Stage::Done && !confirmed {
            stage = if ctx.draft.proposal.is_some() {
                Stage::Confirming
            } else {
                Stage::TeamChat
            };
        }
        let now = Instant::now();
        let mut screen = Self {
            ctx,
            palette: crate::tui::theme::Palette::new(crate::tui::theme::ColorLevel::NoColor),
            unicode,
            stage,
            report,
            catalogs,
            facts,
            cli_ids,
            cli_selected: 0,
            cli_scroll: 0,
            engine,
            plan,
            degraded_models,
            fallback,
            brain_focus: 0,
            picker: None,
            sheep_question: 0,
            sheep_phase: SheepPhase::Brain,
            sheep_focus: 0,
            messages: Vec::new(),
            input: TextEditor::new(),
            timeline_scroll: 0,
            detail: None,
            problem: None,
            toast: None,
            toast_until: None,
            deferred_once: false,
            motion,
            anim_start: now,
            anim_now: now,
            anim_frame: 0,
            last_anim_step: now,
            hop_until: None,
            arrival: Arrival::new(now, !motion),
            activating_at: None,
            activation_status: None,
            team_turn: None,
            hits: Vec::new(),
            composer_rect: None,
            composer_text_rect: None,
            screen_selection: ScreenSelection::new(),
            mouse_drag: MouseDragMode::None,
            last_buffer: None,
            pending_copy: None,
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

    /// Publishes frame hit targets, composer geometry, and the rendered buffer snapshot.
    pub fn publish_layout(&mut self, layout: FrameLayout, buffer: Buffer) {
        self.hits = layout.hits;
        self.composer_rect = layout.composer_rect;
        self.composer_text_rect = layout.composer_text_rect;
        self.last_buffer = Some(buffer);
    }

    /// Shows a brief lowercase toast notification that clears automatically.
    pub fn set_toast(&mut self, message: impl Into<String>, now: Instant) {
        self.toast = Some(message.into());
        self.toast_until = Some(now + TOAST_HOLD);
        self.needs_redraw = true;
    }

    /// Updates the toast notification with the outcome of a clipboard copy.
    pub fn report_copy_result(&mut self, result: Result<(), String>, now: Instant) {
        match result {
            Ok(()) => self.set_toast("copied to clipboard", now),
            Err(err) => self.set_toast(crate::sanitize::text(&err).to_lowercase(), now),
        }
    }

    /// Takes any text queued for clipboard copy after a completed screen drag.
    pub fn take_pending_copy(&mut self) -> Option<String> {
        self.pending_copy.take()
    }

    /// Current text wrap width for the onboarding composer.
    pub fn composer_wrap_width(&self) -> usize {
        self.composer_text_rect
            .map_or(72, |rect| usize::from(rect.width).max(1))
    }

    /// Keeps the composer cursor visible within the auto-growing viewport.
    pub fn ensure_composer_cursor_visible(&mut self) {
        let wrap_width = self.composer_wrap_width();
        let visible = self
            .input
            .desired_height(wrap_width, DEFAULT_MAX_VISIBLE_ROWS);
        self.input.ensure_cursor_visible(wrap_width, visible);
    }

    /// Takes trimmed composer text and resets the editor buffer, selection, and scroll.
    pub fn take_composer_text(&mut self) -> String {
        let value = self.input.text().trim().to_owned();
        self.input.clear();
        value
    }

    pub fn action_at(&self, position: Position) -> Option<&Action> {
        self.hits
            .iter()
            .rev()
            .find(|area| area.rect.contains(position))
            .map(|area| &area.action)
    }

    /// Triggers a brief celebratory hop on interactive transitions.
    pub fn trigger_hop(&mut self) {
        if self.motion {
            self.hop_until = Some(self.anim_now + HOP_BURST);
        }
    }

    fn anim_interval(&self) -> Duration {
        match self.stage {
            Stage::Activating | Stage::Creating => Duration::from_millis(100),
            Stage::Done => Duration::from_millis(260),
            Stage::Blocked | Stage::WaitingInput | Stage::Failed => Duration::from_millis(450),
            _ if self.hop_until.is_some_and(|until| self.anim_now < until) => {
                Duration::from_millis(120)
            }
            _ => Duration::from_millis(220),
        }
    }

    /// Advances timers and returns `true` when the screen must be redrawn.
    pub fn tick(&mut self, now: Instant) -> bool {
        self.anim_now = now;
        let mut redraw = self.poll_team_turn(now) || self.stage == Stage::Arriving;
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
        if self.hop_until.is_some_and(|until| now >= until) {
            self.hop_until = None;
            redraw = true;
        }
        if self.toast_until.is_some_and(|until| now >= until) {
            self.toast = None;
            self.toast_until = None;
            redraw = true;
        }
        if self.motion && now.saturating_duration_since(self.last_anim_step) >= self.anim_interval()
        {
            self.anim_frame = self.anim_frame.wrapping_add(1);
            self.last_anim_step = now;
            redraw = true;
        }
        if redraw {
            self.needs_redraw = true;
        }
        self.needs_redraw
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        let stage_deadline = match self.stage {
            Stage::Arriving => self.arrival.next_deadline(self.anim_now, chat::WELCOME),
            Stage::Activating => self.activating_at.map(|started| started + ACTIVATION_HOLD),
            _ => None,
        };
        let anim_deadline = self
            .motion
            .then(|| self.last_anim_step + self.anim_interval());
        let turn_deadline = self
            .team_turn
            .as_ref()
            .map(|_| self.anim_now + Duration::from_millis(100));
        [
            stage_deadline,
            anim_deadline,
            self.toast_until,
            turn_deadline,
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// Content area used by the arrival animation.
    pub fn arrival_frame(&self) -> ArrivalFrame {
        self.arrival.frame(self.anim_now, chat::WELCOME)
    }

    /// Current animated pose for bento. Frozen at resting pose when motion is off.
    pub fn bento_pose(&self) -> Pose {
        if !self.motion {
            return Pose::default();
        }
        let elapsed_ms = self
            .anim_now
            .saturating_duration_since(self.anim_start)
            .as_millis() as u64;
        let natural_blink = (elapsed_ms % 3_600) >= 3_380;
        let idle_hop = (elapsed_ms % 4_400) < 220;
        let reactive_hop = self.hop_until.is_some_and(|until| self.anim_now < until);
        match self.stage {
            Stage::Arriving => Pose {
                hop: self.arrival_frame().hop as u8,
                blink: false,
                fx: if self.arrival.motion_done(self.anim_now) {
                    Fx::Sparkle(((elapsed_ms / 280) % 4) as u8)
                } else {
                    Fx::None
                },
            },
            Stage::Welcome => Pose {
                hop: u8::from(idle_hop || reactive_hop),
                blink: natural_blink,
                fx: Fx::Sparkle(((elapsed_ms / 420) % 4) as u8),
            },
            Stage::Activating | Stage::Creating => Pose {
                hop: u8::from((elapsed_ms / 220) % 3 == 1),
                blink: false,
                fx: Fx::Working(((elapsed_ms / 140) % 4) as u8),
            },
            Stage::Done => Pose {
                hop: u8::from((elapsed_ms / 440) % 3 == 0 || reactive_hop),
                blink: natural_blink,
                fx: Fx::Sparkle(((elapsed_ms / 260) % 4) as u8),
            },
            Stage::Blocked | Stage::WaitingInput | Stage::Failed => Pose {
                hop: 0,
                blink: false,
                fx: Fx::Alert(((elapsed_ms / 450) % 2) as u8),
            },
            Stage::Proposal | Stage::Confirming => Pose {
                hop: u8::from(idle_hop || reactive_hop),
                blink: natural_blink,
                fx: Fx::Sparkle(((elapsed_ms / 520) % 4) as u8),
            },
            _ => Pose {
                hop: u8::from(idle_hop || reactive_hop),
                blink: natural_blink,
                fx: Fx::Working(((elapsed_ms / 440) % 4) as u8),
            },
        }
    }

    /// Spinner glyph for active progress stages, honoring plain and no-motion modes.
    pub fn spinner_glyph(&self) -> &'static str {
        const UNICODE: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
        const ASCII: [&str; 4] = ["|", "/", "-", "\\"];
        if !self.motion {
            return if self.unicode { UNICODE[0] } else { "-" };
        }
        let step = (self
            .anim_now
            .saturating_duration_since(self.anim_start)
            .as_millis()
            / 100) as usize;
        if self.unicode {
            UNICODE[step % UNICODE.len()]
        } else {
            ASCII[step % ASCII.len()]
        }
    }

    /// Normalized progress `[0.0, 1.0]` during activation.
    pub fn activation_progress(&self) -> f32 {
        if !self.motion {
            return 0.65;
        }
        let Some(started) = self.activating_at else {
            return 0.15;
        };
        let elapsed = self
            .anim_now
            .saturating_duration_since(started)
            .as_secs_f32();
        (elapsed / ACTIVATION_HOLD.as_secs_f32()).clamp(0.08, 1.0)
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

    /// Locally observed model configuration for one engine.
    pub fn engine_models(&self, engine: &str) -> Option<&EngineModels> {
        self.catalogs.get(engine)
    }

    /// Authenticated CLIs with a locally verified model catalog, excluding the
    /// brain. A silent CLI config is never promoted to a fallback by guesswork.
    pub fn fallback_candidates(&self) -> Vec<String> {
        let brain = self.engine.as_deref().unwrap_or_default();
        self.cli_ids
            .iter()
            .filter(|id| {
                id.as_str() != brain
                    && self
                        .engine_models(id)
                        .is_some_and(|models| models.has_models())
            })
            .cloned()
            .collect()
    }

    /// `0` on the brain screen: the brain runs alone, with no fallback. There
    /// is no `none` row and no sentinel value.
    pub fn clear_fallback(&mut self) {
        self.fallback = None;
        self.ctx.draft.fallback_cli = None;
        self.toast = Some("no fallback cli".to_owned());
        self.needs_redraw = true;
    }

    /// Model options for one tier. The current choice is first, followed by the
    /// explicit CLI default and only then ids observed in local configuration.
    pub fn model_options(&self, tier: ModelTier) -> Vec<PickerChoice> {
        let current = self
            .plan
            .get(tier)
            .map(|model| PickerChoice::Value(model.to_owned()))
            .unwrap_or(PickerChoice::CliDefault);
        let mut options = vec![current.clone()];
        if current != PickerChoice::CliDefault {
            options.push(PickerChoice::CliDefault);
        }
        if let Some(engine) = self.engine.as_ref() {
            if let Some(models) = self.engine_models(engine) {
                for model in &models.models {
                    let choice = PickerChoice::Value(model.clone());
                    if !options.contains(&choice) {
                        options.push(choice);
                    }
                }
            }
        }
        options
    }

    /// Model options for one sheep, using the same no-guess rule.
    pub fn sheep_model_options(&self, index: usize) -> Vec<PickerChoice> {
        let Some(sheep) = self
            .proposal()
            .and_then(|proposal| proposal.sheep.get(index))
        else {
            return vec![PickerChoice::CliDefault];
        };
        let current = sheep
            .model
            .clone()
            .map(PickerChoice::Value)
            .unwrap_or(PickerChoice::CliDefault);
        let mut options = vec![current.clone()];
        if current != PickerChoice::CliDefault {
            options.push(PickerChoice::CliDefault);
        }
        if let Some(models) = self.engine_models(&sheep.cli) {
            for model in &models.models {
                let choice = PickerChoice::Value(model.clone());
                if !options.contains(&choice) {
                    options.push(choice);
                }
            }
        }
        options
    }

    /// Options of the open picker after the filter.
    pub fn picker_options(&self) -> Vec<PickerChoice> {
        let Some(picker) = &self.picker else {
            return Vec::new();
        };
        let options = match &picker.kind {
            PickerKind::Tier(tier) => self.model_options(*tier),
            PickerKind::Fallback => self
                .fallback_candidates()
                .into_iter()
                .map(PickerChoice::Value)
                .collect(),
            PickerKind::SheepCli(_) => self
                .cli_ids
                .iter()
                .cloned()
                .map(PickerChoice::Value)
                .collect(),
            PickerKind::SheepModel(index) => self.sheep_model_options(*index),
            PickerKind::SheepChannel(_) => self
                .proposal()
                .map(|proposal| {
                    proposal
                        .channels
                        .iter()
                        .cloned()
                        .map(PickerChoice::Value)
                        .collect()
                })
                .unwrap_or_default(),
        };
        let query = picker.query.to_lowercase();
        options
            .into_iter()
            .filter(|option| query.is_empty() || option.label().to_lowercase().contains(&query))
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
        // An unchecked login is never shown as an authenticated one.
        let login = if engine.evidence.login_unchecked {
            "login not checked"
        } else {
            "authenticated"
        };
        format!("{login} · {share}{confidence}")
    }
}

impl Screen {
    /// The one team draft. Everything that reads or edits the proposal goes
    /// through here; the screen never keeps a second copy.
    pub fn proposal(&self) -> Option<&SetupProposal> {
        self.ctx.draft.proposal.as_ref()
    }

    /// The project line typed in the chat, or an empty string.
    pub fn project_line(&self) -> String {
        self.ctx.draft.project.clone().unwrap_or_default()
    }

    /// Whether the bots question was already answered.
    pub fn bots_answered(&self) -> bool {
        self.ctx.draft.bots_asked
    }

    /// Persists the draft with the single onboarding state of this stage. A
    /// failed save is shown as a problem line, never dropped silently.
    pub(super) fn save_draft(&mut self) {
        if self.stage != Stage::Failed {
            self.ctx.draft.state = Some(self.stage.state());
        }
        if let Err(error) = self.ctx.save_draft() {
            self.problem = Some(format!("! {error}"));
            self.needs_redraw = true;
        }
    }

    pub(super) fn seed_conversation(&mut self) {
        let stage = self.stage;
        self.messages = chat::team_chat_intro();
        let project = self.project_line();
        match stage {
            Stage::Proposal
            | Stage::BotsTalk
            | Stage::SheepBrain
            | Stage::SheepModel
            | Stage::SheepChannel => {
                if let Some(proposal) = self.proposal().cloned() {
                    if !project.is_empty() {
                        self.messages.push(Message::human(project.clone()));
                        self.messages
                            .push(chat::suggestion_message(&project, &proposal));
                        if let Some(facts) = &self.facts {
                            self.messages.push(Message::bento(facts.summary()));
                        }
                    }
                    self.messages.push(chat::bots_message(&proposal));
                    if self.bots_answered() {
                        self.messages.push(Message::human(if proposal.bots_talk {
                            "yes"
                        } else {
                            "no"
                        }));
                    }
                }
            }
            Stage::Confirming | Stage::Creating | Stage::Failed => {
                if let Some(proposal) = self.proposal().cloned() {
                    if !project.is_empty() {
                        self.messages.push(Message::human(project.clone()));
                        self.messages
                            .push(chat::suggestion_message(&project, &proposal));
                        if let Some(facts) = &self.facts {
                            self.messages.push(Message::bento(facts.summary()));
                        }
                    }
                    self.messages.push(chat::confirm_message(&proposal));
                }
            }
            Stage::Done => {
                if let Some(proposal) = self.proposal().cloned() {
                    self.messages.push(chat::done_message(&proposal));
                }
            }
            _ => {}
        }
    }

    pub(super) fn mark_arrival_seen(&mut self) {
        if !self.ctx.draft.arrival_seen {
            self.ctx.draft.arrival_seen = true;
            self.save_draft();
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
            Stage::Brain if self.degraded_models => Some(format!(
                "! no local model config for {} · using cli default",
                self.engine.as_deref().unwrap_or("this cli")
            )),
            _ => None,
        };
    }

    pub(super) fn push(&mut self, message: Message) {
        self.messages.push(message);
        self.timeline_scroll = 0;
        self.needs_redraw = true;
    }

    pub(super) fn fail(&mut self, message: String) {
        self.stage = Stage::Failed;
        self.problem = Some(format!("! {message}"));
        self.messages.push(Message::system(message));
        self.needs_redraw = true;
    }
}

/// Ids the person can pick on the CLI screen. Verified engines come first, so
/// the default pick is a verified one when there is one. Engines whose login
/// is unchecked (see `LoginCheck::Manual`) follow; the person still has to
/// choose them explicitly.
pub(super) fn selectable_ids(report: &DetectionReport) -> Vec<String> {
    let verified = report
        .engines
        .iter()
        .filter(|engine| engine.evidence.authenticated && engine.candidate)
        .map(|engine| engine.id().to_owned());
    let unchecked = report
        .manual_login()
        .into_iter()
        .map(|engine| engine.id().to_owned());
    verified.chain(unchecked).collect()
}

#[cfg(test)]
pub(crate) fn test_screen(stage: Stage) -> Screen {
    use sheeps_core::onboarding::{EngineEvidence, assess};
    use sheeps_core::project::{CheckCommand, GitState, ProjectFacts, ProjectKind};

    let dir = std::env::temp_dir().join(format!(
        "sheeps-view-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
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
    screen.cli_ids = selectable_ids(&screen.report);
    screen.engine = Some("opencode".to_owned());
    let mut opencode = EngineModels::new("opencode");
    opencode.configure(Some("provider/model".to_owned()));
    let mut claude = EngineModels::new("claude");
    claude.configure(Some("claude-model".to_owned()));
    screen.catalogs.insert("opencode".to_owned(), opencode);
    screen.catalogs.insert("claude".to_owned(), claude);
    let plan = ModelPlan::uniform(Some("provider/model".to_owned()));
    screen.plan = plan.clone();
    screen.degraded_models = false;
    screen.fallback = Some("claude".to_owned());
    screen.ctx.draft.engine = Some("opencode".to_owned());
    screen.ctx.draft.models = Some(plan);
    screen.ctx.draft.fallback_cli = Some("claude".to_owned());
    screen.ctx.draft.project = Some("a terminal control plane".to_owned());
    screen.ctx.draft.bots_asked = true;
    let mut facts = ProjectFacts::plain("sheeps");
    facts.kind = ProjectKind::Rust;
    facts.git = Some(GitState::Dirty);
    facts.check = Some(CheckCommand::new("cargo", &["test"]));
    screen.facts = Some(facts.clone());
    screen.ctx.draft.facts = Some(facts.clone());
    screen.ctx.draft.proposal = Some(SetupProposal::suggest(
        "a terminal control plane",
        &facts,
        "opencode",
        Some("provider/model"),
    ));
    screen.stage = stage;
    screen.ctx.draft.state = Some(stage.state());
    screen.sync_selection();
    screen.setup_problem();
    screen.messages.clear();
    screen.seed_conversation();
    screen
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;
