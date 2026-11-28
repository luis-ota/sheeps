//! Drawing of the integrations overlay: the list, the detail and the confirmation.
//!
//! Every row is a hit area with the same `OverlayEntry` index the keyboard uses,
//! so mouse and keyboard reach the same entries. Text is lowercase and every
//! state carries its badge text; color is never the only signal. The confirmation
//! buttons sit on the last two rows of the body, away from the rows of the
//! screen underneath, and the run button is never the first focus.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use super::App;
use super::input::{HitArea, HitLayer, HitTarget};
use super::integration_screen::{Pending, Row, Slot, View};
use super::theme::Palette;
use crate::integrations::{Action, Report, State};

pub(super) fn draw(app: &mut App, area: Rect, buf: &mut Buffer, hits: &mut Vec<HitArea>) {
    if area.is_empty() {
        return;
    }
    let palette = app.palette;
    let unicode = app.options.unicode;
    let slots = app.integrations.slots().to_vec();
    let view = app.integrations.view();
    let pending = app.integrations.pending();
    let message = app.integrations.message().map(crate::sanitize::text);
    let rows = match view {
        View::Detail(index) => app.integrations.rows(index),
        View::List => Vec::new(),
    };
    let count = match (pending, view) {
        (Some(_), _) => 2,
        (None, View::List) => slots.len(),
        (None, View::Detail(_)) => rows.len(),
    };
    app.overlay_entries = count;
    app.overlay_selected = app.overlay_selected.min(count.saturating_sub(1));
    let selected = app.overlay_selected;

    let footer_y = area.bottom().saturating_sub(1);
    let message_y = footer_y.saturating_sub(1);
    let body = Rect::new(area.x, area.y, area.width, message_y.saturating_sub(area.y));
    let mut canvas = Canvas {
        palette,
        unicode,
        selected,
        buf,
        hits,
        targets: &mut app.overlay_hit_targets,
    };
    match (pending, view) {
        (Some(pending), _) => canvas.confirm(body, &slots, pending),
        (None, View::List) => canvas.list(body, &slots),
        (None, View::Detail(index)) => canvas.detail(body, &slots, index, &rows),
    }
    if let Some(message) = message {
        canvas.text(
            Rect::new(area.x, message_y, area.width, 1),
            &clip(&message, area.width as usize),
            palette.muted(),
        );
    }
    let footer = match (pending.is_some(), view, unicode) {
        // Focus starts on cancel, so the hint never promises that enter runs.
        (true, _, true) => "y run · enter on the focused row · esc cancel",
        (true, _, false) => "y run - enter on the focused row - esc cancel",
        (false, View::List, true) => "↑↓ move · enter open · r refresh · esc close",
        (false, View::List, false) => "^/v move - enter open - r refresh - esc close",
        (false, View::Detail(_), true) => "↑↓ move · enter run · esc back",
        (false, View::Detail(_), false) => "^/v move - enter run - esc back",
    };
    canvas.text(
        Rect::new(area.x, footer_y, area.width, 1),
        &clip(footer, area.width as usize),
        palette.muted(),
    );
}

/// Shared drawing state for one frame of the overlay.
struct Canvas<'a> {
    palette: Palette,
    unicode: bool,
    selected: usize,
    buf: &'a mut Buffer,
    hits: &'a mut Vec<HitArea>,
    targets: &'a mut Vec<HitTarget>,
}

