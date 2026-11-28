//! Drawing of the integrations overlay: the list, the detail and the confirmation.
//!
//! Every row is a hit area with the same `OverlayEntry` index the keyboard uses,
//! so mouse and keyboard reach the same entries. Text is lowercase and every
//! state carries its badge text; color is never the only signal.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use super::App;
use super::input::{HitArea, HitLayer, HitTarget};
use super::integration_screen::{Pending, Row, View};
use super::theme::Palette;
use crate::integrations::{Action, Report, State};

pub(super) fn draw(app: &mut App, area: Rect, buf: &mut Buffer, hits: &mut Vec<HitArea>) {
    if area.is_empty() {
        return;
    }
    let palette = app.palette;
    let unicode = app.options.unicode;
    let reports = app.integrations.reports.clone();
    let view = app.integrations.view();
    let pending = app.integrations.pending();
    let message = app.integrations.message().map(str::to_owned);
    let rows = match view {
        View::Detail(index) => app.integrations.rows(index),
        View::List => Vec::new(),
    };
    let count = match (pending, view) {
        (Some(_), _) => 2,
        (None, View::List) => reports.len(),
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
        (Some(pending), _) => canvas.confirm(body, &reports, pending),
        (None, View::List) => canvas.list(body, &reports),
        (None, View::Detail(index)) => canvas.detail(body, &reports, index, &rows),
    }
    if let Some(message) = message {
        canvas.text(
            Rect::new(area.x, message_y, area.width, 1),
            &clip(&message, area.width as usize),
            palette.muted(),
        );
    }
    let footer = match (pending.is_some(), view, unicode) {
        (true, _, true) => "enter run · esc cancel",
        (true, _, false) => "enter run - esc cancel",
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

    fn list(&mut self, body: Rect, reports: &[Report]) {
        let header = format!(
            "owner grants {} tokens stay in each cli",
            if self.unicode { "·" } else { "-" }
        );
        self.text(
            Rect::new(body.x, body.y, body.width, 1),
            &clip(&header, body.width as usize),
            self.palette.muted(),
        );
        for (index, report) in reports.iter().enumerate() {
            let y = body.y + 2 + index as u16;
            if y >= body.bottom() {
                break;
            }
            let rect = Rect::new(body.x, y, body.width, 1);
            let selected = index == self.selected;
            let marker = self.marker(selected);
            let base = self.row_style(selected, self.palette.panel());
            let badge = Style::new()
                .fg(badge_color(self.palette, report.state))
                .add_modifier(badge_modifier(report.state));
            let line = Line::from(vec![
                Span::styled(format!(" {marker} {:<12} ", report.name), base),
                Span::styled(
                    format!("{:<15}", report.state.label()),
                    self.row_style(selected, badge),
                ),
                Span::styled(
                    clip(&report.summary, body.width.saturating_sub(34) as usize),
                    self.row_style(selected, self.palette.muted()),
                ),
            ]);
            Paragraph::new(line)
                .style(self.row_style(selected, self.palette.panel()))
                .render(rect, self.buf);
            self.entry(rect, index);
        }
    }

    fn detail(&mut self, body: Rect, reports: &[Report], index: usize, rows: &[Row]) {
        let Some(report) = reports.get(index) else {
            return;
        };
        let badge = Style::new()
            .fg(badge_color(self.palette, report.state))
            .add_modifier(badge_modifier(report.state));
        self.text_line(
            Rect::new(body.x, body.y, body.width, 1),
            Line::from(vec![
                Span::styled(format!("{} ", report.name), self.palette.panel()),
                Span::styled(report.state.label().to_owned(), badge),
            ]),
        );
        self.text(
            Rect::new(body.x, body.y + 1, body.width, 1),
            &clip(&report.summary, body.width as usize),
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

    fn confirm(&mut self, body: Rect, reports: &[Report], pending: Pending) {
        let Some(report) = reports.get(pending.index) else {
            return;
        };
        let (question, detail) = match pending.action {
            Action::Install => (
                "install",
                report
                    .install
                    .as_ref()
                    .map(|command| command.display())
                    .unwrap_or_default(),
            ),
            Action::Reauthenticate => (
                "reauthenticate",
                report
                    .login
                    .as_ref()
                    .map(|command| command.display())
                    .unwrap_or_default(),
            ),
            _ => (
                "activate",
                format!(
                    "grant {} to sheeps; each use still passes the gates",
                    report.name
                ),
            ),
        };
        self.text(
            Rect::new(body.x, body.y, body.width, 1),
            &clip(
                &format!("confirm: {question} {}", report.name),
                body.width as usize,
            ),
            Style::new()
                .fg(self.palette.honey)
                .add_modifier(Modifier::BOLD),
        );
        self.text(
            Rect::new(body.x, body.y + 1, body.width, 1),
            &clip(&format!("  $ {detail}"), body.width as usize),
            self.palette.panel(),
        );
        let note = match pending.action {
            Action::Activate => "activation only records your permission; nothing runs now",
            _ => "runs in this terminal; every prompt, password and login is yours",
        };
        self.text(
            Rect::new(body.x, body.y + 2, body.width, 1),
            &clip(note, body.width as usize),
            self.palette.muted(),
        );
        for (index, label) in [(0, "run"), (1, "cancel")] {
            let y = body.y + 4 + index as u16;
            if y >= body.bottom() {
                break;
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
