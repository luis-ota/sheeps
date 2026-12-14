//! Chat TUI: flock sidebar, timeline, composer/gate, overlays and palette.

use std::collections::HashSet;
use std::io::{self, Write as _};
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
use sheeps_core::chat::{ChatApprovalId, DecisionKey, SessionId, SessionState};

use super::coordinator::{ChatCoordinator, DiffScope, ExportFormat, SubmitResult};
use super::keys::{ComposerAction, Mode, UiAction, edit_editor, handle_ctrl_c, map_key};
use super::render::{ChatLayout, UiState, draw_with_layout};
use crate::clipboard::ScreenSelection;
use crate::text_editor::{DEFAULT_MAX_VISIBLE_ROWS, EditOutcome, TextEditor};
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
    pub queue_selected: usize,
    pub sessions_selected: usize,
    pub diag_selected: usize,
    pub artifact_title: String,
    pub artifact_body: String,
    pub artifact_scroll: usize,
    pub quit_prompt: Option<String>,
    pub quiet: bool,
    pub terminal_focused: bool,
    pub pending_notifications: Vec<String>,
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
    notified_gates: HashSet<ChatApprovalId>,
    was_working: bool,
    last_timeline_seq: u64,
}

impl App {
    pub fn new(mut coordinator: ChatCoordinator, plain: bool) -> Self {
        let policy_review = coordinator.begin_action_policy_review().ok().flatten();
        let mut composer = TextEditor::new();
        if let Ok(Some(draft)) = coordinator.draft() {
            composer.set_text(&draft.body);
            composer.set_cursor(draft.cursor);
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
            queue_selected: 0,
            sessions_selected: 0,
            diag_selected: 0,
            artifact_title: String::new(),
            artifact_body: String::new(),
            artifact_scroll: 0,
            quit_prompt: None,
            quiet: false,
            terminal_focused: true,
            pending_notifications: Vec::new(),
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
            notified_gates: HashSet::new(),
            was_working: false,
            last_timeline_seq: 0,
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

    fn emit_notification(&mut self, message: &str) {
        if self.quiet {
            return;
        }
        let seq = format!("\x07\x1b]9;{message}\x07");
        self.pending_notifications.push(seq.clone());
        let mut stdout = io::stdout();
        let _ = stdout.write_all(seq.as_bytes());
        let _ = stdout.flush();
    }

    pub fn poll_timeline_incremental(&mut self) -> Result<usize, String> {
        let page = self.coordinator.timeline(self.last_timeline_seq, 100)?;
        let count = page.messages.len();
        if let Some(last) = page.messages.last() {
            self.last_timeline_seq = self.last_timeline_seq.max(last.seq);
        }
        Ok(count)
    }

    pub fn refresh(&mut self) {
        let _ = self.poll_timeline_incremental();
        match self.coordinator.snapshot() {
            Ok(snapshot) => {
                if let Some(gate) = &snapshot.active.gate
                    && self.notified_gates.insert(gate.id)
                {
                    self.emit_notification(&format!("sheeps gate: {}", gate.command));
                }
                let is_working = snapshot.active.state == SessionState::Working;
                if self.was_working && !is_working && !self.terminal_focused {
                    self.emit_notification(&format!(
                        "sheeps turn ended: {}",
                        snapshot.active.state.word()
                    ));
                }
                self.was_working = is_working;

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
                if !snapshot.active.queue.is_empty()
                    && self.queue_selected >= snapshot.active.queue.len()
                {
                    self.queue_selected = snapshot.active.queue.len().saturating_sub(1);
                }
                if !snapshot.sessions.is_empty()
                    && self.sessions_selected >= snapshot.sessions.len()
                {
                    self.sessions_selected = snapshot.sessions.len().saturating_sub(1);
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

    fn open_artifact_overlay(&mut self, selector: &str) {
        match self.coordinator.open_artifact(selector) {
            Ok(art) => {
                self.artifact_title = art.title.unwrap_or_else(|| art.kind.word().to_owned());
                self.artifact_body = art.content;
                self.artifact_scroll = 0;
                self.mode = Mode::Artifact;
            }
            Err(error) => {
                self.artifact_title = format!("artifact ({selector})");
                self.artifact_body = format!("unavailable: {error}");
                self.artifact_scroll = 0;
                self.mode = Mode::Artifact;
                self.set_notice(error);
            }
        }
    }

    fn handle_slash_command(&mut self, raw: &str) -> bool {
        let trimmed = raw.trim();
        if !trimmed.starts_with('/') {
            return false;
        }
        let mut parts = trimmed.splitn(2, char::is_whitespace);
        let cmd = parts.next().unwrap_or("");
        let arg = parts.next().unwrap_or("").trim();
        match cmd {
            "/diff" => {
                let Some(scope) = DiffScope::parse(arg) else {
                    self.set_notice("usage: /diff [turn|working|branch]");
                    return true;
                };
                match self.coordinator.capture_diff(scope) {
                    Ok(art) => {
                        self.artifact_title = art.title.unwrap_or_else(|| "git diff".to_owned());
                        self.artifact_body = art.content;
                        self.artifact_scroll = 0;
                        self.mode = Mode::Artifact;
                    }
                    Err(error) => self.set_notice(error),
                }
            }
            "/log" => {
                let lines = if arg.is_empty() {
                    200
                } else {
                    arg.parse::<u64>().unwrap_or(200)
                };
                match self.coordinator.capture_log(lines, &[]) {
                    Ok(art) => {
                        self.artifact_title =
                            art.title.unwrap_or_else(|| "terminal log".to_owned());
                        self.artifact_body = art.content;
                        self.artifact_scroll = 0;
                        self.mode = Mode::Artifact;
                    }
                    Err(error) => self.set_notice(error),
                }
            }
            "/checks" => self.open_artifact_overlay("checks"),
            "/open" => {
                let selector = if arg.is_empty() { "diff" } else { arg };
                self.open_artifact_overlay(selector);
            }
            "/export" => {
                let Some(format) = ExportFormat::parse(arg) else {
                    self.set_notice("usage: /export [md|json|both]");
                    return true;
                };
                match self.coordinator.export_session(format, None, &[]) {
                    Ok(outcome) => {
                        let mut paths = Vec::new();
                        if let Some(p) = outcome.markdown_path {
                            paths.push(p.display().to_string());
                        }
                        if let Some(p) = outcome.json_path {
                            paths.push(p.display().to_string());
                        }
                        self.set_notice(format!("exported: {}", paths.join(", ")));
                    }
                    Err(error) => self.set_notice(error),
                }
            }
            "/attach" => {
                if arg.is_empty() {
                    self.set_notice("usage: /attach <workspace-relative-path>");
                } else {
                    match self.coordinator.attach_file(arg) {
                        Ok(att) => {
                            self.set_notice(format!("attached {} ({}B)", att.path, att.size_bytes))
                        }
                        Err(error) => self.set_notice(error),
                    }
                }
            }
            "/queue" => self.mode = Mode::Queue,
            "/diag" => self.build_diag(),
            "/help" => self.mode = Mode::Help,
            "/sessions" => self.mode = Mode::Sessions,
            "/bots" => match self.coordinator.sessions() {
                Ok(sessions) => {
                    let bots: Vec<String> = sessions
                        .into_iter()
                        .map(|s| format!("{} ({})", s.bot_id, s.state.word()))
                        .collect();
                    self.set_notice(format!("bots: {}", bots.join(", ")));
                }
                Err(error) => self.set_notice(error),
            },
            "/new" => {
                let bot = (!arg.is_empty()).then_some(arg);
                match self.coordinator.create_session(bot, None) {
                    Ok(id) => self.set_notice(format!("switched to new session {id}")),
                    Err(error) => self.set_notice(error),
                }
            }
            "/archive" => {
                let id = self.coordinator.session();
                if let Err(error) = self.coordinator.archive_session(id, true) {
                    self.set_notice(error);
                }
            }
            "/restore" => {
                let id = self.coordinator.session();
                if let Err(error) = self.coordinator.archive_session(id, false) {
                    self.set_notice(error);
                }
            }
            "/approve" => {
                let key = match arg.to_ascii_lowercase().as_str() {
                    "" | "once" => DecisionKey::ApproveOnce,
                    "turn" => DecisionKey::ApproveTurn,
                    "flock" => DecisionKey::ApproveFlock,
                    _ => {
                        self.set_notice("usage: /approve [once|turn|flock]");
                        return true;
                    }
                };
                self.decide(key);
            }
            "/deny" => self.decide(DecisionKey::Deny),
            "/reconnect" => {
                if let Err(error) = self.coordinator.reconnect() {
                    self.set_notice(error);
                }
            }
            "/resume" => {
                if let Err(error) = self.coordinator.resume_session() {
                    self.set_notice(error);
                }
            }
            "/quiet" => {
                self.quiet = !self.quiet;
                self.set_notice(if self.quiet {
                    "notifications: quiet"
                } else {
                    "notifications: enabled"
                });
            }
            _ => {
                self.set_notice(format!("unknown command: {cmd} (try /help)"));
                return true;
            }
        }
        self.composer.clear();
        self.refresh();
        true
    }

    fn submit(&mut self, force_queue: bool) {
        let text = self.composer.text().to_owned();
        if self.handle_slash_command(&text) {
            return;
        }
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
        match crate::clipboard::copy(&text) {
            Ok(()) => self.set_notice(format!("copied {} bytes", text.len())),
            Err(error) => self.set_notice(error),
        }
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
                    .and_then(|buf| self.screen_selection.finish_and_copy(buf));
                match copied {
                    Some(Ok(text)) => {
                        self.set_notice("copied to clipboard");
                        Some(text)
                    }
                    Some(Err(error)) => {
                        self.set_notice(error);
                        None
                    }
                    None => {
                        self.screen_selection.clear();
                        None
                    }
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
        self.diag = match self.coordinator.diag_summary() {
            Ok(summary) => summary,
            Err(error) => error,
        };
        self.diag_selected = 0;
        self.mode = Mode::Diag;
    }

    fn request_quit(&mut self) {
        match self.coordinator.can_quit_safely() {
            Ok(Some(prompt)) => {
                self.quit_prompt = Some(prompt);
                self.mode = Mode::QuitConfirm;
            }
            Ok(None) | Err(_) => {
                self.quit = true;
            }
        }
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
            ComposerAction::Quiet => {
                self.quiet = !self.quiet;
                self.set_notice(if self.quiet {
                    "notifications: quiet"
                } else {
                    "notifications: enabled"
                });
            }
            ComposerAction::Quit => self.request_quit(),
            ComposerAction::Diff => {
                let _ = self.handle_slash_command("/diff");
            }
            ComposerAction::Log => {
                let _ = self.handle_slash_command("/log");
            }
            ComposerAction::Checks => {
                let _ = self.handle_slash_command("/checks");
            }
            ComposerAction::Export => {
                let _ = self.handle_slash_command("/export");
            }
            ComposerAction::Bots => {
                let _ = self.handle_slash_command("/bots");
            }
            ComposerAction::Sessions => self.mode = Mode::Sessions,
            ComposerAction::NewSession => {
                let _ = self.handle_slash_command("/new");
            }
            ComposerAction::ArchiveSession => {
                let _ = self.handle_slash_command("/archive");
            }
            ComposerAction::Reconnect => {
                let _ = self.handle_slash_command("/reconnect");
            }
            ComposerAction::ResumeSession => {
                let _ = self.handle_slash_command("/resume");
            }
            ComposerAction::OpenArtifact => {
                let _ = self.handle_slash_command("/open");
            }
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
                    self.request_quit();
                    return;
                }
                KeyCode::Char('c') => {
                    if self.mode == Mode::Composer && handle_ctrl_c(&mut self.composer) {
                        self.draft_dirty = true;
                        self.set_notice("cleared");
                    } else {
                        self.request_quit();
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
            Mode::Help => {
                if key.code == KeyCode::Esc {
                    self.mode = Mode::Composer;
                }
                return;
            }
            Mode::Artifact => {
                match map_key(Mode::Artifact, key) {
                    UiAction::CloseOverlay => self.mode = Mode::Composer,
                    UiAction::MoveUp => {
                        self.artifact_scroll = self.artifact_scroll.saturating_sub(1)
                    }
                    UiAction::MoveDown => {
                        self.artifact_scroll = self.artifact_scroll.saturating_add(1)
                    }
                    _ => {}
                }
                return;
            }
            Mode::Queue => {
                let len = self
                    .snapshot
                    .as_ref()
                    .map(|s| s.active.queue.len())
                    .unwrap_or(0);
                match map_key(Mode::Queue, key) {
                    UiAction::CloseOverlay => self.mode = Mode::Composer,
                    UiAction::MoveUp => {
                        self.queue_selected = self.queue_selected.saturating_sub(1);
                    }
                    UiAction::MoveDown => {
                        if len > 0 {
                            self.queue_selected = (self.queue_selected + 1).min(len - 1);
                        }
                    }
                    UiAction::CancelQueueItem => {
                        if let Some(seq) = self
                            .snapshot
                            .as_ref()
                            .and_then(|s| s.active.queue.get(self.queue_selected))
                            .map(|r| r.seq)
                        {
                            if let Err(err) = self.coordinator.cancel_queue_item(seq) {
                                self.set_notice(err);
                            }
                            self.refresh();
                        }
                    }
                    UiAction::ResendQueueItem => {
                        if let Some(seq) = self
                            .snapshot
                            .as_ref()
                            .and_then(|s| s.active.queue.get(self.queue_selected))
                            .map(|r| r.seq)
                        {
                            if let Err(err) = self.coordinator.resend_queue_item(seq) {
                                self.set_notice(err);
                            }
                            self.refresh();
                        }
                    }
                    UiAction::MarkDelivered => {
                        if let Some(seq) = self
                            .snapshot
                            .as_ref()
                            .and_then(|s| s.active.queue.get(self.queue_selected))
                            .map(|r| r.seq)
                        {
                            if let Err(err) = self
                                .coordinator
                                .mark_queue_item_delivered(seq, "confirmed in queue overlay")
                            {
                                self.set_notice(err);
                            }
                            self.refresh();
                        }
                    }
                    _ => {}
                }
                return;
            }
            Mode::Diag => {
                match map_key(Mode::Diag, key) {
                    UiAction::CloseOverlay => self.mode = Mode::Composer,
                    UiAction::RevokeGrant => {
                        if let Ok(grants) = self.coordinator.active_grants()
                            && let Some(grant) = grants.get(self.diag_selected)
                        {
                            let id = grant.id;
                            if let Err(err) = self.coordinator.revoke_grant(id) {
                                self.set_notice(err);
                            }
                            self.build_diag();
                        }
                    }
                    _ => {}
                }
                return;
            }
            Mode::Sessions => {
                let len = self
                    .snapshot
                    .as_ref()
                    .map(|s| s.sessions.len())
                    .unwrap_or(0);
                match map_key(Mode::Sessions, key) {
                    UiAction::CloseOverlay => self.mode = Mode::Composer,
                    UiAction::MoveUp => {
                        self.sessions_selected = self.sessions_selected.saturating_sub(1);
                    }
                    UiAction::MoveDown => {
                        if len > 0 {
                            self.sessions_selected = (self.sessions_selected + 1).min(len - 1);
                        }
                    }
                    UiAction::Select => {
                        if let Some(id) = self
                            .snapshot
                            .as_ref()
                            .and_then(|s| s.sessions.get(self.sessions_selected))
                            .map(|r| r.id)
                        {
                            if let Err(err) = self.coordinator.switch_session(id) {
                                self.set_notice(err);
                            }
                            self.mode = Mode::Composer;
                            self.refresh();
                        }
                    }
                    UiAction::ArchiveSession => {
                        if let Some((id, archived)) = self
                            .snapshot
                            .as_ref()
                            .and_then(|s| s.sessions.get(self.sessions_selected))
                            .map(|r| (r.id, r.archived))
                        {
                            if let Err(err) = self.coordinator.archive_session(id, !archived) {
                                self.set_notice(err);
                            }
                            self.refresh();
                        }
                    }
                    UiAction::NewSession => {
                        if let Err(err) = self.coordinator.create_session(None, None) {
                            self.set_notice(err);
                        }
                        self.mode = Mode::Composer;
                        self.refresh();
                    }
                    _ => {}
                }
                return;
            }
            Mode::QuitConfirm => {
                match map_key(Mode::QuitConfirm, key) {
                    UiAction::QuitConfirmYes => self.quit = true,
                    UiAction::QuitConfirmNo => {
                        self.quit_prompt = None;
                        self.mode = Mode::Composer;
                    }
                    _ => {}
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
                        Err(error) => {
                            self.refresh();
                            if self
                                .snapshot
                                .as_ref()
                                .is_none_or(|s| s.active.auto_continue_prompt.is_none())
                            {
                                self.mode = Mode::Composer;
                            }
                            self.set_notice(error);
                        }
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
            UiAction::Quit => self.request_quit(),
            UiAction::Diag => self.build_diag(),
            UiAction::ApproveOnce
            | UiAction::ApproveTurn
            | UiAction::ApproveFlock
            | UiAction::Deny
            | UiAction::AutoContinueOnce
            | UiAction::AutoContinueAlways
            | UiAction::AutoContinueManual
            | UiAction::QuitConfirmYes
            | UiAction::QuitConfirmNo
            | UiAction::MoveUp
            | UiAction::MoveDown
            | UiAction::Select
            | UiAction::CancelQueueItem
            | UiAction::ResendQueueItem
            | UiAction::MarkDelivered
            | UiAction::RevokeGrant
            | UiAction::ArchiveSession
            | UiAction::NewSession => {}
            UiAction::CloseOverlay | UiAction::Ignore => {
                match self.composer.handle_key(key, wrap_width) {
                    EditOutcome::Changed => {
                        self.ensure_composer_visible();
                        self.draft_dirty = true;
                    }
                    EditOutcome::Moved => {
                        self.ensure_composer_visible();
                    }
                    EditOutcome::Ignored => {}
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
            queue_selected: self.queue_selected,
            sessions_selected: self.sessions_selected,
            diag_selected: self.diag_selected,
            artifact_title: self.artifact_title.clone(),
            artifact_body: self.artifact_body.clone(),
            artifact_scroll: self.artifact_scroll,
            quit_prompt: self.quit_prompt.clone(),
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
                Ok(Event::FocusGained) => app.terminal_focused = true,
                Ok(Event::FocusLost) => app.terminal_focused = false,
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
