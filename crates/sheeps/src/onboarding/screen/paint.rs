//! Buffer canvas and semantic text styles for the onboarding screen.

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};

use super::model::{Action, HitArea};
use crate::tui::theme::Palette;

pub(super) struct Canvas<'a> {
    pub(super) buf: &'a mut Buffer,
    pub(super) area: Rect,
    pub(super) palette: Palette,
    pub(super) unicode: bool,
}

fn plain_char(ch: char, unicode: bool) -> char {
    if unicode {
        return ch;
    }
    match ch {
        '·' => '|',
        '▸' => '>',
        '…' => '.',
        '┌' | '┐' | '└' | '┘' => '+',
        '─' => '-',
        '│' => '|',
        _ => ch,
    }
}

impl Canvas<'_> {
    pub(super) fn fill(&mut self) {
        for y in self.area.top()..self.area.bottom() {
            for x in self.area.left()..self.area.right() {
                if let Some(cell) = self.buf.cell_mut(Position::new(x, y)) {
                    cell.set_symbol(" ");
                    cell.set_style(Style::new().bg(self.palette.pasture));
                }
            }
        }
    }

    pub(super) fn put(&mut self, x: u16, y: u16, text: &str, style: Style) {
        if y < self.area.top() || y >= self.area.bottom() {
            return;
        }
        let unicode = self.unicode;
        for (index, ch) in text
            .chars()
            .filter(|ch| crate::sanitize::keeps(*ch))
            .map(|ch| plain_char(ch, unicode))
            .enumerate()
        {
            let column = x.saturating_add(index as u16);
            if column >= self.area.right() {
                break;
            }
            if let Some(cell) = self.buf.cell_mut(Position::new(column, y)) {
                cell.set_symbol(&ch.to_string());
                cell.set_style(style);
            }
        }
    }

    pub(super) fn put_clipped(&mut self, x: u16, y: u16, max_width: u16, text: &str, style: Style) {
        if y < self.area.top() || y >= self.area.bottom() || max_width == 0 {
            return;
        }
        let limit = x.saturating_add(max_width).min(self.area.right());
        let allowed = limit.saturating_sub(x) as usize;
        if allowed == 0 {
            return;
        }
        let unicode = self.unicode;
        let kept: Vec<char> = text
            .chars()
            .filter(|ch| crate::sanitize::keeps(*ch))
            .map(|ch| plain_char(ch, unicode))
            .collect();
        if kept.len() <= allowed {
            for (index, ch) in kept.into_iter().enumerate() {
                let column = x.saturating_add(index as u16);
                if let Some(cell) = self.buf.cell_mut(Position::new(column, y)) {
                    cell.set_symbol(&ch.to_string());
                    cell.set_style(style);
                }
            }
            return;
        }
        let take = allowed.saturating_sub(1);
        for (index, ch) in kept.into_iter().take(take).enumerate() {
            let column = x.saturating_add(index as u16);
            if let Some(cell) = self.buf.cell_mut(Position::new(column, y)) {
                cell.set_symbol(&ch.to_string());
                cell.set_style(style);
            }
        }
        let ellipsis_col = x.saturating_add(take as u16);
        if ellipsis_col < limit
            && let Some(cell) = self.buf.cell_mut(Position::new(ellipsis_col, y))
        {
            cell.set_symbol(if unicode { "…" } else { "." });
            cell.set_style(style);
        }
    }

    pub(super) fn fill_rect(&mut self, rect: Rect, style: Style) {
        for y in rect.top()..rect.bottom().min(self.area.bottom()) {
            for x in rect.left()..rect.right().min(self.area.right()) {
                if let Some(cell) = self.buf.cell_mut(Position::new(x, y)) {
                    cell.set_symbol(" ");
                    cell.set_style(style);
                }
            }
        }
    }

    pub(super) fn button(
        &mut self,
        x: u16,
        y: u16,
        label: &str,
        action: Action,
        hovered: bool,
        hits: &mut Vec<HitArea>,
    ) -> u16 {
        self.styled_button(x, y, label, accent(self.palette), action, hovered, hits)
    }

    pub(super) fn panel_button(
        &mut self,
        x: u16,
        y: u16,
        label: &str,
        action: Action,
        hovered: bool,
        hits: &mut Vec<HitArea>,
    ) -> u16 {
        self.styled_button(
            x,
            y,
            label,
            panel_accent(self.palette),
            action,
            hovered,
            hits,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn styled_button(
        &mut self,
        x: u16,
        y: u16,
        label: &str,
        base: Style,
        action: Action,
        hovered: bool,
        hits: &mut Vec<HitArea>,
    ) -> u16 {
        let style = if hovered {
            base.add_modifier(Modifier::REVERSED)
        } else {
            base
        };
        let width = label.chars().count() as u16;
        self.put(x, y, label, style);
        let visible = self.area.right().saturating_sub(x).min(width);
        if visible > 0 && y >= self.area.top() && y < self.area.bottom() {
            hits.push(HitArea {
                rect: Rect::new(x, y, visible, 1),
                action,
            });
        }
        width
    }
}

pub(super) fn text(palette: Palette) -> Style {
    Style::new().fg(palette.ink).bg(palette.pasture)
}

pub(super) fn muted(palette: Palette) -> Style {
    Style::new().fg(palette.muted).bg(palette.pasture)
}

pub(super) fn accent(palette: Palette) -> Style {
    Style::new().fg(palette.mint).bg(palette.pasture)
}

pub(super) fn warn(palette: Palette) -> Style {
    Style::new().fg(palette.honey).bg(palette.pasture)
}

pub(super) fn panel_ink(palette: Palette) -> Style {
    Style::new().fg(palette.ink).bg(palette.panel)
}

pub(super) fn panel_muted(palette: Palette) -> Style {
    Style::new().fg(palette.muted).bg(palette.panel)
}

pub(super) fn panel_accent(palette: Palette) -> Style {
    Style::new().fg(palette.mint).bg(palette.panel)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::theme::{ColorLevel, Palette};

    #[test]
    fn control_and_format_characters_never_reach_the_buffer() {
        let area = Rect::new(0, 0, 20, 1);
        let mut buffer = Buffer::empty(area);
        let mut canvas = Canvas {
            buf: &mut buffer,
            area,
            palette: Palette::new(ColorLevel::NoColor),
            unicode: true,
        };
        canvas.put(0, 0, "a\u{1b}[2Jb\u{200b}c", Style::default());
        let line: String = (0..area.width)
            .map(|x| buffer[(x, 0)].symbol().to_owned())
            .collect();
        assert!(line.starts_with("a[2Jbc"), "{line:?}");
        assert!(!line.contains('\u{1b}'));
        assert!(!line.contains('\u{200b}'));
    }
}
