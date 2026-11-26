//! Face pixel art 8×3, desenhada célula a célula no `Buffer` do Ratatui.
//!
//! A geometria vem de `docs/assets/sheep-faces.sh`. O acessório aparece no
//! topo sem alterar a silhueta; `NO_COLOR` mantém a arte e usa negrito.

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::widgets::Widget;

use super::animation::{Fx, Pose};
use super::state::Accessory;
use super::theme::Palette;

const BASE: [&str; 3] = ["██▀▀▀▀██", "█▄▀  ▀▄█", "▀██▄▄██▀"];
const PLAIN: [&str; 3] = ["[oooooo]", "[o]  [o]", "[o____o]"];

pub struct SheepFace {
    palette: Palette,
    accessory: Accessory,
    unicode: bool,
    pose: Pose,
}

impl SheepFace {
    pub fn new(palette: Palette, accessory: Accessory, unicode: bool) -> Self {
        Self {
            palette,
            accessory,
            unicode,
            pose: Pose::default(),
        }
    }

    pub fn pose(mut self, pose: Pose) -> Self {
        self.pose = pose;
        self
    }

    pub const fn width(&self) -> u16 {
        8
    }

    pub fn height(&self) -> u16 {
        if self.accessory == Accessory::None {
            3
        } else {
            4
        }
    }

    /// Altura necessária para desenhar sem cortar o pulinho: a arte mais uma
    /// linha de respiro acima.
    pub fn animated_height(&self) -> u16 {
        self.height() + 1
    }
}

impl Widget for SheepFace {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.is_empty() {
            return;
        }
        let art_height = self.height();
        // Quando há espaço, uma linha fica reservada para o pulinho. Áreas
        // apertadas continuam desenhando a arte no topo, sem cortar nada.
        let reserve = u16::from(area.height > art_height);
        let art_top = area.y + reserve;
        let hop = u16::from(self.pose.hop.min(1));
        let base_y = (art_top
            + if self.accessory == Accessory::None {
                0
            } else {
                1
            })
        .saturating_sub(hop);
        let blink = self.pose.blink;
        for (row, line) in (if self.unicode { &BASE } else { &PLAIN })
            .iter()
            .enumerate()
        {
            let y = base_y.saturating_add(row as u16);
            if y >= area.bottom() {
                break;
            }
            for (col, symbol) in line.chars().enumerate() {
                let x = area.x + col as u16;
                if x >= area.right() {
                    break;
                }
                let mut style = Style::new().bg(self.palette.panel);
                if self.unicode {
                    style = match (row, col) {
                        (0, 2..=5) => style.fg(self.palette.wool).bg(self.palette.skin),
                        (0, _) => style.fg(self.palette.wool),
                        (1, 3..=4) => style.fg(self.palette.wool).bg(self.palette.skin),
                        (1, 2 | 5) => style.fg(self.palette.face).bg(self.palette.skin),
                        (1, _) => style.fg(self.palette.wool).bg(self.palette.skin),
                        (2, 0 | 7) => style.fg(self.palette.shadow),
                        (2, 3..=4) => style.fg(self.palette.wool).bg(self.palette.skin),
                        (2, _) => style.fg(self.palette.wool),
                        _ => style,
                    };
                } else {
                    style = style.fg(self.palette.wool).add_modifier(Modifier::BOLD);
                }
                let glyph = if blink && row == 1 && self.unicode && matches!(col, 2 | 5) {
                    '▄'
                } else if blink && row == 1 && !self.unicode && matches!(col, 1 | 6) {
                    '-'
                } else {
                    symbol
                };
                if let Some(cell) = buf.cell_mut(Position::new(x, y)) {
                    cell.set_symbol(&glyph.to_string());
                    cell.set_style(style);
                }
            }
        }
        if self.accessory != Accessory::None && self.unicode && area.height >= 4 {
            let line = match self.accessory {
                Accessory::None => "",
                Accessory::Bow => " ▄▀█▀▄",
                Accessory::Crown => " ▄ ▄ ▄",
                Accessory::Flower => "   ▄▀▄",
                Accessory::Headphones => "▄▀▀▀▀▀▀▄",
                Accessory::TopHat => " ▄▄▄▄▄",
                Accessory::WitchHat => "   ▄█",
            };
            let accent = match self.accessory {
                Accessory::Bow | Accessory::Flower => self.palette.blush,
                Accessory::Crown | Accessory::TopHat => self.palette.honey,
                Accessory::Headphones => self.palette.lavender,
                Accessory::WitchHat => self.palette.lavender,
                Accessory::None => self.palette.muted,
            };
            for (col, symbol) in line.chars().enumerate() {
                let x = area.x + col as u16;
                if x >= area.right() {
                    break;
                }
                if let Some(cell) = buf.cell_mut(Position::new(x, art_top.saturating_sub(hop))) {
                    cell.set_symbol(&symbol.to_string());
                    cell.set_style(Style::new().fg(accent).bg(self.palette.panel));
                }
            }
        }
        self.render_fx(area, art_top, buf);
    }
}

