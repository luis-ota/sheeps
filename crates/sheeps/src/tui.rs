//! Sheeps TUI: pasture sidebar, sheep and embedded VT terminal.
//!
//! Rendering is Ratatui/Crossterm; the `vt100` parser keeps ANSI, cursor,
//! alternate screen and scrollback. `RuntimePort` is the boundary to the real
//! runtime. In production the adapter is `HerdrRuntime`, which talks to the
//! real `hc`; without a connection the TUI opens empty and shows the error —
//! no bot, terminal or approval is simulated outside `#[cfg(test)]`.

#![allow(dead_code)] // Runtime port interfaces and TUI flows land in stages.

pub(crate) mod animation;
mod app;
pub(crate) mod canvas;
mod commands;
mod herdr_projection;
mod herdr_runtime;
mod input;
#[cfg(test)]
mod integration_menu_tests;
mod integration_screen;
#[cfg(test)]
mod integration_tests;
mod integration_view;
mod leader;
pub(crate) mod message_feed;
mod runtime;
pub(crate) mod sheep;
pub(crate) mod state;
pub(crate) mod theme;
mod ui;

pub mod bench;

use std::io::{self, Write};
use std::panic::{self, AssertUnwindSafe};
use std::time::{Duration, Instant};

use crossterm::cursor::{Hide, Show};
use crossterm::event::{
    self, DisableBracketedPaste, DisableFocusChange, DisableMouseCapture, EnableBracketedPaste,
    EnableFocusChange, EnableMouseCapture, Event,
};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::Backend;
use ratatui::layout::Position;

pub use app::{App, TuiOptions};
pub use herdr_runtime::HerdrRuntime;
pub use runtime::RuntimePort;
#[cfg(test)]
pub use runtime::UnavailableRuntime;
pub use state::ExitAction;

/// RAII guard: drop order matters. Mouse, paste and focus are disabled
/// before leaving the alternate screen and restoring raw mode.
pub(crate) struct TerminalGuard {
    active: bool,
}

impl TerminalGuard {
    pub(crate) fn enter() -> Result<Self, String> {
        enable_raw_mode().map_err(|error| format!("raw mode: {error}"))?;
        let guard = Self { active: true };
        let mut stdout = io::stdout();
        execute!(
            stdout,
            EnterAlternateScreen,
            EnableMouseCapture,
            EnableBracketedPaste,
            EnableFocusChange,
            Hide
        )
        .map_err(|error| format!("terminal configuration: {error}"))?;
        Ok(guard)
    }

    fn restore(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        let mut stdout = io::stdout();
        // First the input sequences; then leave the main screen.
        // So a concurrent draw cannot re-enable capture after the restore.
        let _ = execute!(
            stdout,
            DisableMouseCapture,
            DisableBracketedPaste,
            DisableFocusChange,
            Show,
            LeaveAlternateScreen
        );
        let _ = disable_raw_mode();
        let _ = stdout.flush();
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        self.restore();
    }
}

/// Crossterm backend with optional cursor. Ratatui 0.30 queries the position after
/// the draw; the cursor is only visible when the attached CLI exposes it.
pub(crate) struct EmbeddedBackend<W: Write> {
    inner: ratatui::backend::CrosstermBackend<W>,
}

impl<W: Write> EmbeddedBackend<W> {
    pub(crate) fn new(writer: W) -> Self {
        Self {
            inner: ratatui::backend::CrosstermBackend::new(writer),
        }
    }
}

impl<W: Write> Backend for EmbeddedBackend<W> {
    type Error = io::Error;

