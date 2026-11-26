//! Cards, option rows, the composer and overlays of the onboarding screen.

use ratatui::layout::Rect;
use ratatui::style::Style;

use super::model::{Action, Detail, HitArea, PickerKind, Screen, Stage};
use super::paint::{Canvas, accent, muted, text};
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
    let width = width.max(24);
    let label = format!(" {title} ");
    canvas.fill_rect(Rect::new(x, y, width, 1), Style::new().bg(palette.panel));
    canvas.put(x, y, &format!("┌{label}"), panel_text(palette));
    for column in (x + 1 + label.chars().count() as u16)..x + width - 1 {
        canvas.put(column, y, "─", panel_text(palette));
    }
    canvas.put(x + width - 1, y, "┐", panel_text(palette));
    Rect::new(x, y, width, 1)
}

fn sheet_bottom(canvas: &mut Canvas<'_>, rect: Rect, height: u16) {
    let palette = canvas.palette;
    let y = rect.y + height - 1;
    canvas.put(rect.x, y, "└", panel_text(palette));
    for column in (rect.x + 1)..(rect.right() - 1) {
        canvas.put(column, y, "─", panel_text(palette));
    }
    canvas.put(rect.right() - 1, y, "┘", panel_text(palette));
}

fn panel_text(palette: Palette) -> Style {
    Style::new().fg(palette.muted).bg(palette.panel)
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
    let width = (width as u16).min(72);
    let height = proposal_height(proposal.sheep.len());
    canvas.fill_rect(
        Rect::new(x, y, width, height),
        Style::new().bg(palette.panel),
    );
    let top = sheet(canvas, x, y, width, "suggestion");
    let mut row = y + 1;
    canvas.put(
        x + 2,
        row,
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
    canvas.put(
        x + 2,
        row,
        &format!("channels   {channels}"),
        panel_text(palette),
    );
    row += 1;
    for (index, sheep) in proposal.sheep.iter().enumerate() {
        let line = format!(
            "  {:<9} {:<12} {:<5} #{}",
            sheep.name, sheep.template, sheep.fence, sheep.channel
        );
        let hovered = screen.hover == Some(Action::SheepLine(index));
        canvas.put(
            x + 2,
            row,
            &line,
            if hovered {
                Style::new().fg(palette.mint).bg(palette.panel)
            } else {
                panel_text(palette)
            },
        );
        hits.push(HitArea {
            rect: Rect::new(x + 2, row, width.saturating_sub(4), 1),
            action: Action::SheepLine(index),
        });
        row += 1;
    }
    row += 1;
    let mut column = x + 2;
    for (label, action) in [
        ("[a] create", Action::ProposalCreate),
        ("[e] adjust", Action::ProposalAdjust),
        ("[d] start over", Action::ProposalRestart),
        ("enter details", Action::ProposalDetails),
    ] {
        let hovered = screen.hover.as_ref() == Some(&action);
        column += canvas.button(column, row, label, action, hovered, hits);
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
    let width = (width as u16).min(72);
    let height = CONFIRM_CARD_HEIGHT;
    canvas.fill_rect(
        Rect::new(x, y, width, height),
        Style::new().bg(palette.panel),
    );
    let top = sheet(canvas, x, y, width, "create");
    let mut row = y + 1;
    canvas.put(
        x + 2,
        row,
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
    canvas.put(
        x + 2,
        row,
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
    canvas.put(x + 2, row, &sheep, panel_text(palette));
    row += 1;
    canvas.put(
        x + 2,
        row,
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
    canvas.put(
        x + 2,
        row,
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
    canvas.put(x + 2, row, &format!("models {models}"), panel_text(palette));
    row += 1;
    let mut column = x + 2;
    for (label, action) in [
        ("[a] create", Action::ConfirmCreate),
        ("[d] deny", Action::ConfirmDeny),
    ] {
        column += canvas.button(column, row, label, action, false, hits);
        column += 2;
    }
    canvas.put(column, row, "enter details", panel_text(palette));
    hits.push(HitArea {
        rect: Rect::new(column, row, "enter details".chars().count() as u16, 1),
        action: Action::ConfirmDetails,
    });
    sheet_bottom(canvas, top, height);
    top.y + height
}

pub(super) fn bots_options(canvas: &mut Canvas<'_>, x: u16, y: u16, hits: &mut Vec<HitArea>) {
    let palette = canvas.palette;
    let no = "[enter] no";
    let yes = "y yes, only inside a channel, at most 2 hops";
    canvas.put(x + 2, y, no, accent(palette));
    hits.push(HitArea {
        rect: Rect::new(x + 2, y, no.chars().count() as u16, 1),
        action: Action::BotsNo,
    });
    let offset = x + 2 + no.chars().count() as u16 + 2;
    canvas.put(offset, y, "·", muted(palette));
    canvas.put(offset + 2, y, yes, muted(palette));
    hits.push(HitArea {
        rect: Rect::new(offset + 2, y, yes.chars().count() as u16, 1),
        action: Action::BotsYes,
    });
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
    for (index, option) in options.iter().take(6).enumerate() {
        let selected = index == screen.sheep_focus;
        let marker = if selected { "▸ " } else { "  " };
        let style = if selected {
            accent(palette)
        } else {
            text(palette)
        };
        canvas.put(x + 2, y + index as u16, marker, accent(palette));
        canvas.put(x + 4, y + index as u16, option, style);
        hits.push(HitArea {
            rect: Rect::new(x + 2, y + index as u16, width.saturating_sub(4) as u16, 1),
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
    let empty = screen.input.is_empty();
    let value = if empty {
        "_".to_owned()
    } else {
        let chars = screen.input.text.chars().count();
        if chars > available {
            let skip = chars - available;
            screen.input.text.chars().skip(skip).collect()
        } else {
            screen.input.text.clone()
        }
    };
    canvas.put(
        x + prefix.len() as u16,
        y,
        &value,
        if empty { muted(palette) } else { text(palette) },
    );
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
    let width = canvas.area.width.saturating_sub(8).clamp(40, 76);
    let lines = detail
        .lines
        .iter()
        .flat_map(|line| wrap(line, width.saturating_sub(6) as usize))
        .collect::<Vec<_>>();
    let height = (lines.len() as u16 + 5).min(canvas.area.height.saturating_sub(4));
    let x = canvas.area.x + (canvas.area.width.saturating_sub(width)) / 2;
    let y = canvas.area.y + (canvas.area.height.saturating_sub(height)) / 2;
    let rect = Rect::new(x, y, width, height);
    canvas.fill_rect(rect, Style::new().fg(palette.ink).bg(palette.panel));
    let top = sheet(canvas, x, y, width, &detail.title);
    for (index, line) in lines
        .iter()
        .take(height.saturating_sub(4) as usize)
        .enumerate()
    {
        canvas.put(x + 3, y + 1 + index as u16, line, panel_text(palette));
    }
    canvas.put(x + 3, top.y + height - 2, "esc close", accent(palette));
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
    let width = 46.min(canvas.area.width.saturating_sub(6)).max(28);
    let rows = options.len().min(8);
    let height = rows as u16 + 5;
    let x = canvas.area.x + (canvas.area.width.saturating_sub(width)) / 2;
    let y = canvas.area.y + (canvas.area.height.saturating_sub(height)) / 2;
    let rect = Rect::new(x, y, width, height);
    canvas.fill_rect(rect, Style::new().fg(palette.ink).bg(palette.panel));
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
    canvas.put(
        x + 2,
        y + 1,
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
    for (index, option) in options.iter().enumerate().skip(scroll).take(8) {
        let selected_row = index == selected;
        let marker = if selected_row { "▸ " } else { "  " };
        let style = if selected_row {
            accent(palette)
        } else {
            panel_text(palette)
        };
        canvas.put(
            x + 2,
            y + 2 + (index - scroll) as u16,
            marker,
            accent(palette),
        );
        canvas.put(
            x + 4,
            y + 2 + (index - scroll) as u16,
            &option.label(),
            style,
        );
        hits.push(HitArea {
            rect: Rect::new(
                x + 2,
                y + 2 + (index - scroll) as u16,
                width.saturating_sub(4),
                1,
            ),
            action: Action::PickerRow(index),
        });
    }
    if options.is_empty() {
        canvas.put(x + 3, y + 2, "no option matches", muted(palette));
    }
    let close_y = y + height - 2;
    canvas.put(x + 2, close_y, "esc close", accent(palette));
    hits.push(HitArea {
        rect: Rect::new(x + 2, close_y, 9, 1),
        action: Action::PickerClose,
    });
    sheet_bottom(canvas, top, height);
}
