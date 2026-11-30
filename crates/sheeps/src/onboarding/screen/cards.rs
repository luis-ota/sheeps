//! Cards, option rows, the composer and overlays of the onboarding screen.

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};

use super::model::{Action, Detail, HitArea, PickerKind, Screen, Stage};
use super::paint::{Canvas, accent, muted, panel_accent, panel_ink, panel_muted, text};
use super::view::wrap;
use crate::tui::theme::Palette;

/// Height of the confirmation card, used by the card itself and by the layout.
pub(super) const CONFIRM_CARD_HEIGHT: u16 = 9;

/// Height of the suggestion card for a given number of sheep.
pub(super) fn proposal_height(sheep: usize) -> u16 {
    (sheep + 6) as u16
}

/// The single source of truth for the vertical footprint of the interaction
/// block: the card, the option rows and the composer. The renderer decides
/// where the timeline ends from these numbers, and the cards draw themselves
/// with the same ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct CardMetrics {
    pub card: u16,
    pub options: u16,
    pub composer: u16,
}

impl CardMetrics {
    pub(super) fn for_screen(screen: &Screen) -> Self {
        let card = match screen.stage {
            Stage::Proposal => proposal_height(
                screen
                    .proposal()
                    .map(|proposal| proposal.sheep.len())
                    .unwrap_or(0),
            ),
            Stage::Confirming | Stage::Creating => CONFIRM_CARD_HEIGHT,
            _ => 0,
        };
        let options = match screen.stage {
            Stage::BotsTalk => 1,
            Stage::SheepBrain | Stage::SheepModel | Stage::SheepChannel => {
                (screen.sheep_options().len().min(6) + 1) as u16
            }
            _ => 0,
        };
        let composer = if screen.stage.has_composer() { 1 } else { 0 };
        Self {
            card,
            options,
            composer,
        }
    }

    pub(super) fn total(self) -> u16 {
        self.card + self.options + self.composer
    }
}

fn sheet(canvas: &mut Canvas<'_>, x: u16, y: u16, width: u16, title: &str) -> Rect {
    let palette = canvas.palette;
    let max_width = canvas.area.right().saturating_sub(x);
    let width = width.min(max_width);
    if width < 4 {
        return Rect::new(x, y, width, 1);
    }
    let title_budget = width.saturating_sub(4) as usize;
    let clipped_title: String = title.chars().take(title_budget).collect();
    let label = format!(" {clipped_title} ");
    canvas.fill_rect(Rect::new(x, y, width, 1), Style::new().bg(palette.panel));
    canvas.put(x, y, &format!("┌{label}"), panel_text(palette));
    let fill_start = x.saturating_add(1 + label.chars().count() as u16);
    let right_corner = x.saturating_add(width - 1);
    for column in fill_start..right_corner {
        canvas.put(column, y, "─", panel_text(palette));
    }
    canvas.put(right_corner, y, "┐", panel_text(palette));
    Rect::new(x, y, width, 1)
}

fn sheet_bottom(canvas: &mut Canvas<'_>, rect: Rect, height: u16) {
    if rect.width < 2 || height < 2 {
        return;
    }
    let palette = canvas.palette;
    let right_corner = rect.right().saturating_sub(1);
    for row in rect.y.saturating_add(1)..rect.y.saturating_add(height - 1) {
        canvas.put(rect.x, row, "│", panel_text(palette));
        canvas.put(right_corner, row, "│", panel_text(palette));
    }
    let y = rect.y.saturating_add(height - 1);
    canvas.put(rect.x, y, "└", panel_text(palette));
    for column in rect.x.saturating_add(1)..right_corner {
        canvas.put(column, y, "─", panel_text(palette));
    }
    canvas.put(right_corner, y, "┘", panel_text(palette));
}

fn panel_text(palette: Palette) -> Style {
    panel_muted(palette)
}

fn card_width(canvas: &Canvas<'_>, x: u16, requested: usize) -> u16 {
    let max_available = canvas.area.right().saturating_sub(x.saturating_add(2));
    let cap = (requested as u16).min(72).min(max_available);
    cap.max(24.min(max_available))
}