impl SheepFace {
    fn render_fx(&self, area: Rect, art_top: u16, buf: &mut Buffer) {
        if area.width <= 8 {
            return;
        }
        let (glyph, color, row) = match self.pose.fx {
            Fx::None => return,
            Fx::Working(phase) => {
                let glyph = match (self.unicode, phase % 4) {
                    (true, 0) => '·',
                    (true, 1) => '˙',
                    (true, 2) => '⋅',
                    (true, _) => ' ',
                    (false, 0) => '.',
                    (false, 1) => ':',
                    (false, 2) => '.',
                    (false, _) => ' ',
                };
                (glyph, self.palette.mint, art_top)
            }
            Fx::Alert(phase) => (
                '!',
                self.palette.honey,
                area.y + u16::from(phase % 2 == 1 && area.height > 1),
            ),
            Fx::Sparkle(phase) => {
                let glyph = match (self.unicode, phase % 4) {
                    (true, 0) => '·',
                    (true, 1) => '✦',
                    (true, 2) => '+',
                    (true, _) => '✧',
                    (false, 0) => '.',
                    (false, 1) => '+',
                    (false, 2) => '*',
                    (false, _) => ':',
                };
                (glyph, self.palette.honey, area.y)
            }
        };
        if glyph == ' ' {
            return;
        }
        if let Some(cell) = buf.cell_mut(Position::new(
            area.x + 8,
            row.min(area.bottom().saturating_sub(1)),
        )) {
            cell.set_symbol(&glyph.to_string());
            cell.set_style(Style::new().fg(color).bg(self.palette.panel));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn face_unicode_preserva_geometria_8x3() {
        assert_eq!(BASE[0].chars().count(), 8);
        assert!(BASE.iter().all(|line| line.chars().count() == 8));
        assert_eq!(
            SheepFace::new(
                Palette::new(super::super::theme::ColorLevel::NoColor),
                Accessory::None,
                true
            )
            .height(),
            3
        );
    }

    #[test]
    fn fallback_plain_tem_8_colunas() {
        let palette = Palette::new(super::super::theme::ColorLevel::NoColor);
        let mut buf = Buffer::empty(Rect::new(0, 0, 8, 3));
        SheepFace::new(palette, Accessory::None, false).render(Rect::new(0, 0, 8, 3), &mut buf);
        assert_eq!(buf[(0, 0)].symbol(), "[");
    }

    #[test]
    fn piscar_fecha_os_olhos_sem_mudar_a_silhueta() {
        let palette = Palette::new(super::super::theme::ColorLevel::NoColor);
        let mut buf = Buffer::empty(Rect::new(0, 0, 9, 4));
        SheepFace::new(palette, Accessory::None, true)
            .pose(Pose {
                blink: true,
                ..Pose::default()
            })
            .render(Rect::new(0, 0, 9, 4), &mut buf);
        assert_eq!(buf[(2, 2)].symbol(), "▄");
        assert_eq!(buf[(5, 2)].symbol(), "▄");
        assert_eq!(buf[(0, 1)].symbol(), "█");
    }

    #[test]
    fn pulinho_ocupa_a_linha_de_respiro() {
        let palette = Palette::new(super::super::theme::ColorLevel::NoColor);
        let mut rest = Buffer::empty(Rect::new(0, 0, 9, 4));
        SheepFace::new(palette, Accessory::None, true).render(Rect::new(0, 0, 9, 4), &mut rest);
        assert_eq!(rest[(0, 0)].symbol(), " ");
        let mut hopping = Buffer::empty(Rect::new(0, 0, 9, 4));
        SheepFace::new(palette, Accessory::None, true)
            .pose(Pose {
                hop: 1,
                ..Pose::default()
            })
            .render(Rect::new(0, 0, 9, 4), &mut hopping);
        assert_eq!(hopping[(0, 0)].symbol(), "█");
    }
}