    fn draw<'a, I>(&mut self, content: I) -> Result<(), Self::Error>
    where
        I: Iterator<Item = (u16, u16, &'a ratatui::buffer::Cell)>,
    {
        self.inner.draw(content)
    }

    fn hide_cursor(&mut self) -> Result<(), Self::Error> {
        self.inner.hide_cursor()
    }

    fn show_cursor(&mut self) -> Result<(), Self::Error> {
        self.inner.show_cursor()
    }

    fn get_cursor_position(&mut self) -> Result<Position, Self::Error> {
        self.inner.get_cursor_position()
    }

    fn set_cursor_position<P>(&mut self, position: P) -> Result<(), Self::Error>
    where
        P: Into<Position>,
    {
        self.inner.set_cursor_position(position)
    }

    fn clear(&mut self) -> Result<(), Self::Error> {
        self.inner.clear()
    }

    fn clear_region(&mut self, clear_type: ratatui::backend::ClearType) -> Result<(), Self::Error> {
        self.inner.clear_region(clear_type)
    }

    fn size(&self) -> Result<ratatui::layout::Size, Self::Error> {
        Backend::size(&self.inner)
    }

    fn window_size(&mut self) -> Result<ratatui::backend::WindowSize, Self::Error> {
        self.inner.window_size()
    }

    fn flush(&mut self) -> Result<(), Self::Error> {
        Backend::flush(&mut self.inner)
    }
}

fn normalize_event(event: Event) -> Option<input::InputEvent> {
    match event {
        Event::Key(key) => Some(input::InputEvent::Key(key)),
        Event::Mouse(mouse) => Some(input::InputEvent::Mouse(mouse)),
        Event::Paste(text) => Some(input::InputEvent::Paste(text)),
        Event::Resize(_, _) => Some(input::InputEvent::Resize),
        Event::FocusLost => Some(input::InputEvent::FocusLost),
        Event::FocusGained => Some(input::InputEvent::FocusGained),
    }
}

/// Runs the TUI. `runtime` lets the real adapter be plugged in without changing the UI.
/// Returns the reason for the shutdown so the caller can tell a detach from
/// shutting the runtime down.
pub fn run_with_runtime(
    runtime: Box<dyn RuntimePort>,
    options: TuiOptions,
) -> Result<ExitAction, String> {
    run_with_runtime_intro(runtime, options, true)
}

/// Runs the TUI without replaying the splash intro animation (used when
/// transitioning directly from the first-run onboarding screen).
pub fn run_with_runtime_without_intro(
    runtime: Box<dyn RuntimePort>,
    options: TuiOptions,
) -> Result<ExitAction, String> {
    run_with_runtime_intro(runtime, options, false)
}

fn run_with_runtime_intro(
    runtime: Box<dyn RuntimePort>,
    options: TuiOptions,
    allow_intro: bool,
) -> Result<ExitAction, String> {
    let guard = TerminalGuard::enter()?;
    let backend = EmbeddedBackend::new(io::stdout());
    let terminal = Terminal::new(backend).map_err(|error| format!("ratatui terminal: {error}"))?;
    let result = panic::catch_unwind(AssertUnwindSafe(|| {
        run_loop(terminal, runtime, options, allow_intro)
    }));
    drop(guard);
    result.map_err(|payload| {
        let message = panic_payload_message(&*payload);
        format!("the tui panicked ({message}); the terminal was restored")
    })?
}

fn panic_payload_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(msg) = payload.downcast_ref::<&str>() {
        (*msg).to_owned()
    } else if let Some(msg) = payload.downcast_ref::<String>() {
        msg.clone()
    } else {
        "unknown panic payload".to_owned()
    }
}

fn run_loop<B: Backend>(
    mut terminal: Terminal<B>,
    runtime: Box<dyn RuntimePort>,
    options: TuiOptions,
    allow_intro: bool,
) -> Result<ExitAction, String> {
    let intro_event = if allow_intro && options.animation && intro_enabled() {
        play_intro(
            &mut terminal,
            theme::Palette::new(options.color_level),
            options.unicode && !options.plain,
        )?
    } else {
        None
    };
    let mut app = App::new(runtime, options);
    app.select_first();
    forward_intro_event(&mut app, intro_event);
    loop {
        app.tick(Instant::now());
        if app.needs_redraw {
            draw_frame(&mut terminal, &mut app)?;
            app.needs_redraw = false;
        }
        if let Some(action) = app.exit {
            return Ok(action);
        }

        // Blocking wait for input. The deadline of the double click or of the
        // next animation frame shortens the wait; it never becomes a `poll` of
        // zero duration in a loop (that burned CPU and redrew the whole screen
        // until the deadline expired).
        let deadline = [app.normalizer_deadline(), app.next_frame_deadline()]
            .into_iter()
            .flatten()
            .min();
        let wait = deadline
            .map(|deadline| deadline.saturating_duration_since(Instant::now()))
            .unwrap_or(Duration::from_millis(250))
            .min(Duration::from_millis(250));
        let wait = if wait.is_zero() {
            Duration::from_millis(1)
        } else {
            wait
        };
        if event::poll(wait).map_err(|error| format!("poll: {error}"))? {
            let event = event::read().map_err(|error| format!("event: {error}"))?;
            if let Some(event) = normalize_event(event) {
                app.handle_event(event, Instant::now());
            }
        }
        if app.take_drain_input() {
            discard_queued_input()?;
        }
        if let Some(command) = app.take_external() {
            run_external(&mut terminal, &mut app, &command)?;
        }
    }
}

