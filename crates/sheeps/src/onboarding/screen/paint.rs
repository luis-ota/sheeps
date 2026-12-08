//! Buffer canvas, box primitives and semantic text styles for the onboarding screen.

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};

use super::model::{Action, HitArea};
use crate::tui::theme::{ColorLevel, Palette};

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
        '▸' | '›' => '>',
        '◂' => '<',
        '…' => '.',
        '┌' | '┐' | '└' | '┘' | '╭' | '╮' | '╰' | '╯' => '+',
        '─' | '━' | '╌' => '-',
        '│' | '┃' | '▎' => '|',
        '●' | '◉' | '◆' | '★' | '✦' | '✧' => '*',
        '○' => 'o',
        '✓' => 'v',
        '↑' => '^',
        '↓' => 'v',
        '█' | '▓' | '▒' => '#',
        '░' => '-',
        '⠋' | '⠙' | '⠹' | '⠸' | '⠼' | '⠴' | '⠦' | '⠧' | '⠇' | '⠏' => '*',
        _ if !ch.is_ascii() => ' ',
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
                    cell.reset();
                    cell.set_symbol(" ");
                    cell.set_style(style);
                }
            }
        }
    }

    pub(super) fn hline(&mut self, x: u16, y: u16, width: u16, style: Style) {
        if y < self.area.top() || y >= self.area.bottom() || width == 0 {
            return;
        }
        let glyph = if self.unicode { "─" } else { "-" };
        let end = x.saturating_add(width).min(self.area.right());
        for col in x..end {
            if let Some(cell) = self.buf.cell_mut(Position::new(col, y)) {
                cell.set_symbol(glyph);
                cell.set_style(style);
            }
        }
    }

    /// Draws a rounded card frame filled with `fill_style`, an optional title on
    /// the top-left border, and an optional badge on the top-right border.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn rounded_box(
        &mut self,
        rect: Rect,
        title: Option<&str>,
        right_badge: Option<&str>,
        border_style: Style,
        title_style: Style,
        fill_style: Style,
    ) {
        if rect.width < 2 || rect.height < 2 {
            return;
        }
        let clipped = rect.intersection(self.area);
        if clipped.width < 2 || clipped.height < 2 {
            return;
        }
        self.fill_rect(clipped, fill_style);
        let right = clipped.right().saturating_sub(1);
        let bottom = clipped.bottom().saturating_sub(1);

        // Top border
        self.put(clipped.x, clipped.y, "╭", border_style);
        for col in clipped.x.saturating_add(1)..right {
            self.put(col, clipped.y, "─", border_style);
        }
        self.put(right, clipped.y, "╮", border_style);

        if let Some(title) = title
            && !title.is_empty()
            && clipped.width > 4
        {
            let budget = clipped.width.saturating_sub(4) as usize;
            let trimmed: String = title.chars().take(budget).collect();
            let label = format!(" {trimmed} ");
            self.put(clipped.x.saturating_add(1), clipped.y, &label, title_style);
        }

        if let Some(badge) = right_badge
            && !badge.is_empty()
            && clipped.width > 10
        {
            let label = format!(" {badge} ");
            let label_w = label.chars().count() as u16;
            let min_x = clipped
                .x
                .saturating_add(title.map(|t| t.chars().count() as u16 + 4).unwrap_or(2));
            if right > min_x && right.saturating_sub(min_x) >= label_w {
                self.put(
                    right.saturating_sub(label_w),
                    clipped.y,
                    &label,
                    border_style,
                );
            }
        }

        // Side borders
        for row in clipped.y.saturating_add(1)..bottom {
            self.put(clipped.x, row, "│", border_style);
            self.put(right, row, "│", border_style);
        }

        // Bottom border
        self.put(clipped.x, bottom, "╰", border_style);
        for col in clipped.x.saturating_add(1)..right {
            self.put(col, bottom, "─", border_style);
        }
        self.put(right, bottom, "╯", border_style);
    }

    pub(super) fn primary_button(
        &mut self,
        x: u16,
        y: u16,
        label: &str,
        action: Action,
        hovered: bool,
        hits: &mut Vec<HitArea>,
    ) -> u16 {
        let base = pill_primary(self.palette);
        let style = if hovered {
            base.add_modifier(Modifier::UNDERLINED)
        } else {
            base
        };
        let padded = format!(" {label} ");
        let width = padded.chars().count() as u16;
        self.put(x, y, &padded, style);
        let visible = self.area.right().saturating_sub(x).min(width);
        if visible > 0 && y >= self.area.top() && y < self.area.bottom() {
            hits.push(HitArea {
                rect: Rect::new(x, y, visible, 1),
                action,
            });
        }
        width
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

    pub(super) fn panel_muted_button(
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
            panel_muted(self.palette),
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

pub(super) fn text_bold(palette: Palette) -> Style {
    Style::new()
        .fg(palette.ink)
        .bg(palette.pasture)
        .add_modifier(Modifier::BOLD)
}

pub(super) fn muted(palette: Palette) -> Style {
    Style::new().fg(palette.muted).bg(palette.pasture)
}

pub(super) fn accent(palette: Palette) -> Style {
    Style::new().fg(palette.mint).bg(palette.pasture)
}

pub(super) fn accent_bold(palette: Palette) -> Style {
    Style::new()
        .fg(palette.mint)
        .bg(palette.pasture)
        .add_modifier(Modifier::BOLD)
}

pub(super) fn warn(palette: Palette) -> Style {
    Style::new().fg(palette.honey).bg(palette.pasture)
}

pub(super) fn warn_bold(palette: Palette) -> Style {
    Style::new()
        .fg(palette.honey)
        .bg(palette.pasture)
        .add_modifier(Modifier::BOLD)
}

pub(super) fn panel_ink(palette: Palette) -> Style {
    Style::new().fg(palette.ink).bg(palette.panel)
}

pub(super) fn panel_bold(palette: Palette) -> Style {
    Style::new()
        .fg(palette.ink)
        .bg(palette.panel)
        .add_modifier(Modifier::BOLD)
}

pub(super) fn panel_muted(palette: Palette) -> Style {
    Style::new().fg(palette.muted).bg(palette.panel)
}

pub(super) fn panel_border(palette: Palette) -> Style {
    Style::new().fg(palette.muted).bg(palette.panel)
}

pub(super) fn panel_accent(palette: Palette) -> Style {
    Style::new().fg(palette.mint).bg(palette.panel)
}

pub(super) fn panel_accent_bold(palette: Palette) -> Style {
    Style::new()
        .fg(palette.mint)
        .bg(palette.panel)
        .add_modifier(Modifier::BOLD)
}

pub(super) fn panel_warn(palette: Palette) -> Style {
    Style::new().fg(palette.honey).bg(palette.panel)
}

pub(super) fn panel_warn_bold(palette: Palette) -> Style {
    Style::new()
        .fg(palette.honey)
        .bg(palette.panel)
        .add_modifier(Modifier::BOLD)
}

pub(super) fn panel_error(palette: Palette) -> Style {
    Style::new().fg(palette.coral).bg(palette.panel)
}

pub(super) fn panel_tag(palette: Palette) -> Style {
    Style::new().fg(palette.lavender).bg(palette.panel)
}

pub(super) fn panel_selection(palette: Palette) -> Style {
    if palette.level() == ColorLevel::NoColor {
        Style::new().add_modifier(Modifier::REVERSED)
    } else {
        Style::new().fg(palette.pasture).bg(palette.mint)
    }
}

pub(super) fn selection_colors(palette: Palette) -> (Color, Color) {
    if palette.level() == ColorLevel::NoColor {
        (Color::Reset, Color::Reset)
    } else {
        (palette.mint, palette.pasture)
    }
}

pub(super) fn pill_primary(palette: Palette) -> Style {
    if palette.level() == ColorLevel::NoColor {
        Style::new().add_modifier(Modifier::REVERSED | Modifier::BOLD)
    } else {
        Style::new()
            .fg(palette.pasture)
            .bg(palette.mint)
            .add_modifier(Modifier::BOLD)
    }
}

pub(super) fn row_selected_bg(palette: Palette) -> Style {
    Style::new().fg(palette.ink).bg(palette.pasture)
}

pub(super) fn row_selected_accent(palette: Palette) -> Style {
    Style::new()
        .fg(palette.mint)
        .bg(palette.pasture)
        .add_modifier(Modifier::BOLD)
}

pub(super) fn row_selected_muted(palette: Palette) -> Style {
    Style::new().fg(palette.muted).bg(palette.pasture)
}

pub(super) fn row_selected_warn(palette: Palette) -> Style {
    Style::new().fg(palette.honey).bg(palette.pasture)
}

pub(super) fn row_selected_tag(palette: Palette) -> Style {
    Style::new().fg(palette.lavender).bg(palette.pasture)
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
