//! Paleta semântica da TUI, com downgrade explícito de cor.
//!
//! Ratatui/Crossterm não negociam truecolor de forma confiável. O Sheeps
//! escolhe o nível uma vez por execução e o aplica também ao terminal embutido.

use ratatui::style::{Color, Modifier, Style};

/// Token RGB independente do backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

pub const WOOL: Rgb = Rgb(0xFC, 0xFC, 0xF8);
pub const FACE: Rgb = Rgb(0x5B, 0x45, 0x36);
pub const SKIN: Rgb = Rgb(0xE8, 0xBA, 0xA8);
pub const BLUSH: Rgb = Rgb(0xF2, 0x97, 0xA6);
pub const SHADOW: Rgb = Rgb(0xA5, 0xA8, 0xA4);
pub const MINT: Rgb = Rgb(0x8B, 0xDD, 0xB5);
pub const HONEY: Rgb = Rgb(0xF6, 0xCD, 0x74);
pub const CORAL: Rgb = Rgb(0xF0, 0x80, 0x80);
pub const LAVENDER: Rgb = Rgb(0xBE, 0xAA, 0xEB);
pub const PASTURE: Rgb = Rgb(0x10, 0x18, 0x14);
pub const PANEL: Rgb = Rgb(0x1C, 0x27, 0x20);
pub const INK: Rgb = Rgb(0xEB, 0xEF, 0xE0);
pub const MUTED: Rgb = Rgb(0x92, 0xA4, 0x91);

/// Nível de cor resolvido para esta execução.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorLevel {
    NoColor,
    Ansi16,
    Indexed256,
    TrueColor,
}

impl ColorLevel {
    /// `SHEEPS_COLOR=truecolor|256|16|none` força um nível. Caso contrário,
    /// `NO_COLOR` desliga cor e `COLORTERM=truecolor|24bit` habilita RGB.
    pub fn detect() -> Self {
        if std::env::var_os("NO_COLOR").is_some()
            || std::env::var_os("TERM").as_deref() == Some("dumb".as_ref())
        {
            return Self::NoColor;
        }
        if let Ok(value) = std::env::var("SHEEPS_COLOR") {
            match value.to_ascii_lowercase().as_str() {
                "none" | "no-color" | "no_color" | "plain" => return Self::NoColor,
                "16" | "ansi" | "ansi16" => return Self::Ansi16,
                "256" | "indexed" | "indexed256" => return Self::Indexed256,
                "truecolor" | "rgb" | "24bit" => return Self::TrueColor,
                _ => {}
            }
        }
        match std::env::var("COLORTERM").as_deref() {
            Ok("truecolor" | "24bit") => Self::TrueColor,
            _ => Self::Indexed256,
        }
    }

    pub fn resolve(self, rgb: Rgb) -> Color {
        match self {
            Self::NoColor => Color::Reset,
            Self::TrueColor => Color::Rgb(rgb.0, rgb.1, rgb.2),
            Self::Indexed256 => Color::Indexed(rgb_to_indexed(rgb)),
            Self::Ansi16 => rgb_to_ansi(rgb),
        }
    }

    pub fn resolve_optional(self, rgb: Option<Rgb>) -> Color {
        rgb.map_or(Color::Reset, |value| self.resolve(value))
    }
}

fn rgb_to_indexed(rgb: Rgb) -> u8 {
    // Aproxima primeiro pela escala 6x6x6; o cinza é avaliado separadamente.
    let levels = [0, 95, 135, 175, 215, 255];
    let channel = |v: u8| {
        levels
            .iter()
            .enumerate()
            .min_by_key(|(_, level)| v.abs_diff(**level))
            .map_or(0, |(index, _)| index as u8)
    };
    let (r, g, b) = (channel(rgb.0), channel(rgb.1), channel(rgb.2));
    let cube = 16 + 36 * r + 6 * g + b;
    let average = (u16::from(rgb.0) + u16::from(rgb.1) + u16::from(rgb.2)) / 3;
    let gray_index = average.saturating_sub(8).min(23) as u8;
    let gray = 8 + 10 * gray_index;
    let gray_distance = u16::from(rgb.0.abs_diff(gray))
        + u16::from(rgb.1.abs_diff(gray))
        + u16::from(rgb.2.abs_diff(gray));
    let cube_distance = u16::from(rgb.0.abs_diff(levels[usize::from(r)]))
        + u16::from(rgb.1.abs_diff(levels[usize::from(g)]))
        + u16::from(rgb.2.abs_diff(levels[usize::from(b)]));
    if gray_distance + 3 < cube_distance {
        232 + gray_index
    } else {
        cube
    }
}

fn rgb_to_ansi(rgb: Rgb) -> Color {
    // Distância simples às cores ANSI mais próximas; brilho é decidido pelo
    // maior canal para preservar os accents pastel em terminais de 16 cores.
    const ANSI: [(u8, u8, u8, Color); 16] = [
        (0, 0, 0, Color::Black),
        (170, 0, 0, Color::Red),
        (0, 170, 0, Color::Green),
        (170, 85, 0, Color::Yellow),
        (0, 0, 170, Color::Blue),
        (170, 0, 170, Color::Magenta),
        (0, 170, 170, Color::Cyan),
        (170, 170, 170, Color::Gray),
        (85, 85, 85, Color::DarkGray),
        (255, 85, 85, Color::LightRed),
        (85, 255, 85, Color::LightGreen),
        (255, 255, 85, Color::LightYellow),
        (85, 85, 255, Color::LightBlue),
        (255, 85, 255, Color::LightMagenta),
        (85, 255, 255, Color::LightCyan),
        (255, 255, 255, Color::White),
    ];
    ANSI.iter()
        .min_by_key(|(r, g, b, _)| rgb.0.abs_diff(*r) + rgb.1.abs_diff(*g) + rgb.2.abs_diff(*b))
        .map_or(Color::Reset, |(_, _, _, color)| *color)
}