impl Canvas<'_> {
    fn text(&mut self, rect: Rect, text: &str, style: Style) {
        Paragraph::new(Line::from(Span::styled(text.to_owned(), style))).render(rect, self.buf);
    }

    /// Registers a clickable row. The index is the keyboard index.
    fn entry(&mut self, rect: Rect, index: usize) {
        let target = HitTarget::OverlayEntry { index };
        self.hits.push(HitArea {
            rect,
            target: target.clone(),
            layer: HitLayer::Overlay,
        });
        self.targets.push(target);
    }

    fn marker(&self, selected: bool) -> &'static str {
        match (selected, self.unicode) {
            (true, true) => "›",
            (true, false) => ">",
            (false, _) => " ",
        }
    }

    fn row_style(&self, selected: bool, base: Style) -> Style {
        if selected {
            base.bg(self.palette.selection)
        } else {
            base
        }
    }

    fn list(&mut self, body: Rect, slots: &[Slot]) {
        let header = format!(
            "owner grants {} tokens stay in each cli",
            if self.unicode { "·" } else { "-" }
        );
        self.text(
            Rect::new(body.x, body.y, body.width, 1),
            &clip(&header, body.width as usize),
            self.palette.muted(),
        );
        for (index, slot) in slots.iter().enumerate() {
            let y = body.y + 2 + index as u16;
            if y >= body.bottom() {
                break;
            }
            let rect = Rect::new(body.x, y, body.width, 1);
            let selected = index == self.selected;
            let marker = self.marker(selected);
            let base = self.row_style(selected, self.palette.panel());
            let (label, summary, color, modifier) = match &slot.report {
                Some(report) => (
                    report.state.label(),
                    report.summary.clone(),
                    badge_color(self.palette, report.state),
                    badge_modifier(report.state),
                ),
                None => (
                    "checking...",
                    String::new(),
                    self.palette.muted,
                    Modifier::empty(),
                ),
            };
            let badge = Style::new().fg(color).add_modifier(modifier);
            let line = Line::from(vec![
                Span::styled(format!(" {marker} {:<12} ", slot.name), base),
                Span::styled(format!("{label:<15}"), self.row_style(selected, badge)),
                Span::styled(
                    clip(&summary, body.width.saturating_sub(34) as usize),
                    self.row_style(selected, self.palette.muted()),
                ),
            ]);
            Paragraph::new(line)
                .style(self.row_style(selected, self.palette.panel()))
                .render(rect, self.buf);
            self.entry(rect, index);
        }
    }

    fn detail(&mut self, body: Rect, slots: &[Slot], index: usize, rows: &[Row]) {
        let Some(slot) = slots.get(index) else {
            return;
        };
        let (label, color, modifier, summary) = match &slot.report {
            Some(report) => (
                report.state.label(),
                badge_color(self.palette, report.state),
                badge_modifier(report.state),
                report.summary.clone(),
            ),
            None => (
                "checking...",
                self.palette.muted,
                Modifier::empty(),
                String::new(),
            ),
        };
        self.text_line(
            Rect::new(body.x, body.y, body.width, 1),
            Line::from(vec![
                Span::styled(format!("{} ", slot.name), self.palette.panel()),
                Span::styled(
                    label.to_owned(),
                    Style::new().fg(color).add_modifier(modifier),
                ),
            ]),
        );
        self.text(
            Rect::new(body.x, body.y + 1, body.width, 1),
            &clip(&summary, body.width as usize),
            self.palette.muted(),
        );
        let rows_top = body.y + 3;
        for (row_index, row) in rows.iter().enumerate() {
            let y = rows_top + row_index as u16;
            if y >= body.bottom() {
                break;
            }
            let rect = Rect::new(body.x, y, body.width, 1);
            let selected = row_index == self.selected;
            let text = format!(" {} {}", self.marker(selected), row.label());
            let style = self.row_style(selected, self.palette.panel());
            self.text(rect, &clip(&text, body.width as usize), style);
            self.entry(rect, row_index);
        }
        let details_top = rows_top + rows.len() as u16 + 1;
        if let Some(report) = &slot.report {
            for (offset, line) in report.details.iter().enumerate() {
                let y = details_top + offset as u16;
                if y >= body.bottom() {
                    break;
                }
                self.text(
                    Rect::new(body.x, y, body.width, 1),
                    &clip(line, body.width as usize),
                    self.palette.muted(),
                );
            }
        }
    }

    fn confirm(&mut self, body: Rect, slots: &[Slot], pending: Pending) {
        let Some(slot) = slots.get(pending.index) else {
            return;
        };
        let report: Option<&Report> = slot.report.as_ref();
        let (question, detail) = match pending.action {
            Action::Install => (
                "install",
                report
                    .and_then(|report| report.install.as_ref())
                    .map(|command| command.display())
                    .unwrap_or_default(),
            ),
            Action::Reauthenticate => (
                "reauthenticate",
                report
                    .and_then(|report| report.login.as_ref())
                    .map(|command| command.display())
                    .unwrap_or_default(),
            ),
            _ => (
                "activate",
                format!(
                    "grant {} to sheeps; each use still passes the gates",
                    slot.name
                ),
            ),
        };
        self.text(
            Rect::new(body.x, body.y, body.width, 1),
            &clip(
                &format!("confirm: {question} {}", slot.name),
                body.width as usize,
            ),
            Style::new()
                .fg(self.palette.honey)
                .add_modifier(Modifier::BOLD),
        );
        // The exact command wraps over rows. Past four rows the last row ends
        // with `...`, so the cut is visible and never silent.
        let command_lines = wrap(
            &crate::sanitize::text(&format!("  $ {detail}")),
            body.width as usize,
            4,
        );
        for (offset, line) in command_lines.iter().enumerate() {
            self.text(
                Rect::new(body.x, body.y + 1 + offset as u16, body.width, 1),
                line,
                self.palette.panel(),
            );
        }
        let note = match pending.action {
            Action::Activate => "activation only records your permission; nothing runs now",
            _ => "runs in this terminal; every prompt, password and login is yours",
        };
        self.text(
            Rect::new(
                body.x,
                body.y + 1 + command_lines.len() as u16,
                body.width,
                1,
            ),
            &clip(note, body.width as usize),
            self.palette.muted(),
        );
        // Run sits above cancel, on the last rows of the body. Entry 0 is run and
        // entry 1 is cancel; the default focus is cancel (set by the app).
        let bottom = body.bottom();
        let rows = [
            (0usize, "run", bottom.saturating_sub(2)),
            (1, "cancel", bottom.saturating_sub(1)),
        ];
        for (index, label, y) in rows {
            if y < body.y + 3 {
                continue;
            }
            let rect = Rect::new(body.x, y, body.width, 1);
            let selected = index == self.selected;
            let text = format!(" {} {label}", self.marker(selected));
            let style = self.row_style(selected, self.palette.panel());
            self.text(rect, &text, style);
            self.entry(rect, index);
        }
    }

    fn text_line(&mut self, rect: Rect, line: Line<'_>) {
        Paragraph::new(line).render(rect, self.buf);
    }
}