/// Gives the terminal to a command the owner confirmed. The alternate screen,
/// raw mode and mouse capture are released, so the command's prompts and output
/// are visible and answered by the owner. They come back on enter.
fn run_external<B: Backend>(
    terminal: &mut Terminal<B>,
    app: &mut App,
    command: &crate::integrations::ExternalCommand,
) -> Result<(), String> {
    let guard = InterruptGuard::install();
    release_terminal()?;
    println!(
        "sheeps · running: {}",
        crate::sanitize::text(&command.display())
    );
    let outcome = command.run();
    drop(guard);
    println!("press enter to return to sheeps");
    let mut line = String::new();
    let _ = io::stdin().read_line(&mut line);
    reclaim_terminal()?;
    let _ = terminal.clear();
    app.finish_external(outcome);
    app.needs_redraw = true;
    Ok(())
}

/// Keeps Ctrl+C and Ctrl+\ from ending sheeps while a confirmed command runs.
/// The signals still reach the command, which shares this terminal's process
/// group; sheeps only stops dying with it. The listeners are registered with
/// tokio, so the handler is installed without `unsafe`. Without a runtime there
/// is no listener, and the caller's terminal behavior is unchanged.
struct InterruptGuard {
    #[cfg(unix)]
    _listeners: Vec<tokio::signal::unix::Signal>,
}

impl InterruptGuard {
    #[cfg(unix)]
    fn install() -> Self {
        use tokio::signal::unix::{SignalKind, signal};
        if tokio::runtime::Handle::try_current().is_err() {
            return Self {
                _listeners: Vec::new(),
            };
        }
        let listeners = [SignalKind::interrupt(), SignalKind::quit()]
            .into_iter()
            .filter_map(|kind| signal(kind).ok())
            .collect();
        Self {
            _listeners: listeners,
        }
    }

    /// Off unix there are no SIGINT/SIGQUIT listeners to register.
    #[cfg(not(unix))]
    fn install() -> Self {
        Self {}
    }
}

/// Drops input queued before a list or a confirmation appeared, so a key
/// pressed during the check cannot answer the confirmation.
fn discard_queued_input() -> Result<(), String> {
    while event::poll(Duration::ZERO).map_err(|error| format!("poll: {error}"))? {
        let _ = event::read().map_err(|error| format!("event: {error}"))?;
    }
    Ok(())
}

fn release_terminal() -> Result<(), String> {
    let mut stdout = io::stdout();
    execute!(
        stdout,
        DisableMouseCapture,
        DisableBracketedPaste,
        DisableFocusChange,
        Show,
        LeaveAlternateScreen
    )
    .map_err(|error| format!("terminal: {error}"))?;
    disable_raw_mode().map_err(|error| format!("raw mode: {error}"))
}

fn reclaim_terminal() -> Result<(), String> {
    enable_raw_mode().map_err(|error| format!("raw mode: {error}"))?;
    let mut stdout = io::stdout();
    execute!(
        stdout,
        EnterAlternateScreen,
        EnableMouseCapture,
        EnableBracketedPaste,
        EnableFocusChange,
        Hide
    )
    .map_err(|error| format!("terminal: {error}"))
}

fn forward_intro_event(app: &mut App, event: Option<Event>) {
    if let Some(event) = event.and_then(normalize_event) {
        app.handle_event(event, Instant::now());
    }
}

