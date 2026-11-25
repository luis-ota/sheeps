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
        for (index, ch) in text.chars().enumerate() {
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
        let accent = accent(self.palette);
        let style = if hovered {
            accent.add_modifier(Modifier::REVERSED)
        } else {
            accent
        };
        let width = label.chars().count() as u16;
        self.put(x, y, label, style);
        hits.push(HitArea {
            rect: Rect::new(x, y, width, 1),
            action,
        });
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
