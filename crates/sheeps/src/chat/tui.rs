//! Chat TUI: flock sidebar, timeline, composer/gate, overlays and palette.

use std::io;
use std::time::{Duration, Instant};

use crossterm::event::{
    self, Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Position;
use ratatui::style::Color;
use sheeps_chat_proof::{CommandEvidence, PolicyEvidence, PolicyReview};
use sheeps_core::chat::{DecisionKey, SessionId};

use super::coordinator::{ChatCoordinator, SubmitResult};
use super::keys::{ComposerAction, Mode, UiAction, edit_editor, handle_ctrl_c, map_key};
use super::render::{ChatLayout, UiState, draw_with_layout};
use crate::clipboard::ScreenSelection;
use crate::text_editor::{DEFAULT_MAX_VISIBLE_ROWS, TextEditor};
use crate::tui::TerminalGuard;

pub struct App {
    coordinator: ChatCoordinator,
    pub snapshot: Option<super::view::ChatSnapshot>,
    pub composer: TextEditor,
    pub mode: Mode,
    pub sidebar: bool,
    pub scroll_from_bottom: usize,
    pub follow: bool,
    pub palette_query: String,
    pub palette_selected: usize,
    pub notice: Option<String>,
    pub plain: bool,
    pub quit: bool,
    pub diag: String,
    pub screen_selection: ScreenSelection,
    pub last_buffer: Option<Buffer>,
    pub layout: ChatLayout,
    composer_dragging: bool,
    esc_armed: Option<Instant>,
    draft_dirty: bool,
    last_tick: Instant,
    last_draft: Instant,
    visible_gate: Option<CommandEvidence>,
    policy_review: Option<PolicyReview>,
    policy_evidence: Option<PolicyEvidence>,
}

impl App {
    pub fn new(mut coordinator: ChatCoordinator, plain: bool) -> Self {
        let policy_review = coordinator.begin_action_policy_review().ok().flatten();
        let mut composer = TextEditor::new();
        if let Ok(Some(draft)) = coordinator.draft() {
            composer.set_text(&draft.body);
            let len = composer.text().chars().count();
            let target = draft.cursor.min(len);
            for _ in target..len {
                composer.move_left(false);
            }
        }
        let mut app = Self {
            coordinator,
            snapshot: None,
            composer,
            mode: Mode::Composer,
            sidebar: true,
            scroll_from_bottom: 0,
            follow: true,
            palette_query: String::new(),
            palette_selected: 0,
            notice: None,
            plain,
            quit: false,
            diag: String::new(),
            screen_selection: ScreenSelection::new(),
            last_buffer: None,
            layout: ChatLayout::default(),
            composer_dragging: false,
            esc_armed: None,
            draft_dirty: false,
            last_tick: Instant::now(),
            last_draft: Instant::now(),
            visible_gate: None,
            policy_review,
            policy_evidence: None,
        };
        if app.policy_review.is_some() {
            app.mode = Mode::PolicyReview;
        }
        app.refresh();
        app
    }

    fn set_notice(&mut self, notice: impl Into<String>) {
        self.notice = Some(notice.into());
    }

    pub fn refresh(&mut self) {
        match self.coordinator.snapshot() {
            Ok(snapshot) => {
                let gate_pending = snapshot.active.gate.is_some();
                let limit_pending = snapshot.active.auto_continue_prompt.is_some();
                if gate_pending && matches!(self.mode, Mode::Composer | Mode::AutoContinuePrompt) {
                    self.mode = Mode::Gate;
                } else if !gate_pending && self.mode == Mode::Gate {
                    self.mode = if limit_pending {
                        Mode::AutoContinuePrompt
                    } else {
                        Mode::Composer
                    };
                } else if !gate_pending && limit_pending && self.mode == Mode::Composer {
                    self.mode = Mode::AutoContinuePrompt;
                } else if !limit_pending && self.mode == Mode::AutoContinuePrompt {
                    self.mode = Mode::Composer;
                }
                if self.palette_selected >= snapshot.active.palette.len() {
                    self.palette_selected = 0;
                }
                self.snapshot = Some(snapshot);
            }
            Err(error) => self.set_notice(error),
        }
        if let Some(notice) = self.coordinator.notice() {
            self.notice = Some(notice.to_owned());
        }
    }

    fn tick(&mut self) {
        if self.last_tick.elapsed() >= Duration::from_millis(250) {
            if let Err(error) = self.coordinator.tick() {
                self.set_notice(error);
            }
            self.last_tick = Instant::now();
            self.refresh();
        }
        if self.draft_dirty && self.last_draft.elapsed() >= Duration::from_millis(500) {
            self.save_draft();
        }
    }

    fn composer_wrap_width(&self) -> usize {
        self.layout.wrap_width.max(1)
    }

    fn ensure_composer_visible(&mut self) {
        let wrap_width = self.composer_wrap_width();
        let visible = self
            .composer
            .desired_height(wrap_width, DEFAULT_MAX_VISIBLE_ROWS);
        self.composer.ensure_cursor_visible(wrap_width, visible);
    }

    fn save_draft(&mut self) {
        self.coordinator
            .save_draft(self.composer.text(), self.composer.cursor_char_index());
        self.draft_dirty = false;
        self.last_draft = Instant::now();
    }

    fn submit(&mut self, force_queue: bool) {
        let text = self.composer.text().to_owned();
        match self.coordinator.submit(&text, force_queue) {
            Ok(SubmitResult::Dispatched) => {
                self.composer.clear();
                self.set_notice("sent");
            }
            Ok(SubmitResult::Queued) => {
                self.composer.clear();
                self.set_notice("queued");
            }
            Ok(SubmitResult::Blocked(reason)) => self.set_notice(reason),
            Ok(SubmitResult::Empty) => {}
            Err(error) => self.set_notice(error),
        }
        self.follow = true;
        self.scroll_from_bottom = 0;
        self.refresh();
    }

    fn decide(&mut self, key: DecisionKey) {
        let Some(gate) = self.visible_gate.take() else {
            self.set_notice("command is not fully visible; enlarge the terminal");
            return;
        };
        match self.coordinator.decide(key, &gate) {
            Ok(()) => {
                self.mode = Mode::Composer;
                self.refresh();
            }
            Err(error) => self.set_notice(error),
        }
    }

    fn cancel(&mut self) {
        match self.coordinator.cancel() {
            Ok(()) => {
                self.set_notice("cancel requested");
                self.refresh();
            }
            Err(error) => self.set_notice(error),
        }
    }

    fn switch_session(&mut self, forward: bool) {
        let Some(snapshot) = &self.snapshot else {
            return;
        };
        let sessions = &snapshot.sessions;
        if sessions.len() < 2 {
            return;
        }
        let current = sessions
            .iter()
            .position(|session| session.active)
            .unwrap_or(0);
        let next = if forward {
            (current + 1) % sessions.len()
        } else if current == 0 {
            sessions.len() - 1
        } else {
            current - 1
        };
        let target: SessionId = sessions[next].id;
        if let Err(error) = self.coordinator.switch_session(target) {
            self.set_notice(error);
        }
        self.refresh();
    }

    fn copy_last(&mut self) {
        let Some(snapshot) = &self.snapshot else {
            return;
        };
        let Some(message) = snapshot
            .active
            .timeline
            .iter()
            .rev()
            .find(|message| !message.is_human)
        else {
            self.set_notice("nothing to copy");
            return;
        };
        let text = message
            .parts
            .iter()
            .flat_map(|part| part.lines.iter())
            .cloned()
            .collect::<Vec<_>>()
            .join("\n");
        if text.is_empty() {
            self.set_notice("nothing to copy");
            return;
        }
        let _ = crate::clipboard::copy(&text);
        let mut stdout = io::stdout();
        let _ = crate::clipboard::emit_osc52(&mut stdout, &text);
        self.set_notice(format!("copied {} bytes", text.len()));
    }

    fn paste_from_clipboard(&mut self) {
        match crate::clipboard::paste() {
            Ok(text) => {
                self.composer.insert_str(&text);
                self.ensure_composer_visible();
                self.draft_dirty = true;
            }
            Err(error) => self.set_notice(error),
        }
    }

    pub fn handle_paste(&mut self, text: &str) {
        if self.mode == Mode::Composer {
            self.composer.insert_str(text);
            self.ensure_composer_visible();
            self.draft_dirty = true;
        }
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent) -> Option<String> {
        let pos = Position::new(mouse.column, mouse.row);
        let in_composer =
            self.mode == Mode::Composer && self.layout.composer_box_area.contains(pos);
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                if in_composer {
                    self.screen_selection.clear();
                    self.composer_dragging = true;
                    let rel_row = mouse.row.saturating_sub(self.layout.composer_text_area.y);
                    let rel_col = mouse
                        .column
                        .saturating_sub(self.layout.composer_text_area.x);
                    let wrap_width = self.composer_wrap_width();
                    self.composer
                        .click_at(rel_row as usize, rel_col as usize, wrap_width);
                    self.ensure_composer_visible();
                } else {
                    self.composer_dragging = false;
                    self.screen_selection.start(mouse.column, mouse.row);
                }
                None
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                if self.composer_dragging {
                    let max_row = self.layout.composer_text_area.height.saturating_sub(1);
                    let rel_row = mouse
                        .row
                        .saturating_sub(self.layout.composer_text_area.y)
                        .min(max_row);
                    let rel_col = mouse
                        .column
                        .saturating_sub(self.layout.composer_text_area.x)
                        .min(self.layout.composer_text_area.width);
                    let wrap_width = self.composer_wrap_width();
                    self.composer
                        .drag_to(rel_row as usize, rel_col as usize, wrap_width);
                    self.ensure_composer_visible();
                } else {
                    self.screen_selection.update(mouse.column, mouse.row);
                }
                None
            }
            MouseEventKind::Up(MouseButton::Left) => {
                if self.composer_dragging {
                    self.composer_dragging = false;
                    return None;
                }
                let copied = self
                    .last_buffer
                    .as_ref()
                    .and_then(|buf| self.screen_selection.finish(buf));
                if let Some(text) = copied {
                    let _ = crate::clipboard::copy(&text);
                    let mut stdout = io::stdout();
                    let _ = crate::clipboard::emit_osc52(&mut stdout, &text);
                    self.set_notice("copied to clipboard");
                    Some(text)
                } else {
                    self.screen_selection.clear();
                    None
                }
            }
            MouseEventKind::ScrollUp => {
                if in_composer {
                    self.composer.scroll_up(1);
                } else {
                    self.scroll_from_bottom = self.scroll_from_bottom.saturating_add(3);
                    self.follow = false;
                }
                None
            }
            MouseEventKind::ScrollDown => {
                if in_composer {
                    let wrap_width = self.composer_wrap_width();
                    let visible = self
                        .layout
                        .composer_visible_rows
                        .clamp(1, DEFAULT_MAX_VISIBLE_ROWS);
                    self.composer.scroll_down(1, wrap_width, visible);
                } else {
                    self.scroll_from_bottom = self.scroll_from_bottom.saturating_sub(3);
                    if self.scroll_from_bottom == 0 {
                        self.follow = true;
                    }
                }
                None
            }
            _ => None,
        }
    }

    fn build_diag(&mut self) {
        let mut lines = vec![
            format!("session {}", self.coordinator.session()),
            format!("flock {}", self.coordinator.flock_id()),
            format!("bot {}", self.coordinator.bot()),
            format!(
                "adapter {} v{}",
                self.coordinator.adapter_id(),
                self.coordinator.manifest().adapter_version
            ),
            format!("schema {}", self.coordinator.manifest().schema_version),
            format!(
                "turn_end {:?} · stream {:?} · steer {}",
                self.coordinator.manifest().capabilities.turn_end,
                self.coordinator.manifest().capabilities.stream,
                self.coordinator.manifest().capabilities.steer
            ),
            format!(
                "tokens {} · cost {} · context {}",
                self.coordinator.manifest().capabilities.tokens,
                self.coordinator.manifest().capabilities.cost,
                self.coordinator.manifest().capabilities.context
            ),
        ];
        match self.coordinator.pending_gates() {
            Ok(gates) => lines.push(format!("pending gates {}", gates.len())),
            Err(error) => lines.push(error),
        }
        if let Some(notice) = &self.notice {
            lines.push(format!("last note {notice}"));
        }
        self.diag = lines.join("\n");
        self.mode = Mode::Diag;
    }

    fn run_action(&mut self, action: ComposerAction) {
        match action {
            ComposerAction::Send => self.submit(false),
            ComposerAction::Queue => self.submit(true),
            ComposerAction::Cancel => self.cancel(),
            ComposerAction::ApproveOnce => self.decide(DecisionKey::ApproveOnce),
            ComposerAction::ApproveTurn => self.decide(DecisionKey::ApproveTurn),
            ComposerAction::ApproveFlock => self.decide(DecisionKey::ApproveFlock),
            ComposerAction::Deny => self.decide(DecisionKey::Deny),
            ComposerAction::ToggleSidebar => self.sidebar = !self.sidebar,
            ComposerAction::OpenQueue => self.mode = Mode::Queue,
            ComposerAction::CopyLast => self.copy_last(),
            ComposerAction::Help => self.mode = Mode::Help,
            ComposerAction::Diag => self.build_diag(),
            ComposerAction::Quiet => {}
            ComposerAction::Quit => self.quit = true,
        }
    }

    fn handle_palette(&mut self, key: KeyEvent) {
        let entries = self
            .snapshot
            .as_ref()
            .map(|snapshot| snapshot.active.palette.clone())
            .unwrap_or_default();
        let filtered = filter_palette(&entries, &self.palette_query);
        match key.code {
            KeyCode::Esc => self.mode = Mode::Composer,
            KeyCode::Up => {
                self.palette_selected = self.palette_selected.saturating_sub(1);
            }
            KeyCode::Down => {
                if !filtered.is_empty() {
                    self.palette_selected = (self.palette_selected + 1) % filtered.len();
                }
            }
            KeyCode::Backspace => {
                self.palette_query.pop();
                self.palette_selected = 0;
            }
            KeyCode::Char(character) => {
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                {
                    self.palette_query.push(character);
                    self.palette_selected = 0;
                }
            }
            KeyCode::Enter => {
                if let Some(entry) = filtered.get(self.palette_selected) {
                    if entry.enabled {
                        if let Some(action) = super::view::palette_action(entry.id) {
                            self.mode = Mode::Composer;
                            self.run_action(action);
                        }
                    } else {
                        self.set_notice(entry.reason);
                    }
                }
            }
            _ => {}
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) {
        self.screen_selection.clear();
        self.composer_dragging = false;
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            match key.code {
                KeyCode::Char('q') => {
                    self.quit = true;
                    return;
                }
                KeyCode::Char('c') => {
                    if self.mode == Mode::Composer && handle_ctrl_c(&mut self.composer) {
                        self.draft_dirty = true;
                        self.set_notice("cleared");
                    } else {
                        self.quit = true;
                    }
                    return;
                }
                KeyCode::Char('[') => {
                    self.switch_session(false);
                    return;
                }
                KeyCode::Char(']') => {
                    self.switch_session(true);
                    return;
                }
                _ => {}
            }
        }
        match self.mode {
            Mode::PolicyReview => {
                if key.code == KeyCode::Char('y') {
                    match self.policy_evidence.as_ref() {
                        Some(evidence) => match self.coordinator.confirm_action_policy(evidence) {
                            Ok(()) => {
                                self.policy_review = None;
                                self.policy_evidence = None;
                                self.mode = Mode::Composer;
                            }
                            Err(error) => self.set_notice(error),
                        },
                        None => {
                            self.set_notice("policy review is not fully visible; resize terminal")
                        }
                    }
                } else {
                    self.policy_review = None;
                    self.policy_evidence = None;
                    self.mode = Mode::Composer;
                    self.set_notice("policy review cancelled; action mediation remains disabled");
                }
                return;
            }
            Mode::Palette => return self.handle_palette(key),
            Mode::Help | Mode::Queue | Mode::Diag => {
                if key.code == KeyCode::Esc {
                    self.mode = Mode::Composer;
                }
                return;
            }
            Mode::Gate => {
                match map_key(Mode::Gate, key) {
                    UiAction::ApproveOnce => self.decide(DecisionKey::ApproveOnce),
                    UiAction::ApproveTurn => self.decide(DecisionKey::ApproveTurn),
                    UiAction::ApproveFlock => self.decide(DecisionKey::ApproveFlock),
                    UiAction::Deny => self.decide(DecisionKey::Deny),
                    _ => {}
                }
                return;
            }
            Mode::AutoContinuePrompt => {
                let choice = match map_key(Mode::AutoContinuePrompt, key) {
                    UiAction::AutoContinueOnce => {
                        Some(sheeps_core::accounts::AutoContinueChoice::Once)
                    }
                    UiAction::AutoContinueAlways => {
                        Some(sheeps_core::accounts::AutoContinueChoice::Always)
                    }
                    UiAction::AutoContinueManual => {
                        Some(sheeps_core::accounts::AutoContinueChoice::Manual)
                    }
                    _ => None,
                };
                if let Some(choice) = choice {
                    match self.coordinator.decide_auto_continue(choice) {
                        Ok(()) => {
                            self.mode = Mode::Composer;
                            self.refresh();
                        }
                        Err(error) => self.set_notice(error),
                    }
                }
                return;
            }
            Mode::Composer => {}
        }
        let wrap_width = self.composer_wrap_width();
        match map_key(Mode::Composer, key) {
            UiAction::Send => self.submit(false),
            UiAction::Queue => self.submit(true),
            UiAction::Newline => {
                edit_editor(key, &mut self.composer, wrap_width);
                self.ensure_composer_visible();
                self.draft_dirty = true;
            }
            UiAction::Paste => self.paste_from_clipboard(),
            UiAction::Interrupt => {
                if handle_ctrl_c(&mut self.composer) {
                    self.draft_dirty = true;
                    self.set_notice("cleared");
                } else {
                    self.quit = true;
                }
            }
            UiAction::Cancel => {
                let now = Instant::now();
                if self
                    .esc_armed
                    .is_some_and(|armed| now.duration_since(armed) < Duration::from_secs(2))
                {
                    self.esc_armed = None;
                    self.cancel();
                } else {
                    self.esc_armed = Some(now);
                    self.set_notice("press esc again to cancel the turn");
                }
            }
            UiAction::ToggleSidebar => self.sidebar = !self.sidebar,
            UiAction::Palette => {
                self.mode = Mode::Palette;
                self.palette_query.clear();
                self.palette_selected = 0;
            }
            UiAction::Help => self.mode = Mode::Help,
            UiAction::CopyLast => self.copy_last(),
            UiAction::Quit => self.quit = true,
            UiAction::Diag => self.build_diag(),
            UiAction::ApproveOnce
            | UiAction::ApproveTurn
            | UiAction::ApproveFlock
            | UiAction::Deny
            | UiAction::AutoContinueOnce
            | UiAction::AutoContinueAlways
            | UiAction::AutoContinueManual => {}
            UiAction::CloseOverlay | UiAction::Ignore => {
                let editing = matches!(
                    key.code,
                    KeyCode::Char(_)
                        | KeyCode::Backspace
                        | KeyCode::Delete
                        | KeyCode::Left
                        | KeyCode::Right
                        | KeyCode::Up
                        | KeyCode::Down
                        | KeyCode::Home
                        | KeyCode::End
                );
                if editing {
                    let changed = edit_editor(key, &mut self.composer, wrap_width);
                    self.ensure_composer_visible();
                    if changed {
                        self.draft_dirty = true;
                    }
                }
            }
        }
    }

    fn ui_state(&self) -> UiState {
        UiState {
            composer: self.composer.clone(),
            mode: self.mode,
            sidebar: self.sidebar,
            scroll_from_bottom: self.scroll_from_bottom,
            palette_query: self.palette_query.clone(),
            palette_selected: self.palette_selected,
            notice: self.notice.clone(),
            plain: self.plain,
            diag: self.diag.clone(),
        }
    }
}