fn badge_color(palette: Palette, state: State) -> Color {
    match state {
        State::Active => palette.mint,
        State::Inactive => palette.lavender,
        State::NeedsAuth => palette.honey,
        State::Error => palette.coral,
        State::NotInstalled => palette.muted,
    }
}

/// Bold on the states that need the owner, so NO_COLOR keeps the emphasis.
fn badge_modifier(state: State) -> Modifier {
    match state {
        State::Active | State::NeedsAuth | State::Error => Modifier::BOLD,
        State::Inactive | State::NotInstalled => Modifier::empty(),
    }
}

/// Splits `text` into rows of `width` characters, at most `max_lines` of them.
/// When the text does not fit, the last row ends with `...`, so the cut is
/// visible rather than silent.
fn wrap(text: &str, width: usize, max_lines: usize) -> Vec<String> {
    let width = width.max(1);
    let chars: Vec<char> = text.chars().collect();
    let mut lines: Vec<String> = chars
        .chunks(width)
        .map(|chunk| chunk.iter().collect())
        .collect();
    if lines.len() > max_lines {
        lines.truncate(max_lines);
        if let Some(last) = lines.last_mut() {
            *last = clip(&format!("{last}..."), width);
        }
    }
    lines
}

/// Clips to `width` characters, with `...` when it had to cut.
fn clip(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.to_owned();
    }
    if width <= 3 {
        return text.chars().take(width).collect();
    }
    let mut clipped: String = text.chars().take(width - 3).collect();
    clipped.push_str("...");
    clipped
}