pub(super) fn proposal_card(
    canvas: &mut Canvas<'_>,
    proposal: &sheeps_core::proposal::SetupProposal,
    x: u16,
    y: u16,
    width: usize,
    screen: &Screen,
    hits: &mut Vec<HitArea>,
) -> u16 {
    let palette = canvas.palette;
    let width = card_width(canvas, x, width);
    let inner = width.saturating_sub(4);
    let height = proposal_height(proposal.sheep.len());
    canvas.fill_rect(
        Rect::new(x, y, width, height),
        Style::new().bg(palette.panel),
    );
    let top = sheet(canvas, x, y, width, "suggestion");
    let mut row = y + 1;
    canvas.put_clipped(
        x + 2,
        row,
        inner,
        &format!("workspace  {}", proposal.workspace),
        panel_text(palette),
    );
    row += 1;
    let channels = proposal
        .channels
        .iter()
        .map(|channel| format!("#{channel}"))
        .collect::<Vec<_>>()
        .join("   ");
    canvas.put_clipped(
        x + 2,
        row,
        inner,
        &format!("channels   {channels}"),
        panel_text(palette),
    );
    row += 1;
    for (index, sheep) in proposal.sheep.iter().enumerate() {
        let focused = index == screen.sheep_question;
        let hovered = screen.hover == Some(Action::SheepLine(index));
        let marker = if focused { "▸ " } else { "  " };
        let line = format!(
            "{marker}{:<9} {:<12} {:<5} #{}",
            sheep.name, sheep.template, sheep.fence, sheep.channel
        );
        canvas.put_clipped(
            x + 2,
            row,
            inner,
            &line,
            if hovered || focused {
                panel_accent(palette)
            } else {
                panel_text(palette)
            },
        );
        hits.push(HitArea {
            rect: Rect::new(x + 2, row, inner, 1),
            action: Action::SheepLine(index),
        });
        row += 1;
    }
    row += 1;
    let mut column = x + 2;
    let right_limit = x.saturating_add(width).saturating_sub(2);
    for (label, action) in [
        ("[a] create", Action::ProposalCreate),
        ("[e] adjust", Action::ProposalAdjust),
        ("[d] start over", Action::ProposalRestart),
        ("enter details", Action::ProposalDetails),
    ] {
        if column >= right_limit {
            break;
        }
        let hovered = screen.hover.as_ref() == Some(&action);
        column += canvas.panel_button(column, row, label, action, hovered, hits);
        column += 2;
    }
    sheet_bottom(canvas, top, height);
    top.y + height
}