/// Cores já resolvidas para um backend.
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    level: ColorLevel,
    pub pasture: Color,
    pub panel: Color,
    pub ink: Color,
    pub muted: Color,
    pub border: Color,
    pub wool: Color,
    pub face: Color,
    pub skin: Color,
    pub blush: Color,
    pub shadow: Color,
    pub mint: Color,
    pub honey: Color,
    pub coral: Color,
    pub lavender: Color,
    pub selection: Color,
}

impl Palette {
    pub fn new(level: ColorLevel) -> Self {
        Self {
            level,
            pasture: level.resolve(PASTURE),
            panel: level.resolve(PANEL),
            ink: level.resolve(INK),
            muted: level.resolve(MUTED),
            border: level.resolve(SHADOW),
            wool: level.resolve(WOOL),
            face: level.resolve(FACE),
            skin: level.resolve(SKIN),
            blush: level.resolve(BLUSH),
            shadow: level.resolve(SHADOW),
            mint: level.resolve(MINT),
            honey: level.resolve(HONEY),
            coral: level.resolve(CORAL),
            lavender: level.resolve(LAVENDER),
            selection: level.resolve(PANEL),
        }
    }

    pub fn detect() -> Self {
        Self::new(ColorLevel::detect())
    }

    pub const fn level(self) -> ColorLevel {
        self.level
    }

    pub fn base(self) -> Style {
        Style::new().fg(self.ink).bg(self.pasture)
    }

    pub fn panel(self) -> Style {
        Style::new().fg(self.ink).bg(self.panel)
    }

    pub fn muted(self) -> Style {
        Style::new().fg(self.muted).bg(self.pasture)
    }

    pub fn selected(self, accent: Color) -> Style {
        let mut style = Style::new().fg(self.ink).bg(self.selection);
        if self.level != ColorLevel::NoColor {
            style = style.fg(accent);
        }
        style.add_modifier(Modifier::BOLD)
    }

    pub fn status_color(self, status: crate::tui::state::BotStatus) -> Color {
        use crate::tui::state::BotStatus;
        self.level.resolve(match status {
            BotStatus::Working | BotStatus::Done => MINT,
            BotStatus::Blocked => HONEY,
            BotStatus::Idle => LAVENDER,
            BotStatus::Failed => CORAL,
            BotStatus::Unknown => SHADOW,
            BotStatus::Preparing => MUTED,
        })
    }

    /// Converte cores SGR do parser VT para o nível escolhido.
    pub fn vt_color(self, color: vt100::Color, default: Color) -> Color {
        match (self.level, color) {
            (_, vt100::Color::Default) => default,
            (ColorLevel::NoColor, _) => Color::Reset,
            (ColorLevel::Ansi16, vt100::Color::Idx(index)) => indexed_to_ansi(index),
            (_, vt100::Color::Idx(index)) => Color::Indexed(index),
            (ColorLevel::TrueColor, vt100::Color::Rgb(r, g, b)) => Color::Rgb(r, g, b),
            (_, vt100::Color::Rgb(r, g, b)) => self.level.resolve(Rgb(r, g, b)),
        }
    }
}

fn indexed_to_ansi(index: u8) -> Color {
    match index {
        0 => Color::Black,
        1 => Color::Red,
        2 => Color::Green,
        3 => Color::Yellow,
        4 => Color::Blue,
        5 => Color::Magenta,
        6 => Color::Cyan,
        7 => Color::Gray,
        8 => Color::DarkGray,
        9 => Color::LightRed,
        10 => Color::LightGreen,
        11 => Color::LightYellow,
        12 => Color::LightBlue,
        13 => Color::LightMagenta,
        14 => Color::LightCyan,
        15 => Color::White,
        value => indexed_rgb(value).map_or(Color::Reset, rgb_to_ansi),
    }
}

fn indexed_rgb(index: u8) -> Option<Rgb> {
    if index >= 232 {
        let gray = 8 + 10 * (index - 232);
        return Some(Rgb(gray, gray, gray));
    }
    if (16..=231).contains(&index) {
        let value = index - 16;
        let levels = [0, 95, 135, 175, 215, 255];
        return Some(Rgb(
            levels[usize::from(value / 36)],
            levels[usize::from((value / 6) % 6)],
            levels[usize::from(value % 6)],
        ));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aproxima_rgb_para_256_sem_panico() {
        for rgb in [WOOL, SKIN, PANEL, MUTED, MINT] {
            assert!((16..=255).contains(&rgb_to_indexed(rgb)));
        }
    }

    #[test]
    fn none_color_nao_emite_rgb_nem_indexed() {
        let palette = Palette::new(ColorLevel::NoColor);
        assert_eq!(palette.mint, Color::Reset);
        assert_eq!(
            palette.vt_color(vt100::Color::Rgb(1, 2, 3), Color::Reset),
            Color::Reset
        );
    }

    #[test]
    fn ansi_mapeia_cores_basicas() {
        assert_eq!(indexed_to_ansi(1), Color::Red);
        assert_eq!(indexed_to_ansi(15), Color::White);
    }
}
