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
mod commands;
mod herdr_runtime;
mod input;
mod leader;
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

/// Guard RAII: a ordem de drop importa. Mouse, paste e focus são desligados
/// antes de sair da alternate screen e restaurar o raw mode.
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
        .map_err(|error| format!("configuração do terminal: {error}"))?;
        Ok(guard)
    }

    fn restore(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        let mut stdout = io::stdout();
        // Primeiro as sequências de entrada; depois deixar a tela principal.
        // Assim um draw concorrente não pode reabilitar captura após a restauração.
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

/// Backend Crossterm com cursor opcional. Ratatui 0.30 consulta a posição após
/// o draw; o cursor só é visível quando o CLI anexado o expõe.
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

/// Executa a TUI. `runtime` permite plugar o adaptador real sem mudar a UI.
/// Retorna o motivo do encerramento para o chamador distinguir desanexar de
/// desligar o runtime.
pub fn run_with_runtime(
    runtime: Box<dyn RuntimePort>,
    options: TuiOptions,
) -> Result<ExitAction, String> {
    let guard = TerminalGuard::enter()?;
    let backend = EmbeddedBackend::new(io::stdout());
    let terminal = Terminal::new(backend).map_err(|error| format!("ratatui terminal: {error}"))?;
    let result = panic::catch_unwind(AssertUnwindSafe(|| run_loop(terminal, runtime, options)));
    drop(guard);
    result.map_err(|_| "the tui panicked; the terminal was restored".to_owned())?
}

fn run_loop<B: Backend>(
    mut terminal: Terminal<B>,
    runtime: Box<dyn RuntimePort>,
    options: TuiOptions,
) -> Result<ExitAction, String> {
    if intro_enabled() {
        play_intro(&mut terminal, &options)?;
    }
    let mut app = App::new(runtime, options);
    app.select_first();
    loop {
        app.tick(Instant::now());
        if app.needs_redraw {
            draw_frame(&mut terminal, &mut app)?;
            app.needs_redraw = false;
        }
        if let Some(action) = app.exit {
            return Ok(action);
        }

        // Espera bloqueante por input. O deadline do duplo clique ou do
        // próximo quadro de animação encurta a espera; nunca vira um `poll` de
        // duração zero em laço (isso queimava CPU e redesenhava a tela inteira
        // até o deadline expirar).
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
            let event = event::read().map_err(|error| format!("evento: {error}"))?;
            if let Some(event) = normalize_event(event) {
                app.handle_event(event, Instant::now());
            }
        }
    }
}

fn intro_enabled() -> bool {
    if std::env::args().any(|arg| arg == "--no-intro") {
        return false;
    }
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
}

fn play_intro<B: Backend>(terminal: &mut Terminal<B>, options: &TuiOptions) -> Result<(), String> {
    use ratatui::widgets::Widget;
    let start = Instant::now();
    let mut palette = theme::Palette::new(options.color_level);
    palette.panel = ratatui::style::Color::Black;
    let unicode = options.unicode && !options.plain;
    let accessories = [
        state::Accessory::Bow,
        state::Accessory::Crown,
        state::Accessory::Headphones,
        state::Accessory::Flower,
    ];
    loop {
        let elapsed = start.elapsed();
        if elapsed >= Duration::from_secs(4) {
            break;
        }
        if event::poll(Duration::from_millis(32)).map_err(|e| format!("intro input: {e}"))? {
            let _ = event::read().map_err(|e| format!("intro input: {e}"))?;
            break;
        }
        terminal
            .draw(|frame| {
                let area = frame.area();
                let buf = frame.buffer_mut();
                for y in area.y..area.bottom() {
                    for x in area.x..area.right() {
                        buf[(x, y)].set_bg(ratatui::style::Color::Black);
                    }
                }
                let t = elapsed.as_secs_f32();
                let center = area.x + area.width / 2;
                let baseline = area.y + area.height / 2 - 3;
                for (i, accessory) in accessories.iter().enumerate() {
                    let from_x =
                        animation::intro_position(t, i, area.x as f32, area.right() as f32);
                    let x = from_x as i32;
                    if t < 2.9 {
                        let face_area = ratatui::layout::Rect::new(
                            x.max(area.x as i32) as u16,
                            baseline.saturating_sub(1),
                            9,
                            6,
                        );
                        let pose = animation::intro_pose(t, i);
                        sheep::SheepFace::new(palette, *accessory, unicode)
                            .pose(pose)
                            .render(face_area, buf);
                    }
                }
                if t >= 2.6 {
                    let reveal = ((t - 2.6) / 0.65 * 6.0) as usize;
                    let title = "sheeps";
                    let shown = reveal.min(title.len());
                    let cursor = shown == title.len() && (t * 3.0) as u8 % 2 == 0;
                    let label = format!("{}{}", &title[..shown], if cursor { "_" } else { "" });
                    let x = center.saturating_sub((label.len() / 2) as u16);
                    buf.set_string(
                        x,
                        baseline + 5,
                        &label,
                        ratatui::style::Style::default()
                            .fg(ratatui::style::Color::Rgb(246, 205, 116)),
                    );
                    if t > 3.1 {
                        let subtitle = "herdr runs · sheeps decides";
                        let x = center.saturating_sub((subtitle.len() as u16) / 2);
                        buf.set_string(
                            x,
                            baseline + 7,
                            subtitle,
                            ratatui::style::Style::default()
                                .fg(ratatui::style::Color::Rgb(165, 168, 164)),
                        );
                    }
                }
            })
            .map_err(|e| format!("intro draw: {e}"))?;
    }
    Ok(())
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
    let runtime = HerdrRuntime::connect(sheeps_herdr::HerdrConfig::default())?;
    run_with_runtime(Box::new(runtime), options)
}

/// Classificação de eventos mantida para compatibilidade com o scaffold.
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

    /// Filho executado dentro de um PTY real por `script`.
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
