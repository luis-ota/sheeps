//! TUI application: ephemeral state, command reducer and port integration.

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::{Position, Rect};

use super::animation::Animation;
use super::commands::{self, CommandContext, CommandId};
use super::input::{self, Gesture, GestureNormalizer, HitMap, HitTarget, InputEvent};
use super::leader::Leader;
use super::runtime::{RuntimeEvent, RuntimePort, TerminalBinding, TerminalSession};
use super::state::{self, BotId, BotStatus, Mode, Overlay, Snapshot};
use super::theme::{ColorLevel, Palette};
use super::ui;

fn env_truthy(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|value| {
        !matches!(
            value.to_string_lossy().trim().to_ascii_lowercase().as_str(),
            "" | "0" | "false" | "no" | "off"
        )
    })
}

fn motion_blocked() -> bool {
    std::env::var_os("SHEEPS_NO_ANIMATION").is_some()
        || env_truthy("SHEEPS_REDUCE_MOTION")
        || env_truthy("SHEEPS_REDUCED_MOTION")
}

#[derive(Debug, Clone)]
pub struct TuiOptions {
    pub plain: bool,
    pub unicode: bool,
    pub animation: bool,
    pub hour: Option<u32>,
    pub color_level: ColorLevel,
}

impl Default for TuiOptions {
    fn default() -> Self {
        Self {
            plain: false,
            unicode: std::env::var_os("TERM").as_deref() != Some("dumb".as_ref()),
            animation: !motion_blocked(),
            hour: None,
            color_level: ColorLevel::detect(),
        }
    }
}

impl TuiOptions {
    pub fn from_plain(plain: bool) -> Self {
        let default = Self::default();
        Self {
            plain,
            unicode: !plain && default.unicode,
            animation: !plain && default.animation,
            hour: default.hour,
            color_level: if plain {
                ColorLevel::NoColor
            } else {
                default.color_level
            },
        }
    }
}

pub struct App {
    pub runtime: Box<dyn RuntimePort>,
    pub events: Option<std::sync::mpsc::Receiver<RuntimeEvent>>,
    pub snapshot: Snapshot,
    pub palette: Palette,
    pub options: TuiOptions,
    pub mode: Mode,
    pub overlay: Overlay,
    pub overlay_before_attach: Option<Overlay>,
    /// State of the integrations overlay.
    pub integrations: super::integration_screen::Screen,
    /// Command the owner confirmed in the integrations overlay. The event loop
    /// takes it, gives the terminal over, and reports how it ended.
    pub external: Option<crate::integrations::ExternalCommand>,
    pub selected_bot_id: Option<BotId>,
    pub selected_row_id: Option<String>,
    pub sidebar_visible: bool,
    pub sidebar_width: u16,
    pub sidebar_resizing: bool,
    pub last_body_width: u16,
    pub sidebar_scroll: usize,
    pub last_sidebar_width: u16,
    pub terminal_scroll: usize,
    pub terminal_follow: bool,
    pub terminal_size: (u16, u16),
    pub terminal_content_rows: u16,
    pub last_resize_sent: (u16, u16),
    pub terminal_inner: Rect,
    pub terminal_origin: Rect,
    pub cursor: Option<Position>,
    pub hits: HitMap,
    pub hover: Option<HitTarget>,
    pub search_query: String,
    pub palette_query: String,
    pub goto_query: String,
    pub overlay_selected: usize,
    pub overlay_scroll: usize,
    pub overlay_entries: usize,
    pub overlay_hit_targets: Vec<HitTarget>,
    /// Commands shown by the contextual menu, in presentation order.
    pub menu_commands: Vec<CommandId>,
    /// Target that produced the current context menu, used for its title.
    pub menu_target: Option<HitTarget>,
    /// Pointer position that opened the context menu; `None` centers it.
    pub menu_anchor: Option<Position>,
    pub leader: Leader,
    pub prefix: bool,
    pub settings_config_path: Option<std::path::PathBuf>,
    pub state_path: Option<std::path::PathBuf>,
    pub capataz: state::panels::CapatazState,
    pub accounts: state::panels::AccountPoolState,
    pub memory: state::panels::MemoryReviewState,
    pub waiting_capacity: Option<state::panels::WaitingCapacityBanner>,
    pub auto_continue_on_limits: bool,
    pub settings_feedback: Option<String>,
    pub toast: Option<String>,
    /// Tracks whether an explicit quit failed so a second confirm force-exits.
    pub quit_confirm_failed: bool,
    /// Set when the loop must end. `Detach` leaves the runtime running;
    /// `Quit` is only set after an explicit shutdown.
    pub exit: Option<state::ExitAction>,
    pub connection_banner: bool,
    /// Explicit reason when the real adapter is not available. The UI never
    /// replaces that error with invented data.
    pub runtime_error: Option<String>,
    /// Marks that the next frame must be redrawn. The TUI loop only calls
    /// `draw` when this is set; mouse movement without a target change
    /// does not cost a full frame.
    pub needs_redraw: bool,
    pub resize_pending: Option<(BotId, Instant)>,
    pub(crate) animation: Animation,
    normalizer: GestureNormalizer,
    last_tick: Instant,
    last_snapshot_tick: Instant,
    pub bindings: std::collections::HashMap<BotId, TerminalBinding>,
    pub terminals: std::collections::HashMap<BotId, TerminalSession>,
    pub canvas: super::canvas::CanvasState,
    pub(crate) screen_selection: crate::clipboard::ScreenSelection,
    pub(crate) last_buffer: Option<ratatui::buffer::Buffer>,
}

impl App {
    pub fn new(mut runtime: Box<dyn RuntimePort>, options: TuiOptions) -> Self {
        let options = TuiOptions {
            hour: options.hour.or_else(|| Some(state::local_hour())),
            ..options
        };
        let (snapshot, runtime_error) = match runtime.snapshot() {
            Ok(snapshot) => (snapshot, None),
            Err(error) => (Snapshot::empty(), Some(error)),
        };
        let connection_banner = runtime_error.is_some();
        let events = runtime.subscribe().ok();
        let selected_bot_id = snapshot.bots.first().map(|bot| bot.id);
        let palette = Palette::new(options.color_level);
        let animation = Animation::new(options.animation, Instant::now());
        let settings_config_path = crate::config_store::config_file();
        let state_path = crate::paths::state_dir().map(|dir| dir.join("state.sqlite3"));
        let auto_continue_on_limits =
            crate::config_store::auto_continue_enabled(settings_config_path.as_deref())
                .unwrap_or(false);
        Self {
            runtime,
            events,
            snapshot,
            palette,
            options,
            mode: Mode::Navigate,
            overlay: Overlay::None,
            overlay_before_attach: None,
            integrations: super::integration_screen::Screen::new(
                super::integration_screen::default_probe(),
                super::integration_screen::default_config_file(),
            ),
            external: None,
            selected_bot_id,
            selected_row_id: None,
            sidebar_visible: true,
            sidebar_width: super::ui::SIDEBAR_DEFAULT_WIDTH,
            sidebar_resizing: false,
            last_body_width: 0,
            sidebar_scroll: 0,
            last_sidebar_width: super::ui::SIDEBAR_DEFAULT_WIDTH,
            terminal_scroll: 0,
            terminal_follow: true,
            terminal_size: (16, 72),
            terminal_content_rows: 16,
            last_resize_sent: (0, 0),
            terminal_inner: Rect::default(),
            terminal_origin: Rect::default(),
            cursor: None,
            hits: HitMap::default(),
            hover: None,
            search_query: String::new(),
            palette_query: String::new(),
            goto_query: String::new(),
            overlay_selected: 0,
            overlay_scroll: 0,
            overlay_entries: 0,
            overlay_hit_targets: Vec::new(),
            menu_commands: Vec::new(),
            menu_target: None,
            menu_anchor: None,
            leader: Leader::from_env_or_config(),
            prefix: false,
            settings_config_path,
            state_path,
            capataz: state::panels::CapatazState::default(),
            accounts: state::panels::AccountPoolState::default(),
            memory: state::panels::MemoryReviewState::default(),
            waiting_capacity: None,
            auto_continue_on_limits,
            settings_feedback: None,
            toast: None,
            quit_confirm_failed: false,
            exit: None,
            connection_banner,
            runtime_error,
            needs_redraw: true,
            resize_pending: None,
            animation,
            normalizer: GestureNormalizer::default(),
            last_tick: Instant::now(),
            last_snapshot_tick: Instant::now(),
            bindings: std::collections::HashMap::new(),
            terminals: std::collections::HashMap::new(),
            canvas: super::canvas::CanvasState::new(Instant::now()),
            screen_selection: crate::clipboard::ScreenSelection::new(),
            last_buffer: None,
        }
    }

    pub fn selected_bot(&self) -> Option<&state::BotView> {
        self.selected_bot_id
            .and_then(|id| self.snapshot.bots.iter().find(|bot| bot.id == id))
    }

    pub fn matches(&self, bot: &state::BotView) -> bool {
        let query = self.search_query.to_lowercase();
        query.is_empty()
            || bot.name.to_lowercase().contains(&query)
            || bot.task.to_lowercase().contains(&query)
            || bot.provider.to_lowercase().contains(&query)
    }

    pub fn leader_label(&self) -> &str {
        self.leader.label()
    }

    /// Expand the `{leader}` placeholder used by shortcuts and help text.
    pub fn with_leader(&self, text: &str) -> String {
        text.replace("{leader}", self.leader.label())
    }

    pub fn select_first(&mut self) {
        if let Some(row) = ui::sidebar_rows(self)
            .into_iter()
            .find(|row| matches!(row, ui::SidebarRow::Bot { .. }))
        {
            self.activate_row(&row, false);
        }
    }

    pub fn set_sidebar_width(&mut self, width: u16) {
        if !self.sidebar_visible {
            return;
        }
        // Before the first draw, use the minimum visible size as the reference.
        let area_width = self.last_body_width.max(ui::SIDEBAR_VISIBLE_MIN);
        let resolved = ui::sidebar_width_for(area_width, width, true);
        if resolved > 0 {
            self.sidebar_width = resolved;
            self.needs_redraw = true;
        }
    }

