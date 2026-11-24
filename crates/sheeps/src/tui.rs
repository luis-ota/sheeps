//! Esqueleto da TUI (ratatui 0.30.2 + crossterm 0.29.0, ADR 013).
//!
//! Nenhum loop de terminal, captura de mouse ou renderização existe ainda.
//! A paleta segue docs/product/tui-direction.md §10 (tokens truecolor;
//! fallback 256 → 16 → `NO_COLOR` fica para a fase de TUI).
//!
//! O loop real precisa: guard RAII para mouse/terminal, restauração em
//! erro/panic, hit-testing por draw e estados textuais sempre visíveis.

#![allow(dead_code)] // scaffold: constantes usadas quando a TUI existir

use ratatui::style::Color;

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
/// Ociosidade e descanso.
pub const LAVENDER: Color = Color::Rgb(0xBE, 0xAA, 0xEB);

/// Placeholder de classificação de eventos (crossterm com feature `events`).
/// A captura e o tratamento reais chegam com a TUI.
pub fn event_kind(event: &crossterm::event::Event) -> &'static str {
    match event {
        crossterm::event::Event::Key(_) => "key",
        crossterm::event::Event::Mouse(_) => "mouse",
        crossterm::event::Event::Resize(_, _) => "resize",
        _ => "other",
    }
}

/// Placeholder: a TUI interativa não existe nesta fase.
pub fn run() -> Result<(), String> {
    Err("a TUI interativa ainda não existe nesta fase de scaffold".to_owned())
}
