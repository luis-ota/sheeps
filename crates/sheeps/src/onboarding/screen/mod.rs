//! The dedicated first-run screen.
//!
//! Owns the whole terminal until the first team is confirmed: no sidebar, no
//! tab bar, no flock list and no gates. It is reachable from `sheeps` with no
//! flock and from `sheeps onboarding`.

mod cards;
mod chat;
mod flow;
mod input;
mod model;
mod paint;
mod persist;
mod team_brain;
mod view;

use std::io::{self, IsTerminal};
use std::panic::{self, AssertUnwindSafe};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crossterm::cursor::SetCursorStyle;
use crossterm::event::{self, Event};
use crossterm::execute;
use ratatui::Terminal;
use ratatui::backend::Backend;
use ratatui::layout::{Position, Rect};

use crate::tui::theme::{ColorLevel, Palette};
use crate::tui::{EmbeddedBackend, TerminalGuard};

use model::{FrameLayout, MouseDragMode, Screen};
use persist::Context;

const EXIT_OK: u8 = 0;
const EXIT_FAILURE: u8 = 4;

/// Options accepted by `sheeps onboarding`.
#[derive(Debug, Clone, Default)]
pub(crate) struct ScreenOptions {
    /// Disable the arrival animation (`--no-motion`, `NO_MOTION=1`).
    pub no_motion: bool,
    /// No color and no ornamental unicode (`--plain`).
    pub plain: bool,
    /// Workspace path override.
    pub workspace: Option<PathBuf>,
}

impl ScreenOptions {
    /// Builds options from the CLI flags and the motion environment.
    pub fn from_flags(no_motion: bool, plain: bool, workspace: Option<PathBuf>) -> Self {
        Self {
            no_motion: no_motion || plain || motion_blocked(),
            plain,
            workspace,
        }
    }
}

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
        || env_truthy("NO_MOTION")
        || env_truthy("SHEEPS_REDUCE_MOTION")
        || env_truthy("SHEEPS_REDUCED_MOTION")
}

/// Whether onboarding still has work to do. A missing config or a config
/// without a confirmed team is pending; a confirmed one is not.
pub(crate) fn is_pending() -> bool {
    let env = super::detect::LocalEnvironment::current();
    let Some(dir) = env.config_dir() else {
        return true;
    };
    match super::write::read_existing(&super::write::config_path(&dir)) {
        Ok(None) => true,
        Ok(Some(config)) => config
            .setup
            .as_ref()
            .is_none_or(|setup| !setup.is_confirmed()),
        Err(_) => true,
    }
}

/// Runs the onboarding screen and returns the process exit code.
pub(crate) fn run(options: ScreenOptions) -> u8 {
    let color_level = if options.plain {
        ColorLevel::NoColor
    } else {
        ColorLevel::detect()
    };
    let ctx = match Context::load(options.workspace.clone()) {
        Ok(ctx) => ctx,
        Err(message) => {
            eprintln!("sheeps onboarding: {}", crate::sanitize::text(&message));
            return EXIT_FAILURE;
        }
    };
    if ctx
        .existing
        .as_ref()
        .and_then(|config| config.setup.as_ref())
        .is_some_and(|setup| setup.is_confirmed())
    {
        println!("flock already initialized at {}", ctx.config_path.display());
        println!("next: sheeps");
        return EXIT_OK;
    }
    let unicode = !options.plain && std::env::var_os("TERM").as_deref() != Some("dumb".as_ref());
    let mut screen = Screen::new(ctx, !options.no_motion, unicode);
    screen.palette = Palette::new(color_level);
    run_loop(
        screen,
        !options.no_motion && !options.plain && crate::tui::intro_enabled(),
    )
}

