//! TUI mínima e interativa sobre o mesmo client do coordenador.
//!
//! Não acessa writer nem SQLite. A TUI completa com hit-testing por mouse
//! continua no plano da direção de TUI; aqui há leitura, teclado e mouse
//! capturados com guard RAII e restauração garantida.

use std::io::{Stdout, Write};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossterm::{
    event::{DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEventKind},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{
    Terminal,
    backend::CrosstermBackend,
    layout::{Constraint, Layout},
    style::{Color, Modifier, Style},
    text::{Line, Text},
    widgets::{Block, Borders, Paragraph},
};

use crate::commands::context::AppContext;
use crate::coordinator_client::{CoordinatorApi, CoordinatorClient};
use crate::error::AppError;
use crate::protocol::RequestCommand;

/// Fundo principal.
pub const PASTURE: Color = Color::Rgb(0x10, 0x18, 0x14);
/// Painéis e cartões.
pub const PANEL: Color = Color::Rgb(0x1C, 0x27, 0x20);
/// Texto principal.
pub const INK: Color = Color::Rgb(0xEB, 0xEF, 0xE0);
/// Trabalho, foco e sucesso.
pub const MINT: Color = Color::Rgb(0x8B, 0xDD, 0xB5);
/// Aprovação e atenção.
pub const HONEY: Color = Color::Rgb(0xF6, 0xCD, 0x74);
/// Falha e ajuda.
pub const CORAL: Color = Color::Rgb(0xF0, 0x80, 0x80);

struct TuiGuard;

impl TuiGuard {
    fn enter() -> Result<(Self, std::io::Stdout), AppError> {
        enable_raw_mode().map_err(tui_error)?;
        let mut stdout = std::io::stdout();
        execute!(stdout, EnterAlternateScreen, EnableMouseCapture).map_err(tui_error)?;
        Ok((Self, stdout))
    }
}

impl Drop for TuiGuard {
    fn drop(&mut self) {
        let mut stdout = std::io::stdout();
        let _ = execute!(stdout, LeaveAlternateScreen, DisableMouseCapture);
        let _ = disable_raw_mode();
        let _ = stdout.flush();
    }
}

fn tui_error(_: std::io::Error) -> AppError {
    AppError::new(
        crate::error::ErrorCode::Internal,
        "terminal não pôde entrar no modo TUI",
    )
}

pub async fn run(ctx: Arc<AppContext>) -> Result<(), AppError> {
    let (_guard, stdout) = TuiGuard::enter()?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)
        .map_err(|_| AppError::internal())?;
    let client = CoordinatorClient::new(
        ctx.paths.socket_path(),
        Duration::from_millis(ctx.config.coordinator.request_timeout_ms),
    );

    let mut last_refresh = Instant::now() - Duration::from_secs(1);
    let mut herd_view = serde_json::json!({"herd": ctx.config.herd, "sheep": [], "gates": []});
    let mut status = "q/esc sai · r atualiza".to_owned();
    let mut mouse_clicks = 0_u64;

    loop {
        terminal
            .draw(|frame| draw(frame, &herd_view, &status, mouse_clicks))
            .map_err(|_| AppError::internal())?;

        if last_refresh.elapsed() >= Duration::from_secs(1) {
            match client
                .boxed_request(
                    RequestCommand::ListSheep {
                        state: None,
                        machine: None,
                    },
                    None,
                )
                .await
            {
                Ok(value) => {
                    herd_view = value;
                    status = "ao vivo".to_owned();
                }
                Err(error) => status = error.message,
            }
            last_refresh = Instant::now();
        }

        let next = if crossterm::event::poll(Duration::from_millis(100))
            .map_err(|_| AppError::internal())?
        {
            crossterm::event::read().map_err(|_| AppError::internal())?
        } else {
            continue;
        };
        match next {
            Event::Key(key) if key.kind == KeyEventKind::Press => match key.code {
                KeyCode::Char('q') | KeyCode::Esc => break,
                KeyCode::Char('c') if key.modifiers.contains(crossterm::event::KeyModifiers::CONTROL) => {
                    return Err(AppError::new(crate::error::ErrorCode::Interrupted, "TUI interrompida"));
                }
                _ => {}
            },
            Event::Mouse(mouse) if matches!(mouse.kind, crossterm::event::MouseEventKind::Down(_)) => {
                mouse_clicks = mouse_clicks.saturating_add(1);
            }
            _ => {}
        }
    }
    Ok(())
}

fn draw(
    frame: &mut ratatui::Frame<'_>,
    herd_view: &serde_json::Value,
    status: &str,
    mouse_clicks: u64,
) {
    let background = Block::default().style(Style::default().bg(PASTURE));
    frame.render_widget(background, frame.area());

    let rows = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(3),
        Constraint::Length(3),
    ])
    .split(frame.area());

    let summary = format!(
        "SHEEPS · {} · {} ovelha(s) · {} gate(s)",
        herd_view.get("herd").and_then(serde_json::Value::as_str).unwrap_or("default"),
        herd_view.get("sheep").and_then(serde_json::Value::as_array).map(Vec::len).unwrap_or(0),
        herd_view.get("gates").and_then(serde_json::Value::as_array).map(Vec::len).unwrap_or(0),
    );
    let header = Paragraph::new(Text::from(Line::styled(
        summary,
        Style::default().fg(INK).bg(PANEL).add_modifier(Modifier::BOLD),
    )))
    .block(Block::default().borders(Borders::ALL).border_style(Style::default().fg(MINT)));
    frame.render_widget(header, rows[0]);

    let mut lines = Vec::new();
    for item in herd_view
        .get("sheep")
        .and_then(serde_json::Value::as_array)
        .cloned()
        .unwrap_or_default()
    {
        let name = item.get("name").and_then(serde_json::Value::as_str).unwrap_or("?");
        let state = item
            .get("run")
            .and_then(|run| run.get("observed"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or("unknown");
        let task = item
            .get("run")
            .and_then(|run| run.get("task"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let color = match state {
            "running" => MINT,
            "waiting_gate" | "waiting_input" => HONEY,
            "failed" | "timed_out" => CORAL,
            _ => INK,
        };
        lines.push(Line::styled(
            format!("{state:<13} {name:<14} {task}"),
            Style::default().fg(color),
        ));
    }
    if lines.is_empty() {
        lines.push(Line::from("Nenhuma ovelha ativa."));
    }
    let list = Paragraph::new(Text::from(lines))
        .block(Block::default().title(" REBANHO ").borders(Borders::ALL));
    frame.render_widget(list, rows[1]);

    let footer = Paragraph::new(format!("status: {status} · cliques: {mouse_clicks}"))
        .block(Block::default().borders(Borders::ALL));
    frame.render_widget(footer, rows[2]);
}

#[allow(dead_code)]
fn drain_stream(_stdout: &Stdout) {}

/// Classificação usada por testes e pela futura camada de gestos.
pub fn event_kind(event: &Event) -> &'static str {
    match event {
        Event::Key(_) => "key",
        Event::Mouse(_) => "mouse",
        Event::Resize(_, _) => "resize",
        Event::FocusGained | Event::FocusLost => "focus",
        Event::Paste(_) => "paste",
    }
}