fn filter_palette(
    entries: &[super::view::PaletteEntry],
    query: &str,
) -> Vec<super::view::PaletteEntry> {
    let needle = query.trim().to_ascii_lowercase();
    entries
        .iter()
        .filter(|entry| {
            needle.is_empty()
                || entry.title.to_ascii_lowercase().contains(&needle)
                || entry.id.contains(needle.as_str())
        })
        .cloned()
        .collect()
}

/// Runs the TUI until `ctrl+q` or an I/O error.
pub fn run(coordinator: ChatCoordinator, plain: bool) -> Result<(), String> {
    let guard = TerminalGuard::enter()?;
    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(backend).map_err(|error| format!("terminal: {error}"))?;
    let mut app = App::new(coordinator, plain);
    let result = loop {
        if let Err(error) = draw_frame(&mut terminal, &mut app) {
            break Err(error);
        }
        app.tick();
        if app.quit {
            break Ok(());
        }
        let wait = Duration::from_millis(100);
        match event::poll(wait) {
            Ok(true) => match event::read() {
                Ok(Event::Key(key)) => app.handle_key(key),
                Ok(Event::Mouse(mouse)) => {
                    app.handle_mouse(mouse);
                }
                Ok(Event::Resize(_, _)) => {
                    app.visible_gate = None;
                    app.policy_evidence = None;
                    app.screen_selection.clear();
                    app.composer_dragging = false;
                }
                Ok(Event::Paste(text)) => app.handle_paste(&text),
                Ok(_) => {}
                Err(error) => break Err(format!("event: {error}")),
            },
            Ok(false) => {}
            Err(error) => break Err(format!("poll: {error}")),
        }
    };
    app.save_draft();
    drop(guard);
    result
}

