//! TUI Sheeps: sidebar de pastos, ovelhas e terminal VT embutido.
//!
//! O desenho é Ratatui/Crossterm; o parser `vt100` mantém ANSI, cursor,
//! alternate screen e scrollback. `RuntimePort` é a fronteira para o runtime
//! real. Nesta fase os dados e o CLI são mock, mas o caminho de input, resize,
//! eventos e renderização já é o mesmo.

mod app;
mod commands;
mod input;
mod runtime;
mod sheep;
mod state;
mod theme;
mod ui;

use std::io::{self, Write};
use std::panic::{self, AssertUnwindSafe};
use std::time::{Duration, Instant};

use crossterm::cursor::{Hide, Show};
use crossterm::event::{
    self, DisableBracketedPaste, DisableFocusChange, DisableMouseCapture,
    EnableBracketedPaste, EnableFocusChange, EnableMouseCapture, Event,
};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::Backend;
use ratatui::layout::Position;
use ratatui::{Terminal, TerminalOptions, Viewport};

pub use app::{App, TuiOptions};
pub use runtime::{MockRuntime, RuntimeEvent, RuntimePort, TerminalBinding, TerminalSession};
pub use state::{BotStatus, ConnectionState, Mode, Overlay, Snapshot};
pub use theme::{ColorLevel, Palette};

/// Guard RAII: a ordem de drop importa. Mouse, paste e focus são desligados
/// antes de sair da alternate screen e restaurar o raw mode.
struct TerminalGuard {
    active: bool,
}

impl TerminalGuard {
    fn enter() -> Result<Self, String> {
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
struct EmbeddedBackend<W: Write> {
    inner: ratatui::backend::CrosstermBackend<W>,
}

impl<W: Write> EmbeddedBackend<W> {
    fn new(writer: W) -> Self {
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
        self.inner.size()
    }

    fn window_size(&mut self) -> Result<ratatui::backend::WindowSize, Self::Error> {
        self.inner.window_size()
    }

    fn flush(&mut self) -> Result<(), Self::Error> {
        self.inner.flush()
    }
}

fn normalize_event(event: Event) -> Option<input::InputEvent> {
    match event {
        Event::Key(key) => Some(input::InputEvent::Key(key)),
        Event::Mouse(mouse) => Some(input::InputEvent::Mouse(mouse)),
        Event::Paste(text) => Some(input::InputEvent::Paste(text)),
        Event::Resize(_, _) => Some(input::InputEvent::Resize),
        Event::FocusLost => Some(input::InputEvent::FocusLost),
        Event::FocusGained => None,
    }
}

/// Executa a TUI mock. `runtime` permite plugar o adaptador real sem mudar a UI.
pub fn run_with_runtime(
    runtime: Box<dyn RuntimePort>,
    options: TuiOptions,
) -> Result<(), String> {
    let guard = TerminalGuard::enter()?;
    let backend = EmbeddedBackend::new(io::stdout());
    let size = backend
        .size()
        .map_err(|error| format!("tamanho do terminal: {error}"))?;
    let terminal = Terminal::with_options(
        backend,
        TerminalOptions::new().with_viewport(Viewport::Fullsize(size)),
    )
    .map_err(|error| format!("terminal Ratatui: {error}"))?;
    let result = panic::catch_unwind(AssertUnwindSafe(|| run_loop(terminal, runtime, options)));
    drop(guard);
    result.map_err(|_| "a TUI entrou em pânico; o terminal foi restaurado".to_owned())?
}

fn run_loop<B: Backend>(
    mut terminal: Terminal<B>,
    runtime: Box<dyn RuntimePort>,
    options: TuiOptions,
) -> Result<(), String> {
    let mut app = App::new(runtime, options);
    app.select_first();
    loop {
        app.tick(Instant::now());
        let rendered = terminal
            .draw(|frame| ui::draw(&mut app, frame))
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
            .map_err(|error| format!("flush: {error}"))?;
        if app.quit {
            return Ok(());
        }

        let timeout = app.normalizer_deadline();
        if timeout.is_some()
            && !event::poll(Duration::ZERO).map_err(|error| format!("poll: {error}"))?
        {
            app.handle_event(input::InputEvent::Tick, Instant::now());
            continue;
        }
        let poll_timeout = timeout
            .map(|deadline| {
                deadline
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(250))
            })
            .unwrap_or(Duration::from_millis(250));
        if event::poll(poll_timeout).map_err(|error| format!("poll: {error}"))? {
            let event = event::read().map_err(|error| format!("evento: {error}"))?;
            if let Some(event) = normalize_event(event) {
                app.handle_event(event, Instant::now());
            }
        }
    }
}

pub fn run(options: TuiOptions) -> Result<(), String> {
    run_with_runtime(Box::new(MockRuntime::new()), options)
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