pub(crate) fn intro_enabled() -> bool {
    if std::env::var_os("SHEEPS_NO_INTRO").is_some() {
        return false;
    }
    crate::paths::config_dir()
        .and_then(|dir| std::fs::read_to_string(dir.join("config.toml")).ok())
        .map(|text| intro_config_value(&text))
        .unwrap_or(true)
}

fn intro_config_value(text: &str) -> bool {
    #[derive(serde::Deserialize)]
    struct IntroConfig {
        intro: Option<bool>,
    }
    toml::from_str::<IntroConfig>(text)
        .ok()
        .and_then(|config| config.intro)
        .unwrap_or(true)
}

#[cfg(test)]
mod intro_config_tests {
    #[test]
    fn config_can_disable_intro_and_defaults_to_enabled() {
        assert!(!super::intro_config_value("intro = false"));
        assert!(super::intro_config_value("intro = true"));
        assert!(super::intro_config_value(""));
    }

    #[test]
    fn panic_payload_message_extracts_str_string_and_fallback() {
        assert_eq!(super::panic_payload_message(&"boom"), "boom");
        assert_eq!(
            super::panic_payload_message(&String::from("owned boom")),
            "owned boom"
        );
        assert_eq!(
            super::panic_payload_message(&42_i32),
            "unknown panic payload"
        );
    }
}

#[cfg(test)]
mod intro_runtime_tests {
    use super::*;
    use crossterm::event::{
        KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
    };
    use ratatui::layout::Rect;