    pub fn resize_sidebar_by(&mut self, delta: i16) {
        let effective = ui::sidebar_width_for(
            self.last_body_width.max(ui::SIDEBAR_VISIBLE_MIN),
            self.sidebar_width,
            true,
        );
        let base = if effective > 0 {
            effective
        } else {
            self.sidebar_width
        };
        self.set_sidebar_width(base.saturating_add_signed(delta));
    }

    pub fn reset_sidebar_width(&mut self) {
        self.sidebar_width = ui::SIDEBAR_DEFAULT_WIDTH;
        self.needs_redraw = true;
    }

    pub fn select_bot(&mut self, id: BotId, attach: bool) {
        match self.runtime.bind_terminal(id) {
            Ok(Some(binding)) => {
                if !self.terminals.contains_key(&id) {
                    let mut session = TerminalSession::new(
                        binding.clone(),
                        self.terminal_size.0,
                        self.terminal_size.1,
                    );
                    if let Ok(bytes) = self.runtime.terminal_snapshot(id) {
                        session.feed(&bytes);
                    }
                    self.terminals.insert(id, session);
                }
                self.bindings.insert(id, binding);
            }
            Ok(None) => self.toast = Some("no active terminal for this bot".into()),
            Err(error) => {
                let error = error.to_lowercase();
                self.toast = Some(format!("terminal unavailable: {error}"))
            }
        }
        self.selected_bot_id = Some(id);
        self.terminal_scroll = 0;
        self.terminal_follow = true;
        self.last_resize_sent = (0, 0);
        self.resize_pending = None;
        let row_id = ui::sidebar_rows(self)
            .into_iter()
            .find(|row| match row {
                ui::SidebarRow::Bot { id: row_id } => {
                    row_id.strip_prefix("dm:").unwrap_or(row_id) == id.to_string()
                }
                _ => false,
            })
            .map(|row| row.stable_id());
        self.selected_row_id = row_id;
        self.animation.request_hop(Instant::now());
        if attach {
            self.mode = Mode::Attach;
            self.overlay = Overlay::None;
        }
    }

    pub fn activate_row(&mut self, row: &ui::SidebarRow, open: bool) {
        match row {
            ui::SidebarRow::Section { .. } => {}
            ui::SidebarRow::Bot { id } => {
                let raw_id = id.strip_prefix("dm:").unwrap_or(id);
                if let Ok(id) = BotId::parse(raw_id) {
                    self.select_bot(id, open);
                    self.selected_row_id = Some(row.stable_id());
                }
            }
            ui::SidebarRow::Workspace { index } => {
                if let Some(workspace) = self.snapshot.workspaces.get_mut(*index) {
                    workspace.expanded = !workspace.expanded;
                }
                self.selected_row_id = Some(row.stable_id());
            }
            ui::SidebarRow::Thread { workspace, thread } => {
                if let Some(thread) = self
                    .snapshot
                    .workspaces
                    .get_mut(*workspace)
                    .and_then(|workspace| workspace.threads.get_mut(*thread))
                {
                    thread.expanded = !thread.expanded;
                }
                self.selected_row_id = Some(row.stable_id());
            }
            ui::SidebarRow::PrivateChat { id } => {
                if let Ok(id) = BotId::parse(id) {
                    self.select_bot(id, open);
                }
                self.selected_row_id = Some(row.stable_id());
            }
        }
    }

    pub fn open_overlay(&mut self, overlay: Overlay) {
        if overlay == Overlay::Menu && self.menu_commands.is_empty() {
            let target = self.default_menu_target();
            self.menu_commands = self.menu_for_target(&target);
            self.menu_target = target;
        } else if overlay != Overlay::Menu {
            self.menu_commands.clear();
            self.menu_target = None;
            self.menu_anchor = None;
        }
        if self.mode == Mode::Attach {
            self.overlay_before_attach = Some(overlay);
            self.mode = Mode::Observe;
        }
        if self.overlay == Overlay::Integrations && overlay != Overlay::Integrations {
            self.integrations.release();
        }
        if overlay == Overlay::Integrations {
            self.integrations.open();
        }
        if overlay == Overlay::Settings {
            self.auto_continue_on_limits =
                crate::config_store::auto_continue_enabled(self.settings_config_path.as_deref())
                    .unwrap_or(false);
            self.settings_feedback = None;
        }
        if overlay == Overlay::Capataz {
            self.capataz.open_composer();
        }
        if overlay == Overlay::Accounts {
            self.accounts.refresh_from_store(self.state_path.as_deref());
        }
        if overlay == Overlay::Memory {
            self.memory.refresh_from_store(self.state_path.as_deref());
        }
        self.overlay = overlay;
        self.overlay_selected = 0;
        self.overlay_scroll = 0;
        self.overlay_entries = match overlay {
            Overlay::AppMenu => commands::APP_MENU_COMMANDS.len(),
            Overlay::Menu => self.menu_commands.len(),
            Overlay::Integrations => self.integrations.entry_count(),
            Overlay::Settings => 1,
            _ => 0,
        };
        self.overlay_hit_targets.clear();
        self.palette_query.clear();
        self.goto_query.clear();
        self.prefix = false;
        self.quit_confirm_failed = false;
    }

    pub fn close_overlay(&mut self) {
        let restore_attach = self.overlay_before_attach.take();
        if self.overlay == Overlay::Integrations {
            // Leaving the overlay drops every report and pinned handle it holds.
            self.integrations.release();
        }
        self.overlay = Overlay::None;
        self.overlay_hit_targets.clear();
        self.menu_commands.clear();
        self.menu_target = None;
        self.menu_anchor = None;
        self.quit_confirm_failed = false;
        if restore_attach.is_some() {
            self.mode = Mode::Attach;
        }
    }

    /// Close only the TUI. The runtime and its agents keep running.
    pub fn request_detach(&mut self) {
        self.exit = Some(state::ExitAction::Detach);
    }

    /// Explicit shutdown: stop the runtime, then close the TUI.
    /// If shutdown fails once, a second confirmation force-exits so the user
    /// is never trapped in the TUI.
    pub fn confirm_quit(&mut self) {
        if self.quit_confirm_failed {
            self.exit = Some(state::ExitAction::Quit);
            return;
        }
        match self.runtime.shutdown() {
            Ok(()) => self.exit = Some(state::ExitAction::Quit),
            Err(error) => {
                self.quit_confirm_failed = true;
                self.toast = Some(format!(
                    "quit failed: {} (press q again to force exit)",
                    error.to_lowercase()
                ));
                self.needs_redraw = true;
            }
        }
    }

    /// Re-read the runtime snapshot without restarting agents or terminals.
    pub fn reload_runtime(&mut self) {
        self.hits.clear();
        self.hover = None;
        self.normalizer.invalidate();
        self.prefix = false;
        match self.runtime.snapshot() {
            Ok(fresh) => {
                let selected = self
                    .selected_bot_id
                    .filter(|id| fresh.bots.iter().any(|bot| bot.id == *id))
                    .or_else(|| fresh.bots.first().map(|bot| bot.id));
                self.snapshot = fresh;
                self.selected_bot_id = selected;
                self.runtime_error = None;
                self.connection_banner = false;
                if let Some(id) = selected {
                    self.select_bot(id, false);
                }
                self.toast = Some("runtime reloaded".into());
            }
            Err(error) => {
                self.runtime_error = Some(error.clone());
                self.toast = Some(format!("reload failed: {}", error.to_lowercase()));
            }
        }
        self.needs_redraw = true;
    }

    fn default_menu_target(&self) -> Option<HitTarget> {
        if matches!(self.mode, Mode::Attach | Mode::Observe) {
            return Some(HitTarget::Terminal);
        }
        self.current_row().map(|row| row.target())
    }

    /// Actions for the context menu, specific to the target under the pointer.
    /// Every entry maps to the same command as the keyboard, so mouse and
    /// keyboard stay at parity.
    fn menu_for_target(&self, target: &Option<HitTarget>) -> Vec<CommandId> {
        match target {
            Some(HitTarget::Bot { .. }) => vec![
                CommandId::Open,
                CommandId::Attach,
                CommandId::Observe,
                CommandId::MarkSeen,
                CommandId::Search,
                CommandId::Palette,
                CommandId::Help,
            ],
            Some(HitTarget::Workspace { .. }) => vec![
                CommandId::ToggleWorkspace,
                CommandId::Search,
                CommandId::Palette,
                CommandId::Reload,
                CommandId::Settings,
                CommandId::Help,
            ],
            Some(HitTarget::Thread { .. }) => vec![
                CommandId::ToggleThread,
                CommandId::Search,
                CommandId::Palette,
                CommandId::Reload,
                CommandId::Help,
            ],
            Some(HitTarget::Terminal) => vec![
                CommandId::Attach,
                CommandId::Observe,
                CommandId::ScrollUp,
                CommandId::ScrollDown,
                CommandId::PageUp,
                CommandId::PageDown,
                CommandId::Top,
                CommandId::Bottom,
                CommandId::Palette,
                CommandId::Search,
                CommandId::Help,
            ],
            _ => vec![
                CommandId::Search,
                CommandId::Palette,
                CommandId::Reload,
                CommandId::Settings,
                CommandId::About,
                CommandId::Help,
            ],
        }
    }

    /// Open the context menu for the hit target under the pointer. The target
    /// becomes the selection so every menu entry matches the keyboard
    /// command for that row.
    pub fn open_context_menu(&mut self, target: Option<HitTarget>, position: Position) {
        if let Some(target) = &target {
            self.focus_target(target);
        }
        self.menu_commands = self.menu_for_target(&target);
        self.menu_target = target;
        self.menu_anchor = Some(position);
        self.open_overlay(Overlay::Menu);
    }