fn draw_frame<B: ratatui::backend::Backend>(
    terminal: &mut Terminal<B>,
    app: &mut App,
) -> Result<(), String> {
    let ui = app.ui_state();
    // The gate id/nonce come from the coordinator-issued snapshot. Only this
    // in-process TUI draw path may mark a gate displayed in the store; a draw
    // made elsewhere (e.g. a TestBackend) never reaches this call.
    let displayed = app
        .snapshot
        .as_ref()
        .and_then(|snapshot| snapshot.active.gate.as_ref())
        .map(|gate| gate.id);
    let mut visible_gate = None;
    let mut policy_capability = None;
    terminal
        .draw(|frame| {
            if let Some(review) = &app.policy_review {
                policy_capability =
                    sheeps_chat_proof::render_policy_review(frame, frame.area(), review, app.plain);
            } else if let Some(snapshot) = &app.snapshot {
                let (gate, layout) = draw_with_layout(snapshot, &ui, frame);
                visible_gate = gate;
                app.layout = layout;
            }
            app.last_buffer = Some(frame.buffer_mut().clone());
            if app.screen_selection.has_drag() {
                let (bg, fg) = if app.plain {
                    (Color::White, Color::Black)
                } else {
                    (Color::Cyan, Color::Black)
                };
                app.screen_selection.highlight(frame.buffer_mut(), bg, fg);
            }
        })
        .map_err(|error| format!("draw: {error}"))?;
    terminal
        .backend_mut()
        .flush()
        .map_err(|error| format!("flush: {error}"))?;
    if let (Some(approval), Some(evidence)) = (displayed, visible_gate.as_ref()) {
        app.coordinator
            .mark_gate_displayed(approval, evidence.nonce())?;
    }
    app.visible_gate = visible_gate;
    if let Some(capability) = policy_capability {
        let evidence = capability.into_evidence();
        app.coordinator.mark_action_policy_displayed(&evidence)?;
        app.policy_evidence = Some(evidence);
    } else if app.policy_review.is_some() {
        app.policy_evidence = None;
    }
    Ok(())
}