pub(super) fn confirm_card(
    canvas: &mut Canvas<'_>,
    proposal: &sheeps_core::proposal::SetupProposal,
    x: u16,
    y: u16,
    width: usize,
    hits: &mut Vec<HitArea>,
) -> u16 {
    let palette = canvas.palette;
    let width = card_width(canvas, x, width);
    let inner = width.saturating_sub(4);
    let height = CONFIRM_CARD_HEIGHT;
    canvas.fill_rect(
        Rect::new(x, y, width, height),
        Style::new().bg(palette.panel),
    );
    let top = sheet(canvas, x, y, width, "create");
    let mut row = y + 1;
    canvas.put_clipped(
        x + 2,
        row,
        inner,
        &format!("{}   p1 · ~2 min", proposal.confirmation_line()),
        panel_text(palette),
    );
    row += 1;
    let channels = proposal
        .channels
        .iter()
        .map(|channel| format!("#{channel}"))
        .collect::<Vec<_>>()
        .join(" ");
    canvas.put_clipped(
        x + 2,
        row,
        inner,
        &format!("workspace {} · channels {channels}", proposal.workspace),
        panel_text(palette),
    );
    row += 1;
    let sheep = proposal
        .sheep
        .iter()
        .map(|sheep| format!("{} ({})", sheep.name, sheep.fence))
        .collect::<Vec<_>>()
        .join(" · ");
    canvas.put_clipped(x + 2, row, inner, &sheep, panel_text(palette));
    row += 1;
    canvas.put_clipped(
        x + 2,
        row,
        inner,
        &format!(
            "write fence  {} of {} sheep · max {}",
            proposal.write_sheep(),
            proposal.sheep.len(),
            sheeps_core::proposal::MAX_WRITE_SHEEP
        ),
        panel_text(palette),
    );
    row += 1;
    let brains = proposal
        .sheep
        .iter()
        .map(|sheep| sheep.cli.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    canvas.put_clipped(
        x + 2,
        row,
        inner,
        &format!(
            "brains {brains} · bots talk: {}",
            if proposal.bots_talk { "yes" } else { "no" }
        ),
        panel_text(palette),
    );
    row += 1;
    let models = proposal
        .sheep
        .iter()
        .map(|sheep| sheep.model.as_deref().unwrap_or("cli default"))
        .collect::<Vec<_>>()
        .join(", ");
    canvas.put_clipped(
        x + 2,
        row,
        inner,
        &format!("models {models}"),
        panel_text(palette),
    );
    row += 1;
    let mut column = x + 2;
    let right_limit = x.saturating_add(width).saturating_sub(2);
    for (label, action) in [
        ("[a] create", Action::ConfirmCreate),
        ("[d] deny", Action::ConfirmDeny),
    ] {
        if column >= right_limit {
            break;
        }
        column += canvas.panel_button(column, row, label, action, false, hits);
        column += 2;
    }
    if column < right_limit {
        let details = "enter details";
        let max_details = right_limit.saturating_sub(column);
        canvas.put_clipped(column, row, max_details, details, panel_text(palette));
        hits.push(HitArea {
            rect: Rect::new(
                column,
                row,
                (details.chars().count() as u16).min(max_details),
                1,
            ),
            action: Action::ConfirmDetails,
        });
    }
    sheet_bottom(canvas, top, height);
    top.y + height
}

pub(super) fn bots_options(canvas: &mut Canvas<'_>, x: u16, y: u16, hits: &mut Vec<HitArea>) {
    let palette = canvas.palette;
    let right_limit = canvas.area.right().saturating_sub(2);
    let no = "[enter] no";
    let yes = "y yes, only inside a channel, at most 2 hops";
    canvas.put_clipped(
        x + 2,
        y,
        right_limit.saturating_sub(x + 2),
        no,
        accent(palette),
    );
    let no_w = (no.chars().count() as u16).min(right_limit.saturating_sub(x + 2));
    hits.push(HitArea {
        rect: Rect::new(x + 2, y, no_w, 1),
        action: Action::BotsNo,
    });
    let offset = x + 2 + no_w + 2;
    if offset + 2 < right_limit {
        canvas.put(offset, y, "·", muted(palette));
        let yes_max = right_limit.saturating_sub(offset + 2);
        canvas.put_clipped(offset + 2, y, yes_max, yes, muted(palette));
        let yes_w = (yes.chars().count() as u16).min(yes_max);
        hits.push(HitArea {
            rect: Rect::new(offset + 2, y, yes_w, 1),
            action: Action::BotsYes,
        });
    }
}

pub(super) fn sheep_options(
    canvas: &mut Canvas<'_>,
    screen: &Screen,
    x: u16,
    y: u16,
    width: usize,
    hits: &mut Vec<HitArea>,
) {
    let palette = canvas.palette;
    let options = screen.sheep_options();
    let start = screen.sheep_focus.saturating_sub(5);
    let max_label = width.saturating_sub(6) as u16;
    for (row_offset, (index, option)) in options.iter().enumerate().skip(start).take(6).enumerate()
    {
        let row_y = y + row_offset as u16;
        let selected = index == screen.sheep_focus;
        let marker = if selected { "▸ " } else { "  " };
        let style = if selected {
            accent(palette)
        } else {
            text(palette)
        };
        canvas.put(x + 2, row_y, marker, accent(palette));
        canvas.put_clipped(x + 4, row_y, max_label, option, style);
        hits.push(HitArea {
            rect: Rect::new(x + 2, row_y, width.saturating_sub(4) as u16, 1),
            action: Action::SheepRow(index),
        });
    }
}

pub(super) fn composer(
    canvas: &mut Canvas<'_>,
    screen: &Screen,
    x: u16,
    y: u16,
    width: usize,
    hits: &mut Vec<HitArea>,
) {
    let palette = canvas.palette;
    let prefix = "> ";
    canvas.put(x, y, prefix, accent(palette));
    let available = width.saturating_sub(prefix.len()).max(4);
    let field_x = x + prefix.len() as u16;
    if screen.input.text.is_empty() {
        canvas.put(field_x, y, "_", muted(palette));
    } else {
        let chars: Vec<char> = screen
            .input
            .text
            .chars()
            .map(|ch| if ch == '\n' { ' ' } else { ch })
            .collect();
        let cursor = screen.input.cursor_char_index().min(chars.len());
        let window_slots = available.saturating_sub(1).max(1);
        let skip = if cursor >= window_slots {
            cursor + 1 - window_slots
        } else {
            0
        };
        let visible: String = chars.iter().skip(skip).take(available).collect();
        canvas.put(field_x, y, &visible, text(palette));
        let cursor_col = field_x.saturating_add(cursor.saturating_sub(skip) as u16);
        if cursor_col < field_x.saturating_add(available as u16) {
            let under = chars.get(cursor).copied().unwrap_or('_');
            let style = if cursor < chars.len() {
                text(palette).add_modifier(Modifier::REVERSED)
            } else {
                muted(palette)
            };
            canvas.put(cursor_col, y, &under.to_string(), style);
        }
    }
    hits.push(HitArea {
        rect: Rect::new(x, y, width as u16, 1),
        action: Action::Composer,
    });
}

pub(super) fn overlay_detail(
    canvas: &mut Canvas<'_>,
    _screen: &Screen,
    detail: &Detail,
    hits: &mut Vec<HitArea>,
) {
    let palette = canvas.palette;
    let max_width = canvas.area.width.saturating_sub(2);
    let width = canvas
        .area
        .width
        .saturating_sub(8)
        .min(76)
        .max(40.min(max_width))
        .min(max_width);
    if width < 8 || canvas.area.height < 5 {
        return;
    }
    let inner = width.saturating_sub(6);
    let lines = detail
        .lines
        .iter()
        .flat_map(|line| wrap(line, inner.max(8) as usize))
        .collect::<Vec<_>>();
    let max_height = canvas
        .area
        .height
        .saturating_sub(4)
        .max(5)
        .min(canvas.area.height);
    let height = (lines.len() as u16 + 5).min(max_height);
    let x = canvas.area.x + (canvas.area.width.saturating_sub(width)) / 2;
    let y = canvas.area.y + (canvas.area.height.saturating_sub(height)) / 2;
    let rect = Rect::new(x, y, width, height);
    canvas.fill_rect(rect, panel_ink(palette));
    let top = sheet(canvas, x, y, width, &detail.title);
    for (index, line) in lines
        .iter()
        .take(height.saturating_sub(4) as usize)
        .enumerate()
    {
        canvas.put_clipped(
            x + 3,
            y + 1 + index as u16,
            inner,
            line,
            panel_text(palette),
        );
    }
    canvas.put_clipped(
        x + 3,
        top.y.saturating_add(height - 2),
        inner,
        "esc close",
        panel_accent(palette),
    );
    hits.push(HitArea {
        rect,
        action: Action::CloseDetail,
    });
    sheet_bottom(canvas, top, height);
}

pub(super) fn overlay_picker(
    canvas: &mut Canvas<'_>,
    screen: &Screen,
    kind: PickerKind,
    hits: &mut Vec<HitArea>,
) {
    let palette = canvas.palette;
    let options = screen.picker_options();
    let max_width = canvas.area.width.saturating_sub(2);
    let width = 56
        .min(canvas.area.width.saturating_sub(6))
        .max(28.min(max_width))
        .min(max_width);
    if width < 10 || canvas.area.height < 5 {
        return;
    }
    let max_rows = canvas.area.height.saturating_sub(7).max(1) as usize;
    let visible_limit = super::model::PICKER_VISIBLE.min(max_rows);
    let rows = options.len().min(visible_limit);
    let height = (rows.max(1) as u16 + 5).min(canvas.area.height);
    let x = canvas.area.x + (canvas.area.width.saturating_sub(width)) / 2;
    let y = canvas.area.y + (canvas.area.height.saturating_sub(height)) / 2;
    let rect = Rect::new(x, y, width, height);
    canvas.fill_rect(rect, panel_ink(palette));
    let title = match kind {
        PickerKind::Tier(tier) => format!("pick {}", tier.as_str()),
        PickerKind::Fallback => "pick fallback".to_owned(),
        PickerKind::SheepCli(_) => "pick brain cli".to_owned(),
        PickerKind::SheepModel(_) => "pick model".to_owned(),
        PickerKind::SheepChannel(_) => "pick channel".to_owned(),
    };
    let top = sheet(canvas, x, y, width, &title);
    let query = screen
        .picker
        .as_ref()
        .map(|picker| picker.query.clone())
        .unwrap_or_default();
    let inner = width.saturating_sub(4);
    canvas.put_clipped(
        x + 2,
        y + 1,
        inner,
        &format!("search: {query}"),
        panel_text(palette),
    );
    let selected = screen
        .picker
        .as_ref()
        .map(|picker| picker.selected)
        .unwrap_or(0);
    let scroll = screen
        .picker
        .as_ref()
        .map(|picker| picker.scroll)
        .unwrap_or(0);
    let label_max = width.saturating_sub(6);
    for (index, option) in options.iter().enumerate().skip(scroll).take(visible_limit) {
        let row_y = y + 2 + (index - scroll) as u16;
        let selected_row = index == selected;
        let marker = if selected_row { "▸ " } else { "  " };
        let style = if selected_row {
            panel_accent(palette)
        } else {
            panel_text(palette)
        };
        canvas.put(x + 2, row_y, marker, panel_accent(palette));
        canvas.put_clipped(x + 4, row_y, label_max, &option.label(), style);
        hits.push(HitArea {
            rect: Rect::new(x + 2, row_y, inner, 1),
            action: Action::PickerRow(index),
        });
    }
    if options.is_empty() {
        canvas.put_clipped(
            x + 3,
            y + 2,
            inner,
            "no option matches",
            panel_muted(palette),
        );
    }
    let close_y = y.saturating_add(height - 2);
    canvas.put_clipped(x + 2, close_y, inner, "esc close", panel_accent(palette));
    hits.push(HitArea {
        rect: Rect::new(x + 2, close_y, 9.min(inner), 1),
        action: Action::PickerClose,
    });
    sheet_bottom(canvas, top, height);
}