    #[test]
    fn intro_preserves_user_input_and_ignores_terminal_only_events() {
        let key = Event::Key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE));
        assert_eq!(intro_interrupt_event(key.clone()), Some(key));
        let mouse = Event::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 3,
            row: 4,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(intro_interrupt_event(mouse.clone()), Some(mouse));
        assert_eq!(intro_interrupt_event(Event::Resize(80, 24)), None);
        assert_eq!(intro_interrupt_event(Event::FocusLost), None);
        assert_eq!(intro_interrupt_event(Event::FocusGained), None);
        assert_eq!(
            intro_interrupt_event(Event::Mouse(MouseEvent {
                kind: MouseEventKind::Moved,
                column: 0,
                row: 0,
                modifiers: KeyModifiers::NONE,
            })),
            None
        );
    }

    #[test]
    fn intro_input_is_forwarded_to_the_app_reducer() {
        let mut app = App::new(
            Box::new(UnavailableRuntime::new("test runtime")),
            TuiOptions::default(),
        );
        app.needs_redraw = false;
        forward_intro_event(
            &mut app,
            Some(Event::Key(KeyEvent::new(
                KeyCode::Char('q'),
                KeyModifiers::NONE,
            ))),
        );
        assert!(app.needs_redraw);
    }

    #[test]
    fn intro_layout_is_bounded_for_terminal_heights_one_through_five() {
        let palette = theme::Palette::new(theme::ColorLevel::NoColor);
        for height in 1..=5 {
            let area = Rect::new(0, 0, 80, height);
            let mut buffer = ratatui::buffer::Buffer::empty(area);
            draw_intro_frame(
                &mut buffer,
                area,
                Duration::from_millis(3_600),
                palette,
                false,
            );
            let face = intro_rect(area, -8, intro_baseline(area), 9, 6);
            assert!(face.x >= area.x && face.right() <= area.right());
            assert!(face.y >= area.y && face.bottom() <= area.bottom());
        }
    }

    #[test]
    fn intro_offscreen_sheep_clip_cleanly_without_sticking_to_edges() {
        let palette = theme::Palette::new(theme::ColorLevel::NoColor);
        let area = Rect::new(0, 0, 80, 24);

        // At t = 0, all 4 sheep start outside the viewport, so the frame is blank.
        let mut t0 = ratatui::buffer::Buffer::empty(area);
        draw_intro_frame(&mut t0, area, Duration::ZERO, palette, false);
        for y in 0..area.height {
            for x in 0..area.width {
                assert_eq!(t0[(x, y)].symbol(), " ", "unexpected glyph at ({x}, {y})");
            }
        }

        // Completely off-screen rects return empty and stay bounded in `area`.
        let left_off = intro_rect(area, -12, 8, 9, 6);
        assert!(left_off.is_empty());
        let right_off = intro_rect(area, 82, 8, 9, 6);
        assert!(right_off.is_empty());

        // Partial left-edge entry (x = -4) draws the right half of `[oooooo]` at x = 0..4.
        let mut clipped_left = ratatui::buffer::Buffer::empty(area);
        let face = sheep::SheepFace::new(palette, state::Accessory::None, false);
        draw_intro_sheep(&mut clipped_left, area, -4, 8, 6, face);
        let row: String = (0..5)
            .map(|x| clipped_left[(x, 9)].symbol().to_owned())
            .collect();
        assert_eq!(row, "ooo] ");

        // Partial right-edge entry (x = 76) draws the left half of `[oooooo]` at x = 76..80.
        let mut clipped_right = ratatui::buffer::Buffer::empty(area);
        let face = sheep::SheepFace::new(palette, state::Accessory::None, false);
        draw_intro_sheep(&mut clipped_right, area, 76, 8, 6, face);
        let row: String = (75..80)
            .map(|x| clipped_right[(x, 9)].symbol().to_owned())
            .collect();
        assert_eq!(row, " [ooo");

        // Tiny widths and heights 1..=5 never panic across the full timeline.
        for width in 1..=5 {
            for height in 1..=5 {
                let tiny = Rect::new(0, 0, width, height);
                for ms in [0, 500, 1_600, 2_750, 3_600] {
                    let mut buf = ratatui::buffer::Buffer::empty(tiny);
                    draw_intro_frame(&mut buf, tiny, Duration::from_millis(ms), palette, true);
                }
            }
        }
    }

    #[test]
    fn intro_title_stays_anchored_while_typing_and_vertically_centered() {
        let palette = theme::Palette::new(theme::ColorLevel::NoColor);
        for (width, height) in [(80_u16, 24_u16), (120, 36)] {
            let area = Rect::new(0, 0, width, height);
            let baseline = intro_baseline(area);
            assert_eq!(baseline, (height - 8) / 2);
            let title_y = baseline + 5;
            let expected_x = width / 2 - 3;

            for ms in [2_750_u64, 2_950, 3_150, 3_350, 3_600] {
                let mut buf = ratatui::buffer::Buffer::empty(area);
                draw_intro_frame(&mut buf, area, Duration::from_millis(ms), palette, true);
                assert_eq!(
                    buf[(expected_x, title_y)].symbol(),
                    "s",
                    "title shifted at {ms}ms for {width}x{height}"
                );
            }
        }
    }
}

pub(crate) fn play_intro<B: Backend>(
    terminal: &mut Terminal<B>,
    palette: theme::Palette,
    unicode: bool,
) -> Result<Option<Event>, String> {
    let start = Instant::now();
    loop {
        let elapsed = start.elapsed();
        if elapsed >= Duration::from_secs(4) {
            break;
        }
        if event::poll(Duration::from_millis(32)).map_err(|e| format!("intro input: {e}"))? {
            let event = event::read().map_err(|e| format!("intro input: {e}"))?;
            if let Some(event) = intro_interrupt_event(event) {
                return Ok(Some(event));
            }
        }
        terminal
            .draw(|frame| {
                let area = frame.area();
                draw_intro_frame(frame.buffer_mut(), area, elapsed, palette, unicode);
            })
            .map_err(|e| format!("intro draw: {e}"))?;
    }
    Ok(None)
}

fn intro_interrupt_event(event: Event) -> Option<Event> {
    match &event {
        Event::Key(_) | Event::Paste(_) => Some(event),
        Event::Mouse(mouse) if mouse.kind != crossterm::event::MouseEventKind::Moved => Some(event),
        Event::Mouse(_) | Event::Resize(_, _) | Event::FocusLost | Event::FocusGained => None,
    }
}