    /// Lowercase title for the context menu, specific to its target.
    pub fn context_menu_title(&self) -> &'static str {
        match self.menu_target.as_ref() {
            Some(HitTarget::Bot { .. }) => "sheep menu",
            Some(HitTarget::Workspace { .. }) => "workspace menu",
            Some(HitTarget::Thread { .. }) => "channel menu",
            Some(HitTarget::Terminal) => "terminal menu",
            _ => "context menu",
        }
    }

    fn focus_target(&mut self, target: &HitTarget) {
        if let HitTarget::Bot { id } = target {
            let raw_id = id.strip_prefix("dm:").unwrap_or(id);
            if let Ok(id) = BotId::parse(raw_id) {
                self.select_bot(id, false);
            }
            return;
        }
        let rows = ui::sidebar_rows(self);
        if let Some(row) = rows.iter().find(|row| &row.target() == target) {
            self.selected_row_id = Some(row.stable_id());
        }
    }

    pub fn handle_event(&mut self, event: InputEvent, now: Instant) {
        if matches!(
            event,
            InputEvent::Key(_) | InputEvent::Resize | InputEvent::FocusLost
        ) && self.screen_selection.is_active()
        {
            self.screen_selection.clear();
            self.needs_redraw = true;
        }
        if let InputEvent::Mouse(mouse) = &event {
            let position = ratatui::layout::Position::new(mouse.column, mouse.row);
            let is_right_click = matches!(
                mouse.kind,
                crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Right)
                    | crossterm::event::MouseEventKind::Up(crossterm::event::MouseButton::Right)
                    | crossterm::event::MouseEventKind::Drag(crossterm::event::MouseButton::Right)
            );
            if self.mode == Mode::Attach
                && self.overlay == Overlay::None
                && !is_right_click
                && !mouse.modifiers.contains(KeyModifiers::CONTROL)
                && self.hits.target_at(position) == Some(&HitTarget::Terminal)
            {
                if let Some(bot_id) = self.selected_bot_id {
                    let allowed = self.terminals.get(&bot_id).is_some_and(|session| {
                        input::mouse_mode_allows(session.screen().mouse_protocol_mode(), mouse.kind)
                    });
                    if allowed {
                        self.screen_selection.clear();
                        let bytes =
                            input::mouse_to_bytes(*mouse, self.terminal_inner.as_position());
                        let _ = self.runtime.send_mouse(bot_id, bytes);
                        if mouse.kind != crossterm::event::MouseEventKind::Moved {
                            self.needs_redraw = true;
                        }
                        return;
                    }
                }
            }
            if !mouse.modifiers.contains(KeyModifiers::CONTROL) {
                match mouse.kind {
                    crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left) => {
                        let on_divider =
                            self.hits.target_at(position) == Some(&HitTarget::SidebarDivider);
                        if on_divider {
                            self.screen_selection.clear();
                        } else {
                            self.screen_selection.start(mouse.column, mouse.row);
                        }
                    }
                    crossterm::event::MouseEventKind::Drag(crossterm::event::MouseButton::Left)
                        if !self.sidebar_resizing && self.screen_selection.is_active() =>
                    {
                        self.screen_selection.update(mouse.column, mouse.row);
                        self.needs_redraw = true;
                        return;
                    }
                    crossterm::event::MouseEventKind::Up(crossterm::event::MouseButton::Left)
                        if self.screen_selection.is_active() =>
                    {
                        let had_drag = self.screen_selection.has_drag();
                        let copied = self
                            .last_buffer
                            .as_ref()
                            .and_then(|buf| self.screen_selection.finish_and_copy(buf));
                        match copied {
                            Some(Ok(_)) => {
                                self.toast = Some("copied to clipboard".to_owned());
                                self.needs_redraw = true;
                            }
                            Some(Err(error)) => {
                                self.toast = Some(error);
                                self.needs_redraw = true;
                            }
                            None => {
                                self.screen_selection.clear();
                                if had_drag {
                                    self.needs_redraw = true;
                                }
                            }
                        }
                        if had_drag {
                            return;
                        }
                    }
                    _ => {}
                }
            }
        }
        if let Some(gesture) = self.normalizer.normalize(event, &self.hits, now) {
            if self.handle_gesture(gesture) {
                self.needs_redraw = true;
            }
        }
    }

    pub fn tick(&mut self, now: Instant) {
        if self.integrations.poll() {
            self.needs_redraw = true;
        }
        self.handle_event(InputEvent::Tick, now);
        let status = self.selected_bot().map(|bot| bot.status);
        self.animation.set_context(status, now);
        // The sidebar animation is not visible while the canvas covers the
        // screen, so it must not repaint it.
        if self.animation.advance(now) && self.overlay != Overlay::Canvas {
            self.needs_redraw = true;
        }
        let poll_due = now.duration_since(self.last_tick) >= Duration::from_millis(250);
        self.canvas_tick(now, poll_due);
        if poll_due {
            self.last_tick = now;
            self.poll_runtime();
            if now.duration_since(self.last_snapshot_tick) >= Duration::from_secs(1) {
                self.last_snapshot_tick = now;
                match self.runtime.snapshot() {
                    Ok(fresh) => {
                        self.runtime_error = None;
                        // Only changes a visible surface can show request a
                        // redraw: the canvas ignores elapsed time, so a canvas
                        // showing a still flock repaints nothing.
                        let mut visible_change = self.overlay != Overlay::Canvas;
                        for fresh_bot in fresh.bots {
                            if let Some(bot) = self
                                .snapshot
                                .bots
                                .iter_mut()
                                .find(|bot| bot.id == fresh_bot.id)
                            {
                                let approval_changed = bot.approval.as_ref().map(|a| a.id.as_str())
                                    != fresh_bot.approval.as_ref().map(|a| a.id.as_str());
                                visible_change |=
                                    bot.status != fresh_bot.status || approval_changed;
                                bot.status = fresh_bot.status;
                                bot.elapsed = fresh_bot.elapsed;
                                bot.approval = fresh_bot.approval;
                            }
                        }
                        visible_change |= self.snapshot.connection != fresh.connection;
                        self.snapshot.connection = fresh.connection;
                        self.needs_redraw |= visible_change;
                    }
                    Err(error) => {
                        self.runtime_error = Some(error);
                        self.snapshot.connection = if self.snapshot.bots.is_empty() {
                            state::ConnectionState::Unavailable
                        } else {
                            state::ConnectionState::Reconnecting
                        };
                        self.needs_redraw = true;
                    }
                }
            }
            if let Some((bot_id, since)) = self.resize_pending {
                if since.elapsed() >= Duration::from_millis(120) {
                    let _ = self
                        .runtime
                        .resize(bot_id, self.terminal_size.0, self.terminal_size.1);
                    if let Some(session) = self.terminals.get_mut(&bot_id) {
                        session.resize(self.terminal_size.0, self.terminal_size.1);
                    }
                    self.last_resize_sent = self.terminal_size;
                    self.resize_pending = None;
                    self.needs_redraw = true;
                }
            }
        }
    }

    pub fn normalizer_deadline(&self) -> Option<Instant> {
        self.normalizer.deadline()
    }

    /// Next animation frame. `None` when there is no movement to make.
    pub fn next_frame_deadline(&self) -> Option<Instant> {
        // A paused canvas covers the screen and asks for nothing, not even the
        // sidebar animation that sits underneath it.
        if self.overlay == Overlay::Canvas && self.canvas.paused {
            return None;
        }
        [self.animation.next_deadline(), self.canvas_deadline()]
            .into_iter()
            .flatten()
            .min()
    }

    pub fn poll_runtime(&mut self) {
        let Some(receiver) = self.events.as_ref() else {
            return;
        };
        let mut reconnect = false;
        while let Ok(event) = receiver.try_recv() {
            match event {
                RuntimeEvent::EventsLost => {
                    self.snapshot.connection = state::ConnectionState::LostEvents;
                    for bot in &mut self.snapshot.bots {
                        bot.status = BotStatus::Unknown;
                    }
                    self.connection_banner = true;
                    self.needs_redraw = true;
                }
                RuntimeEvent::Connected => {
                    self.snapshot.connection = state::ConnectionState::Connected;
                    self.connection_banner = true;
                    reconnect = true;
                    self.needs_redraw = true;
                }
                RuntimeEvent::Disconnected { bot_id, .. } => {
                    self.snapshot.connection = state::ConnectionState::Reconnecting;
                    if let Some(bot) = self.snapshot.bots.iter_mut().find(|bot| bot.id == bot_id) {
                        bot.status = BotStatus::Unknown;
                    }
                    self.connection_banner = true;
                    self.needs_redraw = true;
                }
                RuntimeEvent::Status {
                    bot_id,
                    run_id,
                    status,
                } => {
                    if self
                        .bindings
                        .get(&bot_id)
                        .is_some_and(|binding| binding.run_id != run_id)
                    {
                        continue;
                    }
                    if let Some(bot) = self.snapshot.bots.iter_mut().find(|bot| bot.id == bot_id) {
                        bot.status =
                            BotStatus::from_terminal(status, bot.status == BotStatus::Done, false);
                        self.needs_redraw = true;
                    }
                }
                RuntimeEvent::Output {
                    bot_id,
                    run_id,
                    bytes,
                } => {
                    if let Some(session) = self.terminals.get_mut(&bot_id) {
                        if session.binding.run_id == run_id {
                            session.feed(&bytes);
                            if self.terminal_follow {
                                self.terminal_scroll = 0;
                            }
                            self.needs_redraw = true;
                        }
                    }
                }
                RuntimeEvent::Resized { .. } => {}
            }
        }
        if reconnect {
            if let Some(bot_id) = self.selected_bot_id {
                if let (Ok(Some(binding)), Ok(bytes)) = (
                    self.runtime.bind_terminal(bot_id),
                    self.runtime.terminal_snapshot(bot_id),
                ) {
                    let mut session = TerminalSession::new(
                        binding.clone(),
                        self.terminal_size.0,
                        self.terminal_size.1,
                    );
                    session.feed(&bytes);
                    self.terminals.insert(bot_id, session);
                    self.bindings.insert(bot_id, binding);
                    self.terminal_follow = true;
                    self.terminal_scroll = 0;
                    self.last_resize_sent = (0, 0);
                    self.resize_pending = Some((bot_id, Instant::now()));
                    self.needs_redraw = true;
                }
            }
        }
    }

    pub(super) fn handle_gesture(&mut self, gesture: Gesture) -> bool {
        match gesture {
            Gesture::Key(key) => {
                self.handle_key(key);
                true
            }
            Gesture::Paste(text) => {
                if self.mode == Mode::Attach && self.overlay == Overlay::None {
                    let bracketed = self
                        .selected_bot_id
                        .and_then(|id| self.terminals.get(&id))
                        .is_some_and(|session| session.screen().bracketed_paste());
                    let bytes = if bracketed {
                        format!("\x1b[200~{text}\x1b[201~").into_bytes()
                    } else {
                        text.into_bytes()
                    };
                    let _ = self.send_input(bytes);
                } else if self.overlay != Overlay::None {
                    self.insert_overlay_text(&text);
                }
                true
            }
            Gesture::Hover(target) => {
                if self.overlay != Overlay::None {
                    if let Some(HitTarget::OverlayEntry { index }) = &target {
                        self.overlay_selected = *index;
                    }
                }
                self.hover = target;
                self.sidebar_resizing = false;
                true
            }
            Gesture::Click(target) => {
                self.sidebar_resizing = false;
                self.handle_click(target, false);
                true
            }
            Gesture::DoubleClick(target) => {
                self.sidebar_resizing = false;
                self.handle_click(target, true);
                true
            }
            Gesture::ContextMenu { target, position } => {
                self.sidebar_resizing = false;
                if self.overlay != Overlay::None {
                    self.close_overlay();
                    true
                } else {
                    self.open_context_menu(target, position);
                    true
                }
            }
            Gesture::Drag { target, position } => {
                self.handle_drag(target, position);
                true
            }
            Gesture::Scroll { target, delta } => {
                self.handle_scroll(target, delta);
                true
            }
            Gesture::Resize => {
                self.hits.clear();
                self.normalizer.invalidate();
                self.last_resize_sent = (0, 0);
                self.resize_pending = self.selected_bot_id.map(|id| (id, Instant::now()));
                true
            }
            Gesture::FocusLost => {
                self.normalizer.invalidate();
                self.hover = None;
                self.prefix = false;
                self.animation.set_focused(false, Instant::now());
                self.canvas_focus(false, Instant::now());
                true
            }
            Gesture::FocusGained => {
                self.normalizer.invalidate();
                self.animation.set_focused(true, Instant::now());
                self.canvas_focus(true, Instant::now());
                true
            }
            Gesture::Tick => false,
        }
    }

    fn handle_key(&mut self, key: KeyEvent) {
        if !key.is_press() {
            return;
        }
        if self.prefix {
            self.prefix = false;
            if self.leader.matches(key) {
                self.toast = None;
                return;
            }
            if let Some(Some(id)) = commands::resolve_prefixed(key) {
                self.execute(id);
            }
            return;
        }
        if self.leader.matches(key) {
            self.prefix = true;
            self.toast = Some(format!("{} · waiting for command", self.leader.label()));
            return;
        }
        if key.code == KeyCode::F(10) {
            if self.overlay == Overlay::AppMenu {
                self.close_overlay();
            } else {
                self.open_overlay(Overlay::AppMenu);
            }
            return;
        }
        if self.mode == Mode::Attach && self.overlay == Overlay::None {
            if let Some(bytes) = input::key_to_bytes(key) {
                let _ = self.send_input(bytes);
            }
            return;
        }
        if self.overlay != Overlay::None {
            self.handle_overlay_key(key);
            return;
        }
        let context = match self.mode {
            Mode::Navigate => CommandContext::Navigate,
            Mode::Observe => CommandContext::Observe,
            Mode::Attach => CommandContext::Attach,
        };
        if key.code == KeyCode::Char('k') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.open_overlay(Overlay::Palette);
            return;
        }
        if let Some(id) = commands::resolve(key, context) {
            if self
                .selected_bot()
                .is_some_and(|bot| bot.approval.is_some())
                && matches!(id, CommandId::Approve | CommandId::Reject)
            {
                self.open_overlay(Overlay::Approval);
            } else {
                self.execute(id);
            }
        }
    }

    fn handle_overlay_key(&mut self, key: KeyEvent) {
        if self.overlay == Overlay::Integrations {
            self.handle_integrations_key(key);
            return;
        }
        if key.code == KeyCode::Esc {
            self.close_overlay();
            return;
        }
        match self.overlay {
            Overlay::Approval => match key.code {
                KeyCode::Char('a') => self.execute(CommandId::Approve),
                KeyCode::Char('d') => self.execute(CommandId::Reject),
                _ => {}
            },
            Overlay::Quit => match key.code {
                KeyCode::Char('q') => self.confirm_quit(),
                KeyCode::Char('d') | KeyCode::Enter => self.request_detach(),
                _ => {}
            },
            Overlay::Palette | Overlay::Search | Overlay::Goto => match key.code {
                KeyCode::Down => self.move_overlay(1),
                KeyCode::Up => self.move_overlay(-1),
                KeyCode::Enter => self.activate_overlay(),
                KeyCode::Backspace => self.pop_overlay_char(),
                KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.insert_overlay_text(&ch.to_string())
                }
                _ => {}
            },
            Overlay::Menu => match key.code {
                KeyCode::Down => self.move_overlay(1),
                KeyCode::Up => self.move_overlay(-1),
                KeyCode::Enter => {
                    if let Some(id) = self.menu_commands.get(self.overlay_selected).copied() {
                        self.close_overlay();
                        self.execute(id);
                    }
                }
                _ => {}
            },
            Overlay::AppMenu => match key.code {
                KeyCode::Down => self.move_overlay(1),
                KeyCode::Up => self.move_overlay(-1),
                KeyCode::Enter => {
                    if let Some(id) = commands::APP_MENU_COMMANDS
                        .get(self.overlay_selected)
                        .copied()
                    {
                        self.close_overlay();
                        self.execute(id);
                    }
                }
                _ => {}
            },
            Overlay::Canvas => self.canvas_key(key),
            Overlay::Settings => match key.code {
                KeyCode::Enter | KeyCode::Char(' ') => self.toggle_auto_continue_setting(),
                _ => {}
            },
            Overlay::Capataz => self.handle_capataz_key(key),
            Overlay::Accounts => match key.code {
                KeyCode::Down | KeyCode::Char('j') => self.accounts.move_selection(1),
                KeyCode::Up | KeyCode::Char('k') => self.accounts.move_selection(-1),
                KeyCode::Char('r') => {
                    self.accounts.refresh_from_store(self.state_path.as_deref());
                    self.toast = Some("accounts refreshed".into());
                }
                _ => {}
            },
            Overlay::Memory => match key.code {
                KeyCode::Down | KeyCode::Char('j') => self.memory.move_selection(1),
                KeyCode::Up | KeyCode::Char('k') => self.memory.move_selection(-1),
                KeyCode::Char('v') => {
                    if self.memory.verify_selected() {
                        self.toast = Some("memory entry verified".into());
                    }
                }
                KeyCode::Char('f') => {
                    if self.memory.forget_selected() {
                        self.toast = Some("memory entry marked forgotten".into());
                    }
                }
                KeyCode::Char('r') => {
                    self.memory.refresh_from_store(self.state_path.as_deref());
                    self.toast = Some("memory refreshed".into());
                }
                _ => {}
            },
            Overlay::Help | Overlay::About | Overlay::Integrations | Overlay::None => {}
        }
        self.needs_redraw = true;
    }

    fn handle_capataz_key(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Tab {
            self.capataz.cycle_gate_class();
            return;
        }
        if self.capataz.composing {
            match key.code {
                KeyCode::Enter => {
                    let workspace = self
                        .selected_bot()
                        .map(|bot| bot.workspace.clone())
                        .or_else(|| {
                            self.snapshot
                                .workspaces
                                .first()
                                .map(|ws| ws.workspace.clone())
                        })
                        .unwrap_or_else(|| "default".to_owned());
                    if self.capataz.submit_composer(workspace) {
                        self.toast = Some("plan card drafted".into());
                    }
                }
                KeyCode::Backspace => {
                    self.capataz.composer.pop();
                }
                KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.capataz.composer.push(ch);
                }
                _ => {}
            }
            return;
        }
        match key.code {
            KeyCode::Char('a') => {
                if let Some(summary) = self.capataz.create_plan() {
                    self.toast = Some(format!("plan created: {summary}"));
                }
            }
            KeyCode::Char('e') => {
                if self.capataz.adjust_plan() {
                    self.toast = Some("adjusting plan".into());
                }
            }
            KeyCode::Char('d') => {
                if self.capataz.deny_plan() {
                    self.toast = Some("plan denied".into());
                }
            }
            KeyCode::Char('c') => self.capataz.open_composer(),
            _ => {}
        }
    }

    /// Toggles `[limits] auto_continue` and persists it atomically to `config.toml`.
    pub fn toggle_auto_continue_setting(&mut self) {
        let next = !self.auto_continue_on_limits;
        match crate::config_store::set_auto_continue(self.settings_config_path.as_deref(), next) {
            Ok(config) => {
                self.auto_continue_on_limits = config.limits.auto_continue;
                let label = if self.auto_continue_on_limits {
                    "on"
                } else {
                    "off"
                };
                self.settings_feedback = Some(format!("saved: auto-continue on limits {label}"));
                self.toast = Some(format!("auto-continue on limits: {label}"));
            }
            Err(error) => {
                let message = format!("failed to save setting: {}", error.to_lowercase());
                self.settings_feedback = Some(message.clone());
                self.toast = Some(message);
            }
        }
        self.needs_redraw = true;
    }

    fn insert_overlay_text(&mut self, text: &str) {
        match self.overlay {
            Overlay::Palette => self.palette_query.push_str(text),
            Overlay::Search => self.search_query.push_str(text),
            Overlay::Goto => self.goto_query.push_str(text),
            _ => return,
        }
        self.overlay_selected = 0;
        self.overlay_scroll = 0;
    }

    fn pop_overlay_char(&mut self) {
        match self.overlay {
            Overlay::Palette => {
                self.palette_query.pop();
            }
            Overlay::Search => {
                self.search_query.pop();
            }
            Overlay::Goto => {
                self.goto_query.pop();
            }
            _ => return,
        }
        self.overlay_selected = 0;
        self.overlay_scroll = 0;
    }

    fn move_overlay(&mut self, delta: i32) {
        if self.overlay_entries == 0 {
            return;
        }
        let current = self.overlay_selected as i32;
        let next = (current + delta).clamp(0, self.overlay_entries as i32 - 1) as usize;
        self.overlay_selected = next;
    }

    fn activate_overlay(&mut self) {
        match self.overlay {
            Overlay::Palette => {
                let query = self.palette_query.to_lowercase();
                let entries: Vec<_> = commands::available(self.overlay_context())
                    .into_iter()
                    .filter(|entry| entry.label.to_lowercase().contains(&query))
                    .collect();
                if let Some(entry) = entries.get(self.overlay_selected) {
                    let id = entry.id;
                    self.close_overlay();
                    self.execute(id);
                }
            }
            Overlay::Search | Overlay::Goto => {
                let query = if self.overlay == Overlay::Search {
                    self.search_query.to_lowercase()
                } else {
                    self.goto_query.to_lowercase()
                };
                let entries: Vec<_> = self
                    .snapshot
                    .bots
                    .iter()
                    .filter(|bot| {
                        if self.overlay == Overlay::Search {
                            self.matches(bot)
                        } else {
                            bot.name.to_lowercase().contains(&query)
                        }
                    })
                    .collect();
                if let Some(bot) = entries.get(self.overlay_selected) {
                    let id = bot.id;
                    self.close_overlay();
                    self.select_bot(id, false);
                    self.mode = Mode::Navigate;
                }
            }
            _ => {}
        }
    }

    fn overlay_context(&self) -> CommandContext {
        match self.mode {
            Mode::Navigate => CommandContext::Navigate,
            Mode::Observe => CommandContext::Observe,
            Mode::Attach => CommandContext::Attach,
        }
    }

    fn handle_click(&mut self, target: HitTarget, double: bool) {
        if self.overlay == Overlay::Canvas {
            self.canvas_click(target, double);
            return;
        }
        if self.overlay != Overlay::None {
            if self.overlay == Overlay::Approval && !double {
                match target {
                    HitTarget::ApproveButton => {
                        self.execute(CommandId::Approve);
                        return;
                    }
                    HitTarget::RejectButton => {
                        self.execute(CommandId::Reject);
                        return;
                    }
                    _ => {}
                }
            }
            let index = self
                .overlay_hit_targets
                .iter()
                .position(|candidate| candidate == &target);
            if let Some(index) = index {
                self.overlay_selected = index;
                if self.overlay == Overlay::Integrations {
                    // The second press of a double click must not run the row again.
                    if !double {
                        self.activate_integrations();
                    }
                    return;
                }
                if self.overlay == Overlay::Settings {
                    if !double {
                        self.toggle_auto_continue_setting();
                    }
                    return;
                }
                let command = match self.overlay {
                    Overlay::Menu => self.menu_commands.get(index).copied(),
                    Overlay::AppMenu => commands::APP_MENU_COMMANDS.get(index).copied(),
                    _ => None,
                };
                if let Some(id) = command {
                    self.close_overlay();
                    self.execute(id);
                } else {
                    self.activate_overlay();
                }
                return;
            }
        }
        // The first press already ran the single-click action. Only bots and
        // the terminal have a meaningful double-click upgrade.
        if double && !matches!(&target, HitTarget::Bot { .. } | HitTarget::Terminal) {
            return;
        }
        match target {
            HitTarget::Bot { id } => {
                let raw_id = id.strip_prefix("dm:").unwrap_or(&id);
                if let Ok(id) = BotId::parse(raw_id) {
                    self.select_bot(id, double);
                    self.mode = if double { Mode::Attach } else { Mode::Navigate };
                }
            }
            HitTarget::Workspace { id } => {
                if let Ok(index) = id.parse::<usize>() {
                    if let Some(workspace) = self.snapshot.workspaces.get_mut(index) {
                        workspace.expanded = !workspace.expanded;
                    }
                }
            }
            HitTarget::Thread { id } => {
                if let Some((workspace, thread)) = id
                    .split_once(':')
                    .and_then(|(w, t)| w.parse::<usize>().ok().zip(t.parse::<usize>().ok()))
                {
                    if let Some(value) = self
                        .snapshot
                        .workspaces
                        .get_mut(workspace)
                        .and_then(|w| w.threads.get_mut(thread))
                    {
                        value.expanded = !value.expanded;
                    }
                }
            }
            HitTarget::Search => self.open_overlay(Overlay::Search),
            HitTarget::AttachButton => self.execute(CommandId::Attach),
            HitTarget::ObserveButton => self.execute(CommandId::Observe),
            HitTarget::Terminal => {
                if double {
                    self.execute(CommandId::Attach);
                } else {
                    self.execute(CommandId::Observe);
                }
            }
            HitTarget::ApproveButton => self.open_overlay(Overlay::Approval),
            HitTarget::RejectButton => {
                if self
                    .selected_bot()
                    .is_some_and(|bot| bot.approval.is_some())
                {
                    self.open_overlay(Overlay::Approval);
                }
            }
            HitTarget::Palette => self.open_overlay(Overlay::Palette),
            HitTarget::Goto => self.open_overlay(Overlay::Goto),
            HitTarget::Help => self.open_overlay(Overlay::Help),
            HitTarget::Menu => self.open_overlay(Overlay::Menu),
            HitTarget::AppMenu => self.open_overlay(Overlay::AppMenu),
            HitTarget::Detach => self.request_detach(),
            HitTarget::Quit => self.confirm_quit(),
            HitTarget::SidebarDivider => {}
            HitTarget::OverlayEntry { .. } => {}
            HitTarget::OverlayBackdrop => self.close_overlay(),
            HitTarget::CanvasSheep { .. } | HitTarget::CanvasBackground => {}
            HitTarget::CapatazSlot => self.open_overlay(Overlay::Capataz),
            HitTarget::CapatazGate(code) => {
                self.capataz.gate_class = match code {
                    "a0" => state::panels::GateClass::A0,
                    "a1" => state::panels::GateClass::A1,
                    "a2" => state::panels::GateClass::A2,
                    "a3" => state::panels::GateClass::A3,
                    _ => self.capataz.gate_class,
                };
                if let Some(card) = self.capataz.plan_card.as_mut() {
                    card.gate_class = self.capataz.gate_class;
                }
                self.needs_redraw = true;
            }
            HitTarget::CapatazCreate => {
                if let Some(summary) = self.capataz.create_plan() {
                    self.toast = Some(format!("plan created: {summary}"));
                    self.needs_redraw = true;
                }
            }
            HitTarget::CapatazAdjust => {
                if self.capataz.adjust_plan() {
                    self.toast = Some("adjusting plan".into());
                    self.needs_redraw = true;
                }
            }
            HitTarget::CapatazDeny => {
                if self.capataz.deny_plan() {
                    self.toast = Some("plan denied".into());
                    self.needs_redraw = true;
                }
            }
            HitTarget::WaitingCapacityPause => {
                if let Some(banner) = self.waiting_capacity.as_mut() {
                    banner.paused = !banner.paused;
                    self.toast = Some(if banner.paused {
                        "waiting_capacity paused".into()
                    } else {
                        "waiting_capacity resumed".into()
                    });
                    self.needs_redraw = true;
                }
            }
            HitTarget::WaitingCapacityManage => self.open_overlay(Overlay::Accounts),
            HitTarget::WaitingCapacityCancel => {
                self.waiting_capacity = None;
                self.toast = Some("waiting_capacity cancelled".into());
                self.needs_redraw = true;
            }
            HitTarget::Background | HitTarget::Section { .. } => self.mode = Mode::Navigate,
        }
    }

    fn handle_drag(&mut self, target: HitTarget, position: Position) {
        match target {
            HitTarget::Terminal => {
                let line = position.y.saturating_sub(self.terminal_origin.y) as usize;
                let total = self.terminal_content_rows as usize;
                self.terminal_follow = false;
                self.terminal_scroll = total.saturating_sub(line).min(total);
            }
            HitTarget::SidebarDivider => {
                self.sidebar_resizing = true;
                self.set_sidebar_width(position.x.saturating_add(1));
            }
            _ => self.mode = Mode::Navigate,
        }
    }

    fn handle_scroll(&mut self, target: Option<HitTarget>, delta: i16) {
        if self.overlay == Overlay::Canvas {
            self.canvas_scroll(delta);
            return;
        }
        if self.overlay != Overlay::None {
            if delta < 0 {
                self.move_overlay(-1);
            } else {
                self.move_overlay(1);
            }
            return;
        }
        match target {
            Some(HitTarget::Terminal) => {
                // `terminal_scroll` is the scrollback offset: 0 = end (live).
                // Wheel/up key increases the offset, down decreases it.
                self.terminal_follow = false;
                self.terminal_scroll = self
                    .terminal_scroll
                    .saturating_add_signed(-(delta as isize));
            }
            Some(
                HitTarget::Bot { .. }
                | HitTarget::Workspace { .. }
                | HitTarget::Thread { .. }
                | HitTarget::Section { .. },
            ) => {
                // A single tree construction per wheel gesture.
                let rows = ui::sidebar_rows(self);
                let current = self
                    .selected_row_id
                    .as_ref()
                    .and_then(|id| rows.iter().position(|row| &row.stable_id() == id));
                if let Some(current) = current {
                    let next = (current as i16 + delta)
                        .clamp(0, rows.len().saturating_sub(1) as i16)
                        as usize;
                    if let Some(row) = rows.get(next).cloned() {
                        self.focus_row(&row);
                    }
                }
            }
            _ => {}
        }
    }

    pub fn execute(&mut self, id: CommandId) {
        self.toast = None;
        match id {
            CommandId::NavigateDown => self.move_sidebar(1),
            CommandId::NavigateUp => self.move_sidebar(-1),
            CommandId::Open => {
                if let Some(row) = self.current_row() {
                    let open = matches!(row, ui::SidebarRow::Bot { .. });
                    self.activate_row(&row, open);
                }
            }
            CommandId::Attach => {
                if self.selected_bot().is_some() {
                    self.mode = Mode::Attach;
                    self.overlay = Overlay::None;
                }
            }
            CommandId::Observe => {
                self.mode = Mode::Observe;
                self.terminal_follow = true;
                self.terminal_scroll = 0;
            }
            CommandId::Detach => self.mode = Mode::Navigate,
            CommandId::Search => self.open_overlay(Overlay::Search),
            CommandId::Palette => self.open_overlay(Overlay::Palette),
            CommandId::Goto => self.open_overlay(Overlay::Goto),
            CommandId::Help => self.open_overlay(Overlay::Help),
            CommandId::Menu => self.open_overlay(Overlay::Menu),
            CommandId::AppMenu => self.open_overlay(Overlay::AppMenu),
            CommandId::DetachTui => self.request_detach(),
            CommandId::Settings => self.open_overlay(Overlay::Settings),
            CommandId::Integrations => self.open_overlay(Overlay::Integrations),
            CommandId::Reload => self.reload_runtime(),
            CommandId::About => self.open_overlay(Overlay::About),
            CommandId::ToggleSidebar => self.sidebar_visible = !self.sidebar_visible,
            CommandId::SidebarWider => self.resize_sidebar_by(2),
            CommandId::SidebarNarrower => self.resize_sidebar_by(-2),
            CommandId::SidebarReset => self.reset_sidebar_width(),
            CommandId::ToggleWorkspace | CommandId::ToggleThread => {
                if let Some(row) = self.current_row() {
                    self.activate_row(&row, false);
                }
            }
            CommandId::ScrollUp => self.scroll_terminal(1),
            CommandId::ScrollDown => self.scroll_terminal(-1),
            CommandId::PageUp => self.scroll_terminal(10),
            CommandId::PageDown => self.scroll_terminal(-10),
            CommandId::Top => {
                self.terminal_follow = false;
                self.terminal_scroll = super::runtime::TERMINAL_SCROLLBACK_CAPACITY;
            }
            CommandId::Bottom => {
                self.terminal_follow = true;
                self.terminal_scroll = 0;
            }
            CommandId::Approve => self.decide_approval(true),
            CommandId::Reject => self.decide_approval(false),
            CommandId::CloseOverlay => self.close_overlay(),
            CommandId::Quit => self.open_overlay(Overlay::Quit),
            CommandId::Capataz => self.open_overlay(Overlay::Capataz),
            CommandId::Accounts => self.open_overlay(Overlay::Accounts),
            CommandId::Memory => self.open_overlay(Overlay::Memory),
            CommandId::RetryConnection => {
                if self.events.is_none() {
                    self.events = self.runtime.subscribe().ok();
                }
                match self.runtime.snapshot() {
                    Ok(fresh) => {
                        let previous = self.selected_bot_id;
                        self.snapshot = fresh;
                        self.runtime_error = None;
                        self.connection_banner = false;
                        self.selected_bot_id = previous
                            .filter(|id| self.snapshot.bots.iter().any(|bot| bot.id == *id))
                            .or_else(|| self.snapshot.bots.first().map(|bot| bot.id));
                        self.toast = Some("runtime connected".into());
                    }
                    Err(error) => {
                        self.runtime_error = Some(error.clone());
                        self.snapshot.connection = state::ConnectionState::Unavailable;
                        self.connection_banner = true;
                        let error = error.to_lowercase();
                        self.toast = Some(format!("runtime unavailable: {error}"));
                    }
                }
            }
            CommandId::Canvas => self.show_canvas(),
            CommandId::MarkSeen => {
                if let Some(bot) = self
                    .snapshot
                    .bots
                    .iter_mut()
                    .find(|bot| Some(bot.id) == self.selected_bot_id)
                {
                    bot.seen = true;
                    bot.unread = false;
                }
            }
        }
    }

    /// Takes the command the owner confirmed, for the event loop to run.
    pub fn take_external(&mut self) -> Option<crate::integrations::ExternalCommand> {
        self.external.take()
    }

    /// Reports how a confirmed command ended and refreshes the integrations.
    pub fn finish_external(&mut self, outcome: Result<Option<i32>, String>) {
        self.integrations.finish(outcome);
        self.sync_integrations();
    }

    fn sync_integrations(&mut self) {
        self.overlay_entries = self.integrations.entry_count();
        self.overlay_selected = self
            .overlay_selected
            .min(self.overlay_entries.saturating_sub(1));
    }

    fn handle_integrations_key(&mut self, key: KeyEvent) {
        let confirming = self.integrations.pending().is_some();
        match key.code {
            KeyCode::Esc => self.integrations_back(),
            KeyCode::Down => self.move_overlay(1),
            KeyCode::Up => self.move_overlay(-1),
            KeyCode::Enter => self.activate_integrations(),
            KeyCode::Char('y') if confirming => {
                self.overlay_selected = 0;
                self.activate_integrations();
            }
            KeyCode::Char('n') if confirming => self.integrations_back(),
            KeyCode::Char('r') if !confirming => {
                // In the detail, r checks that integration; in the list, every idle one.
                let target = match self.integrations.view() {
                    super::integration_screen::View::Detail(index) => Some(index),
                    super::integration_screen::View::List => None,
                };
                self.integrations.refresh(target);
                self.sync_integrations();
            }
            _ => {}
        }
    }

    fn integrations_back(&mut self) {
        if self.integrations.pending().is_some() {
            self.integrations.cancel();
            self.overlay_selected = 0;
        } else if let Some(index) = self.integrations.back() {
            self.overlay_selected = index;
        } else {
            self.close_overlay();
            return;
        }
        self.sync_integrations();
    }

    /// Runs the selected entry of the integrations overlay, keyboard or mouse.
    fn activate_integrations(&mut self) {
        let before = self.integrations.view();
        let command = self.integrations.activate(self.overlay_selected);
        if self.integrations.view() != before {
            self.overlay_selected = 0;
        }
        // While a confirmation is pending, focus is on cancel: when it opens, and
        // again when a run is refused inside the grace period. Enter never runs it.
        if self.integrations.pending().is_some() {
            self.overlay_selected = 1;
        }
        self.sync_integrations();
        if command.is_some() {
            self.external = command;
        }
    }

    /// Whether the event loop must discard queued input now (a list or a
    /// confirmation just appeared).
    pub fn take_drain_input(&mut self) -> bool {
        self.integrations.take_drain()
    }

    fn current_row(&self) -> Option<ui::SidebarRow> {
        let rows = ui::sidebar_rows(self);
        self.selected_row_id
            .as_ref()
            .and_then(|id| rows.iter().find(|row| &row.stable_id() == id).cloned())
    }

    fn move_sidebar(&mut self, delta: i32) {
        let rows = ui::sidebar_rows(self);
        if rows.is_empty() {
            return;
        }
        let current = self
            .selected_row_id
            .as_ref()
            .and_then(|id| rows.iter().position(|row| &row.stable_id() == id))
            .unwrap_or(0) as i32;
        let next = (current + delta).clamp(0, rows.len() as i32 - 1) as usize;
        if let Some(row) = rows.get(next).cloned() {
            self.focus_row(&row);
        }
    }

    /// Move the selection without toggling expansion, used by keyboard and
    /// wheel navigation. Toggling stays on explicit activate/open commands.
    fn focus_row(&mut self, row: &ui::SidebarRow) {
        self.selected_row_id = Some(row.stable_id());
        match row {
            ui::SidebarRow::Bot { id } | ui::SidebarRow::PrivateChat { id } => {
                let raw_id = id.strip_prefix("dm:").unwrap_or(id);
                if let Ok(id) = BotId::parse(raw_id) {
                    self.select_bot(id, false);
                }
            }
            _ => {}
        }
    }

    fn scroll_terminal(&mut self, delta: i16) {
        self.terminal_follow = false;
        self.terminal_scroll = self.terminal_scroll.saturating_add_signed(delta as isize);
    }

    fn decide_approval(&mut self, approve: bool) {
        let Some(bot) = self.selected_bot().cloned() else {
            return;
        };
        let Some(approval) = bot.approval.clone() else {
            self.close_overlay();
            self.toast = Some("no pending approval for this bot".into());
            return;
        };
        let result = if approve {
            self.runtime.approve(bot.id, &approval.id)
        } else {
            self.runtime.reject(bot.id, &approval.id)
        };
        self.close_overlay();
        match result {
            Ok(()) => {
                self.toast = Some(if approve {
                    "approval sent to the runtime".into()
                } else {
                    "rejection sent to the runtime".into()
                });
                self.needs_redraw = true;
            }
            Err(error) => {
                let error = error.to_lowercase();
                self.toast = Some(format!("failed to record decision: {error}"))
            }
        }
    }

    fn send_input(&mut self, bytes: Vec<u8>) -> Result<(), String> {
        let id = self.selected_bot_id.ok_or("no bot selected")?;
        self.runtime.send_input(id, bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::super::input::HitLayer;
    use super::*;
    use crate::tui::runtime::MockRuntime;

    fn app() -> App {
        let mut app = App::new(
            Box::new(MockRuntime::new()),
            TuiOptions {
                plain: true,
                unicode: false,
                animation: false,
                hour: Some(9),
                color_level: ColorLevel::NoColor,
            },
        );
        // Tests must not depend on the developer's environment or config file.
        app.leader = Leader::default();
        app
    }

    fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    fn app_with_shutdown_flag(flag: std::sync::Arc<std::sync::atomic::AtomicBool>) -> App {
        let mut app = App::new(
            Box::new(MockRuntime::new().with_shutdown_flag(flag)),
            TuiOptions {
                plain: true,
                unicode: false,
                animation: false,
                hour: Some(9),
                color_level: ColorLevel::NoColor,
            },
        );
        app.leader = Leader::default();
        app
    }

    #[test]
    fn keyboard_selects_and_attaches() {
        let mut app = app();
        app.select_first();
        app.execute(CommandId::NavigateDown);
        assert!(app.selected_bot().is_some());
        app.execute(CommandId::Attach);
        assert_eq!(app.mode, Mode::Attach);
    }

    #[test]
    fn leader_detaches_without_stealing_esc() {
        let mut app = app();
        app.select_first();
        app.execute(CommandId::Attach);
        app.handle_key(key(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.mode, Mode::Attach);
        app.handle_key(key(KeyCode::Char(' '), KeyModifiers::CONTROL));
        assert!(app.prefix);
        app.handle_key(key(KeyCode::Esc, KeyModifiers::CONTROL));
        assert_eq!(app.mode, Mode::Navigate);
    }

    #[test]
    fn ctrl_b_is_not_captured_by_default() {
        let mut app = app();
        app.select_first();
        app.handle_key(key(KeyCode::Char('b'), KeyModifiers::CONTROL));
        assert!(!app.prefix, "ctrl+b must not open the leader prefix");
        app.handle_key(key(KeyCode::Char('g'), KeyModifiers::NONE));
        assert_eq!(app.overlay, Overlay::None);
        app.execute(CommandId::Attach);
        app.handle_key(key(KeyCode::Char('b'), KeyModifiers::CONTROL));
        assert!(!app.prefix, "attached CLI keeps ctrl+b");
        assert_eq!(app.mode, Mode::Attach);
        app.execute(CommandId::Detach);
        app.handle_key(key(KeyCode::Char(' '), KeyModifiers::CONTROL));
        app.handle_key(key(KeyCode::Char('g'), KeyModifiers::NONE));
        assert_eq!(app.overlay, Overlay::Goto);
    }

    #[test]
    fn leader_menu_runs_the_context_action_from_keyboard() {
        let mut app = app();
        app.select_first();
        app.handle_key(key(KeyCode::Char(' '), KeyModifiers::CONTROL));
        app.handle_key(key(KeyCode::Char('m'), KeyModifiers::NONE));
        assert_eq!(app.overlay, Overlay::Menu);
        assert_eq!(app.menu_commands.first(), Some(&CommandId::Open));
        app.handle_key(key(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.mode, Mode::Attach);
    }

    #[test]
    fn detach_closes_only_the_tui_without_shutdown() {
        let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut app = app_with_shutdown_flag(flag.clone());
        app.execute(CommandId::DetachTui);
        assert_eq!(app.exit, Some(state::ExitAction::Detach));
        assert!(
            !flag.load(std::sync::atomic::Ordering::SeqCst),
            "detach must not stop the runtime"
        );
    }

    #[test]
    fn quit_requires_confirmation_and_shuts_the_runtime_down() {
        let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut app = app_with_shutdown_flag(flag.clone());
        app.execute(CommandId::Quit);
        assert_eq!(app.overlay, Overlay::Quit);
        assert!(app.exit.is_none(), "quit opens a confirmation first");
        assert!(!flag.load(std::sync::atomic::Ordering::SeqCst));
        app.handle_key(key(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.overlay, Overlay::None);
        assert!(app.exit.is_none());
        app.execute(CommandId::Quit);
        app.handle_key(key(KeyCode::Char('q'), KeyModifiers::NONE));
        assert_eq!(app.exit, Some(state::ExitAction::Quit));
        assert!(flag.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[test]
    fn enter_in_quit_confirmation_detaches_instead_of_stopping() {
        let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut app = app_with_shutdown_flag(flag.clone());
        app.execute(CommandId::Quit);
        app.handle_key(key(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.exit, Some(state::ExitAction::Detach));
        assert!(!flag.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[test]
    fn f10_opens_the_app_menu_with_detach_first() {
        let mut app = app();
        app.handle_key(key(KeyCode::F(10), KeyModifiers::NONE));
        assert_eq!(app.overlay, Overlay::AppMenu);
        assert_eq!(app.overlay_entries, commands::APP_MENU_COMMANDS.len());
        app.handle_key(key(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.exit, Some(state::ExitAction::Detach));
    }

    #[test]
    fn settings_about_and_reload_are_reachable() {
        let mut app = app();
        app.execute(CommandId::Settings);
        assert_eq!(app.overlay, Overlay::Settings);
        app.close_overlay();
        app.execute(CommandId::About);
        assert_eq!(app.overlay, Overlay::About);
        app.close_overlay();
        app.execute(CommandId::Reload);
        assert_eq!(app.overlay, Overlay::None);
        assert!(
            app.toast
                .as_deref()
                .is_some_and(|toast| toast.to_lowercase().contains("reload"))
        );
    }

    #[test]
    fn settings_overlay_toggles_auto_continue_and_persists_to_config() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config_path = dir.path().join("cfg").join("config.toml");
        let mut app = app();
        app.settings_config_path = Some(config_path.clone());

        app.execute(CommandId::Settings);
        assert_eq!(app.overlay, Overlay::Settings);
        assert!(!app.auto_continue_on_limits);

        // Enter turns auto-continue on and persists atomically.
        app.handle_key(key(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.auto_continue_on_limits);
        assert!(
            crate::config_store::auto_continue_enabled(Some(&config_path)).expect("persisted on")
        );
        assert_eq!(
            app.settings_feedback.as_deref(),
            Some("saved: auto-continue on limits on")
        );

        // Space turns it back off and persists atomically.
        app.handle_key(key(KeyCode::Char(' '), KeyModifiers::NONE));
        assert!(!app.auto_continue_on_limits);
        assert!(
            !crate::config_store::auto_continue_enabled(Some(&config_path)).expect("persisted off")
        );
        assert_eq!(
            app.settings_feedback.as_deref(),
            Some("saved: auto-continue on limits off")
        );
    }

    #[test]
    fn context_menu_is_specific_to_each_target() {
        let mut app = app();
        app.select_first();
        let bot = app.selected_bot().unwrap().id.to_string();
        let workspace = vec![
            CommandId::ToggleWorkspace,
            CommandId::Search,
            CommandId::Palette,
            CommandId::Reload,
            CommandId::Settings,
            CommandId::Help,
        ];
        let channel = vec![
            CommandId::ToggleThread,
            CommandId::Search,
            CommandId::Palette,
            CommandId::Reload,
            CommandId::Help,
        ];
        let sheep = vec![
            CommandId::Open,
            CommandId::Attach,
            CommandId::Observe,
            CommandId::MarkSeen,
            CommandId::Search,
            CommandId::Palette,
            CommandId::Help,
        ];
        let terminal = vec![
            CommandId::Attach,
            CommandId::Observe,
            CommandId::ScrollUp,
            CommandId::ScrollDown,
            CommandId::PageUp,
            CommandId::PageDown,
            CommandId::Top,
            CommandId::Bottom,
            CommandId::Palette,
            CommandId::Search,
            CommandId::Help,
        ];
        let background = vec![
            CommandId::Search,
            CommandId::Palette,
            CommandId::Reload,
            CommandId::Settings,
            CommandId::About,
            CommandId::Help,
        ];
        let cases = [
            (
                HitTarget::Workspace { id: "0".into() },
                "workspace menu",
                workspace,
            ),
            (
                HitTarget::Thread { id: "0:0".into() },
                "channel menu",
                channel,
            ),
            (HitTarget::Bot { id: bot }, "sheep menu", sheep),
            (HitTarget::Terminal, "terminal menu", terminal),
            (HitTarget::Background, "context menu", background.clone()),
        ];
        for (target, title, expected) in cases {
            app.open_context_menu(Some(target), Position::new(10, 5));
            assert_eq!(app.overlay, Overlay::Menu);
            assert_eq!(app.context_menu_title(), title);
            assert_eq!(app.menu_commands, expected);
            assert_eq!(app.menu_anchor, Some(Position::new(10, 5)));
            app.close_overlay();
        }
        app.open_context_menu(None, Position::new(10, 5));
        assert_eq!(app.context_menu_title(), "context menu");
        assert_eq!(app.menu_commands, background);
    }

    #[test]
    fn keyboard_runs_dynamic_context_menu_entries() {
        let mut app = app();
        app.select_first();
        app.open_context_menu(
            Some(HitTarget::Workspace { id: "0".into() }),
            Position::new(5, 5),
        );
        assert_eq!(app.overlay, Overlay::Menu);
        // workspace: toggle, search, palette, reload, settings, help
        for _ in 0..3 {
            app.handle_key(key(KeyCode::Down, KeyModifiers::NONE));
        }
        app.handle_key(key(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.overlay, Overlay::None);
        assert!(
            app.toast
                .as_deref()
                .is_some_and(|toast| toast.to_lowercase().contains("reload"))
        );
    }

    #[test]
    fn wheel_on_sidebar_moves_selection_without_toggling() {
        let mut app = app();
        app.select_first();
        let expanded = app.snapshot.workspaces[0].expanded;
        app.handle_gesture(Gesture::Scroll {
            target: Some(HitTarget::Workspace { id: "0".into() }),
            delta: 1,
        });
        assert_eq!(app.snapshot.workspaces[0].expanded, expanded);
    }

    #[test]
    fn search_filters_sidebar() {
        let mut app = app();
        app.open_overlay(Overlay::Search);
        app.insert_overlay_text("pudim");
        let bots = ui::sidebar_rows(&app)
            .iter()
            .filter(|row| matches!(row, ui::SidebarRow::Bot { .. }))
            .count();
        assert_eq!(bots, 1);
    }

    #[test]
    fn shortcuts_adjust_sidebar_width_with_limits() {
        let mut app = app();
        app.last_body_width = 120;
        app.sidebar_width = super::super::ui::SIDEBAR_DEFAULT_WIDTH;
        app.execute(CommandId::SidebarWider);
        assert_eq!(
            app.sidebar_width,
            super::super::ui::SIDEBAR_DEFAULT_WIDTH + 2
        );
        for _ in 0..40 {
            app.execute(CommandId::SidebarWider);
        }
        assert_eq!(app.sidebar_width, super::super::ui::SIDEBAR_MAX_WIDTH);
        for _ in 0..40 {
            app.execute(CommandId::SidebarNarrower);
        }
        assert_eq!(app.sidebar_width, super::super::ui::SIDEBAR_MIN_WIDTH);
        app.execute(CommandId::SidebarReset);
        assert_eq!(app.sidebar_width, super::super::ui::SIDEBAR_DEFAULT_WIDTH);
    }

    #[test]
    fn resize_preserves_selection_and_focus() {
        let mut app = app();
        app.select_first();
        let selected = app.selected_bot_id;
        app.execute(CommandId::Observe);
        app.handle_gesture(Gesture::Resize);
        assert_eq!(app.selected_bot_id, selected);
        assert_eq!(app.mode, Mode::Observe);
    }

    #[test]
    fn click_on_overlay_uses_stable_index() {
        let mut app = app();
        app.select_first();
        app.open_overlay(Overlay::Goto);
        app.goto_query = "pud".into();
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 32)).unwrap();
        terminal
            .draw(|frame| {
                ui::draw(&mut app, frame);
            })
            .unwrap();
        app.handle_gesture(Gesture::Click(HitTarget::OverlayEntry { index: 0 }));
        assert_eq!(app.selected_bot().unwrap().name, "Pudim");
        assert_eq!(app.overlay, Overlay::None);
    }

    #[test]
    fn plain_turns_off_animation_and_focus_pauses_frames() {
        assert!(!TuiOptions::from_plain(true).animation);
        let mut app = App::new(
            Box::new(MockRuntime::new()),
            TuiOptions {
                plain: false,
                unicode: true,
                animation: true,
                hour: Some(9),
                color_level: ColorLevel::NoColor,
            },
        );
        app.select_first();
        let now = Instant::now();
        app.tick(now);
        assert!(
            app.next_frame_deadline().is_some(),
            "selection must schedule the initial hop"
        );
        app.handle_event(InputEvent::FocusLost, now);
        assert!(
            app.next_frame_deadline().is_none(),
            "lost focus must freeze the animation"
        );
        app.handle_event(InputEvent::FocusGained, now);
        assert!(app.next_frame_deadline().is_some());
    }

    #[test]
    fn mouse_and_keyboard_reach_the_same_reducer() {
        let mut app = app();
        app.select_first();
        let mut hits = HitMap::default();
        hits.publish(vec![super::super::input::HitArea {
            rect: Rect::new(0, 0, 8, 1),
            target: HitTarget::AttachButton,
            layer: HitLayer::Main,
        }]);
        app.hits = hits;
        app.handle_gesture(Gesture::Click(HitTarget::AttachButton));
        assert_eq!(app.mode, Mode::Attach);
    }

    #[test]
    fn mouse_movement_without_target_change_does_not_redraw() {
        use crossterm::event::{MouseEvent, MouseEventKind};

        let mut app = app();
        app.select_first();
        let mut hits = HitMap::default();
        hits.publish(vec![super::super::input::HitArea {
            rect: Rect::new(0, 0, 40, 20),
            target: HitTarget::Terminal,
            layer: HitLayer::Main,
        }]);
        app.hits = hits;
        app.needs_redraw = false;
        let moved = MouseEvent {
            kind: MouseEventKind::Moved,
            column: 4,
            row: 3,
            modifiers: KeyModifiers::NONE,
        };
        // First movement changes the hover (target leaves None): one frame.
        app.handle_event(InputEvent::Mouse(moved), Instant::now());
        assert!(app.needs_redraw);
        app.needs_redraw = false;
        // Following movements on the same target must not cost a frame.
        for _ in 0..100 {
            app.handle_event(InputEvent::Mouse(moved), Instant::now());
        }
        assert!(!app.needs_redraw);
        app.handle_event(
            InputEvent::Key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE)),
            Instant::now(),
        );
        assert!(app.needs_redraw);
    }

    #[test]
    fn drag_selection_highlights_and_auto_copies_on_release() {
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};

        let mut app = app();
        app.select_first();
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 32)).unwrap();
        terminal
            .draw(|frame| {
                ui::draw(&mut app, frame);
            })
            .unwrap();
        assert!(app.last_buffer.is_some());

        let now = Instant::now();
        // Drag across the top bar (" ♥ sheeps ") on row 0.
        app.handle_event(
            InputEvent::Mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: 1,
                row: 0,
                modifiers: KeyModifiers::NONE,
            }),
            now,
        );
        app.handle_event(
            InputEvent::Mouse(MouseEvent {
                kind: MouseEventKind::Drag(MouseButton::Left),
                column: 9,
                row: 0,
                modifiers: KeyModifiers::NONE,
            }),
            now,
        );
        assert!(app.screen_selection.has_drag());

        terminal
            .draw(|frame| {
                ui::draw(&mut app, frame);
            })
            .unwrap();
        let buf = terminal.backend().buffer();
        assert_eq!(buf[(3, 0)].bg, ratatui::style::Color::White);
        assert_eq!(buf[(3, 0)].fg, ratatui::style::Color::Black);

        app.handle_event(
            InputEvent::Mouse(MouseEvent {
                kind: MouseEventKind::Up(MouseButton::Left),
                column: 9,
                row: 0,
                modifiers: KeyModifiers::NONE,
            }),
            now,
        );
        assert!(!app.screen_selection.is_active());
        assert_eq!(
            app.overlay,
            Overlay::None,
            "drag release must not fall through and activate a click target"
        );
        assert!(
            app.toast.as_deref() == Some("copied to clipboard")
                || app
                    .toast
                    .as_deref()
                    .is_some_and(|msg| msg.starts_with("clipboard copy failed:")),
            "unexpected toast: {:?}",
            app.toast
        );
    }

    #[test]
    fn simple_click_without_drag_preserves_normal_click_without_copy_toast() {
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};

        let mut app = app();
        app.select_first();
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 32)).unwrap();
        terminal
            .draw(|frame| {
                ui::draw(&mut app, frame);
            })
            .unwrap();

        let menu_hit = app
            .hits
            .areas()
            .iter()
            .find(|area| area.target == HitTarget::AppMenu)
            .expect("app menu hit area")
            .rect;
        let now = Instant::now();
        app.handle_event(
            InputEvent::Mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: menu_hit.x,
                row: menu_hit.y,
                modifiers: KeyModifiers::NONE,
            }),
            now,
        );
        app.handle_event(
            InputEvent::Mouse(MouseEvent {
                kind: MouseEventKind::Up(MouseButton::Left),
                column: menu_hit.x,
                row: menu_hit.y,
                modifiers: KeyModifiers::NONE,
            }),
            now,
        );
        assert_eq!(app.overlay, Overlay::AppMenu);
        assert_ne!(app.toast.as_deref(), Some("copied to clipboard"));
        assert!(!app.screen_selection.is_active());
    }

    #[test]
    fn clicking_approve_and_reject_inside_approval_overlay_executes_decision() {
        let mut app = app();
        app.select_first();
        let bot_id = app.selected_bot_id.expect("selected bot");
        app.snapshot
            .bots
            .iter_mut()
            .find(|bot| bot.id == bot_id)
            .expect("bot in snapshot")
            .approval = Some(crate::tui::runtime::Approval {
            id: "apr-1".into(),
            action: "run".into(),
            destination: "shell".into(),
            payload: "echo ok".into(),
            expires_in: Duration::from_secs(60),
        });

        app.handle_click(HitTarget::ApproveButton, false);
        assert_eq!(app.overlay, Overlay::Approval);

        app.handle_click(HitTarget::ApproveButton, false);
        assert_eq!(app.overlay, Overlay::None);
        assert_eq!(app.toast.as_deref(), Some("approval sent to the runtime"));

        app.open_overlay(Overlay::Approval);
        app.handle_click(HitTarget::RejectButton, false);
        assert_eq!(app.overlay, Overlay::None);
        assert_eq!(app.toast.as_deref(), Some("rejection sent to the runtime"));
    }

    #[test]
    fn confirm_quit_allows_force_exit_after_shutdown_failure() {
        struct FailingShutdownRuntime(MockRuntime);

        impl RuntimePort for FailingShutdownRuntime {
            fn snapshot(&mut self) -> Result<state::Snapshot, String> {
                self.0.snapshot()
            }
            fn bind_terminal(
                &mut self,
                bot_id: BotId,
            ) -> Result<Option<crate::tui::runtime::TerminalBinding>, String> {
                self.0.bind_terminal(bot_id)
            }
            fn terminal_snapshot(&mut self, bot_id: BotId) -> Result<Vec<u8>, String> {
                self.0.terminal_snapshot(bot_id)
            }
            fn subscribe(
                &mut self,
            ) -> Result<std::sync::mpsc::Receiver<crate::tui::runtime::RuntimeEvent>, String>
            {
                self.0.subscribe()
            }
            fn send_input(&mut self, bot_id: BotId, bytes: Vec<u8>) -> Result<(), String> {
                self.0.send_input(bot_id, bytes)
            }
            fn send_mouse(&mut self, bot_id: BotId, bytes: Vec<u8>) -> Result<(), String> {
                self.0.send_mouse(bot_id, bytes)
            }
            fn resize(&mut self, bot_id: BotId, rows: u16, cols: u16) -> Result<(), String> {
                self.0.resize(bot_id, rows, cols)
            }
            fn approve(&mut self, bot_id: BotId, approval_id: &str) -> Result<(), String> {
                self.0.approve(bot_id, approval_id)
            }
            fn reject(&mut self, bot_id: BotId, approval_id: &str) -> Result<(), String> {
                self.0.reject(bot_id, approval_id)
            }
            fn shutdown(&mut self) -> Result<(), String> {
                Err("daemon stuck".into())
            }
        }

        let mut app = App::new(
            Box::new(FailingShutdownRuntime(MockRuntime::new())),
            TuiOptions {
                plain: true,
                unicode: false,
                animation: false,
                hour: Some(9),
                color_level: ColorLevel::NoColor,
            },
        );
        app.leader = Leader::default();

        app.confirm_quit();
        assert_eq!(app.exit, None);
        assert!(app.quit_confirm_failed);
        assert!(
            app.toast
                .as_deref()
                .is_some_and(|msg| msg.contains("force exit"))
        );

        app.confirm_quit();
        assert_eq!(app.exit, Some(state::ExitAction::Quit));
    }
}