fn run_loop(mut screen: Screen, show_intro: bool) -> u8 {
    let guard = match TerminalGuard::enter() {
        Ok(guard) => guard,
        Err(message) => {
            eprintln!("sheeps onboarding: {}", crate::sanitize::text(&message));
            return EXIT_FAILURE;
        }
    };
    let cursor_style = if screen.motion {
        SetCursorStyle::BlinkingBar
    } else {
        SetCursorStyle::SteadyBar
    };
    let backend = EmbeddedBackend::new(io::stdout());
    let terminal = match Terminal::new(backend) {
        Ok(terminal) => terminal,
        Err(error) => {
            eprintln!(
                "sheeps onboarding: ratatui terminal: {}",
                crate::sanitize::text(&error.to_string())
            );
            return EXIT_FAILURE;
        }
    };
    let _ = execute!(io::stdout(), cursor_style);
    let result = panic::catch_unwind(AssertUnwindSafe(|| {
        event_loop(terminal, &mut screen, show_intro)
    }));
    let _ = execute!(io::stdout(), SetCursorStyle::DefaultUserShape);
    drop(guard);
    match result {
        Ok(Ok(())) => EXIT_OK,
        Ok(Err(message)) => {
            eprintln!("sheeps onboarding: {}", crate::sanitize::text(&message));
            EXIT_FAILURE
        }
        Err(_) => {
            eprintln!("sheeps onboarding: the screen panicked; the terminal was restored");
            EXIT_FAILURE
        }
    }
}

fn event_loop<B: Backend>(
    mut terminal: Terminal<B>,
    screen: &mut Screen,
    show_intro: bool,
) -> Result<(), String> {
    let mut intro_event = if show_intro {
        crate::tui::play_intro(&mut terminal, screen.palette, screen.unicode)?
    } else {
        None
    };
    if let Some(event) = intro_event.take() {
        handle_screen_event(screen, event);
        flush_pending_copy(screen);
    }
    loop {
        let now = Instant::now();
        screen.tick(now);
        if screen.needs_redraw {
            draw_frame(&mut terminal, screen)?;
            screen.needs_redraw = false;
        }
        if screen.quit {
            return Ok(());
        }
        let wait = screen
            .next_deadline()
            .map(|deadline| deadline.saturating_duration_since(Instant::now()))
            .unwrap_or(Duration::from_millis(250))
            .clamp(Duration::from_millis(1), Duration::from_millis(250));
        if event::poll(wait).map_err(|error| format!("poll: {error}"))? {
            handle_screen_event(
                screen,
                event::read().map_err(|error| format!("event: {error}"))?,
            );
            flush_pending_copy(screen);
        }
    }
}

fn handle_screen_event(screen: &mut Screen, event: Event) {
    match event {
        Event::Key(key) => screen.handle_key(key),
        Event::Mouse(mouse) => screen.handle_mouse(mouse, Instant::now()),
        Event::Paste(text) => screen.handle_paste(text),
        Event::Resize(_, _) => {
            screen.screen_selection.clear();
            screen.mouse_drag = MouseDragMode::None;
            screen.needs_redraw = true;
        }
        Event::FocusLost | Event::FocusGained => {}
    }
}

fn flush_pending_copy(screen: &mut Screen) {
    if let Some(text) = screen.take_pending_copy() {
        let result = crate::clipboard::copy(&text);
        screen.report_copy_result(result, Instant::now());
    }
}

fn draw_frame<B: Backend>(terminal: &mut Terminal<B>, screen: &mut Screen) -> Result<(), String> {
    let mut layout = FrameLayout::default();
    let mut snapshot = None;
    terminal
        .draw(|frame| {
            let area = frame.area();
            layout = view::draw_layout(screen, area, frame.buffer_mut());
            if let Some(rect) = layout.composer_text_rect {
                let wrap_width = usize::from(rect.width);
                let (row, col) = screen.input.cursor_visual_pos(wrap_width);
                let scroll = screen.input.scroll_offset().min(
                    screen
                        .input
                        .visual_lines(wrap_width)
                        .len()
                        .saturating_sub(usize::from(rect.height)),
                );
                if let Some(row) = row
                    .checked_sub(scroll)
                    .filter(|row| *row < usize::from(rect.height))
                {
                    frame.set_cursor_position(Position::new(
                        rect.x + col.min(wrap_width.saturating_sub(1)) as u16,
                        rect.y + row as u16,
                    ));
                }
            }
            snapshot = Some(frame.buffer_mut().clone());
        })
        .map_err(|error| format!("draw: {error}"))?;
    if let Some(buf) = snapshot {
        screen.publish_layout(layout, buf);
    } else {
        screen.publish_frame(Rect::default(), layout.hits);
    }
    terminal
        .backend_mut()
        .flush()
        .map_err(|error| format!("flush: {error}"))
}

/// Whether the terminal can host the onboarding screen.
pub(crate) fn is_interactive() -> bool {
    io::stdin().is_terminal() && io::stdout().is_terminal()
}