fn intro_baseline(area: ratatui::layout::Rect) -> u16 {
    if area.is_empty() {
        return area.y;
    }
    area.y
        .saturating_add(area.height.saturating_sub(8) / 2)
        .clamp(area.y, area.bottom().saturating_sub(1))
}

fn intro_rect(
    area: ratatui::layout::Rect,
    x: i32,
    y: u16,
    width: u16,
    height: u16,
) -> ratatui::layout::Rect {
    if area.is_empty() || width == 0 || height == 0 || y < area.y || y >= area.bottom() {
        return ratatui::layout::Rect::new(area.x, area.y, 0, 0);
    }
    let vis_left = x.max(area.x as i32);
    let vis_right = x.saturating_add(i32::from(width)).min(area.right() as i32);
    if vis_right <= vis_left {
        return ratatui::layout::Rect::new(area.x, area.y, 0, 0);
    }
    ratatui::layout::Rect::new(
        vis_left as u16,
        y,
        (vis_right - vis_left) as u16,
        height.min(area.bottom() - y),
    )
}

fn draw_intro_sheep(
    buf: &mut ratatui::buffer::Buffer,
    area: ratatui::layout::Rect,
    x: i32,
    y: u16,
    height: u16,
    face: sheep::SheepFace,
) {
    use ratatui::widgets::Widget;
    let visible = intro_rect(area, x, y, 9, height);
    if visible.is_empty() {
        return;
    }
    let mut scratch =
        ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, 9, visible.height));
    face.render(scratch.area, &mut scratch);
    let col_offset = (visible.x as i32 - x) as u16;
    let empty = ratatui::buffer::Cell::default();
    for dy in 0..visible.height {
        for dx in 0..visible.width {
            let cell = &scratch[(col_offset + dx, dy)];
            if cell != &empty {
                buf[(visible.x + dx, visible.y + dy)] = cell.clone();
            }
        }
    }
}

fn draw_intro_text(
    buf: &mut ratatui::buffer::Buffer,
    area: ratatui::layout::Rect,
    x: u16,
    y: u16,
    text: &str,
    style: ratatui::style::Style,
) {
    if area.is_empty() || y < area.y || y >= area.bottom() || x >= area.right() {
        return;
    }
    let x = x.max(area.x);
    let max_width = area.right().saturating_sub(x) as usize;
    let text: String = text.chars().take(max_width).collect();
    buf.set_string(x, y, &text, style);
}

fn draw_intro_frame(
    buf: &mut ratatui::buffer::Buffer,
    area: ratatui::layout::Rect,
    elapsed: Duration,
    palette: theme::Palette,
    unicode: bool,
) {
    if area.is_empty() {
        return;
    }
    for y in area.y..area.bottom() {
        for x in area.x..area.right() {
            buf[(x, y)].set_bg(palette.pasture);
        }
    }
    let t = elapsed.as_secs_f32();
    let center = area.x.saturating_add(area.width / 2);
    let baseline = intro_baseline(area);
    let accessories = [
        state::Accessory::Bow,
        state::Accessory::Crown,
        state::Accessory::Headphones,
        state::Accessory::Flower,
    ];
    for (i, accessory) in accessories.iter().enumerate() {
        if t < 2.9 {
            let x =
                animation::intro_position(t, i, area.x as f32, area.right() as f32).round() as i32;
            let face = sheep::SheepFace::new(palette, *accessory, unicode)
                .pose(animation::intro_pose(t, i));
            draw_intro_sheep(
                buf,
                area,
                x,
                baseline.saturating_sub(1).max(area.y),
                6,
                face,
            );
        }
    }
    if t >= 2.6 {
        let reveal = ((t - 2.6) / 0.65 * 6.0) as usize;
        let title = "sheeps";
        let shown = reveal.min(title.len());
        let cursor = shown == title.len() && (t * 3.0) as u8 % 2 == 0;
        let label = format!("{}{}", &title[..shown], if cursor { "_" } else { "" });
        let title_x = center.saturating_sub((title.len() / 2) as u16).max(area.x);
        draw_intro_text(
            buf,
            area,
            title_x,
            baseline.saturating_add(5),
            &label,
            ratatui::style::Style::default().fg(palette.honey),
        );
        if t > 3.1 {
            let subtitle = if unicode {
                "herdr runs · sheeps decides"
            } else {
                "herdr runs - sheeps decides"
            };
            let subtitle_x = center
                .saturating_sub((subtitle.chars().count() / 2) as u16)
                .max(area.x);
            draw_intro_text(
                buf,
                area,
                subtitle_x,
                baseline.saturating_add(7),
                subtitle,
                ratatui::style::Style::default().fg(palette.muted),
            );
        }
    }
}

fn draw_frame<B: Backend>(terminal: &mut Terminal<B>, app: &mut App) -> Result<(), String> {
    let mut rendered = ui::Rendered::default();
    terminal
        .draw(|frame| rendered = ui::draw(app, frame))
        .map_err(|error| format!("draw: {error}"))?;
    app.terminal_inner = rendered.terminal_inner;
    app.terminal_origin = rendered.terminal_origin;
    if app.mode == state::Mode::Attach {
        if let Some(cursor) = rendered.cursor {
            terminal
                .set_cursor_position(cursor)
                .map_err(|error| format!("cursor: {error}"))?;
        } else {
            terminal
                .hide_cursor()
                .map_err(|error| format!("cursor: {error}"))?;
        }
    } else {
        terminal
            .hide_cursor()
            .map_err(|error| format!("cursor: {error}"))?;
    }
    terminal
        .backend_mut()
        .flush()
        .map_err(|error| format!("flush: {error}"))
}

pub fn run(options: TuiOptions) -> Result<ExitAction, String> {
    let mut runtime = HerdrRuntime::connect(sheeps_herdr::HerdrConfig::default())?;
    runtime.watch_chat_traffic(crate::service::AppContext::default().state_path);
    run_with_runtime(Box::new(runtime), options)
}

/// Event classification kept for compatibility with the scaffold.
pub fn event_kind(event: &Event) -> &'static str {
    match event {
        Event::Key(_) => "key",
        Event::Mouse(_) => "mouse",
        Event::Resize(_, _) => "resize",
        _ => "other",
    }
}

#[cfg(test)]
mod pty_restore_tests {
    use std::process::Command;

    const CHILD_ENV: &str = "SHEEPS_PTY_RESTORE_CHILD";
    const CHILD_TEST: &str = "tui::pty_restore_tests::pty_child";

    /// Child run inside a real PTY via `script`.
    #[test]
    fn pty_child() {
        let Some(mode) = std::env::var_os(CHILD_ENV) else {
            return;
        };
        let guard = super::TerminalGuard::enter().expect("guard in pty");
        if mode == "panic" {
            let _ = std::panic::catch_unwind(|| panic!("pty restore test"));
        }
        drop(guard);
    }

    fn script_available() -> bool {
        Command::new("script")
            .arg("--version")
            .output()
            .map(|output| output.status.success())
            .unwrap_or(false)
    }

    fn run_child(mode: &str) -> String {
        let exe = std::env::current_exe().expect("current exe");
        let command = format!("{} --exact {} --nocapture", exe.display(), CHILD_TEST);
        let output = Command::new("script")
            .args(["-qfec", command.as_str(), "/dev/null"])
            .env(CHILD_ENV, mode)
            .env("TERM", "xterm-256color")
            .output()
            .expect("script runs");
        assert!(
            output.status.success(),
            "child failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    #[test]
    fn terminal_restores_on_normal_exit_and_panic() {
        if !script_available() {
            eprintln!("skipped: `script` (util-linux) is not available");
            return;
        }
        for mode in ["exit", "panic"] {
            let bytes = run_child(mode);
            assert!(
                bytes.contains("\u{1b}[?1049h"),
                "{mode}: alternate screen was not entered"
            );
            assert!(
                bytes.contains("\u{1b}[?1049l"),
                "{mode}: alternate screen was not restored"
            );
            assert!(
                bytes.contains("\u{1b}[?1000l") || bytes.contains("\u{1b}[?1006l"),
                "{mode}: mouse capture was not disabled"
            );
            assert!(
                bytes.contains("\u{1b}[?25h"),
                "{mode}: cursor was not shown again"
            );
        }
    }
}
