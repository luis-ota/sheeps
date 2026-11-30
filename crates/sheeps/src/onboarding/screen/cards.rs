//! Cards, option rows, the composer and overlays of the onboarding screen.

use ratatui::layout::Rect;
use ratatui::style::Modifier;

use super::model::{Action, Detail, HitArea, PickerKind, Screen, Stage};
use super::paint::{
    Canvas, accent_bold, muted, panel_accent, panel_accent_bold, panel_bold, panel_border,
    panel_ink, panel_muted, panel_tag, panel_warn, row_selected_accent, row_selected_bg,
    row_selected_muted, row_selected_tag, row_selected_warn, text,
};
use super::view::wrap;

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

fn card_width(canvas: &Canvas<'_>, x: u16, requested: usize) -> u16 {
    let max_available = canvas.area.right().saturating_sub(x.saturating_add(2));
    let cap = (requested as u16).min(88).min(max_available);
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
    let badge = format!("{} sheep", proposal.sheep.len());
    canvas.rounded_box(
        Rect::new(x, y, width, height),
        Some("suggestion"),
        Some(&badge),
        panel_border(palette),
        panel_accent_bold(palette),
        panel_ink(palette),
    );
    let mut row = y + 1;
    canvas.put_clipped(x + 2, row, 10, "workspace", panel_muted(palette));
    canvas.put_clipped(
        x + 13,
        row,
        inner.saturating_sub(11),
        &proposal.workspace,
        panel_bold(palette),
    );
    row += 1;
    let channels = proposal
        .channels
        .iter()
        .map(|channel| format!("#{channel}"))
        .collect::<Vec<_>>()
        .join("  ");
    canvas.put_clipped(x + 2, row, 10, "channels", panel_muted(palette));
    canvas.put_clipped(
        x + 13,
        row,
        inner.saturating_sub(11),
        &channels,
        panel_tag(palette),
    );
    row += 1;
    for (index, sheep) in proposal.sheep.iter().enumerate() {
        let focused = index == screen.sheep_question;
        let hovered = screen.hover == Some(Action::SheepLine(index));
        let active = focused || hovered;
        if active {
            canvas.fill_rect(Rect::new(x + 2, row, inner, 1), row_selected_bg(palette));
            canvas.put(x + 2, row, "▎ ", row_selected_accent(palette));
        } else {
            canvas.put(x + 2, row, "  ", panel_muted(palette));
        }
        let name_style = if active {
            row_selected_accent(palette)
        } else {
            panel_bold(palette)
        };
        let meta_style = if active {
            row_selected_muted(palette)
        } else {
            panel_muted(palette)
        };
        let fence_style = if sheep.fence.to_string().contains("write") {
            if active {
                row_selected_warn(palette)
            } else {
                panel_warn(palette)
            }
        } else if active {
            row_selected_accent(palette)
        } else {
            panel_accent(palette)
        };
        let chan_style = if active {
            row_selected_tag(palette)
        } else {
            panel_tag(palette)
        };
        let right_edge = x + 2 + inner;
        let mut col = x + 4;
        let name_col = format!("{:<9}", sheep.name);
        canvas.put_clipped(
            col,
            row,
            right_edge.saturating_sub(col),
            &name_col,
            name_style,
        );
        col = col.saturating_add(10);
        if col < right_edge {
            let tmpl_col = format!("{:<12}", sheep.template);
            canvas.put_clipped(
                col,
                row,
                right_edge.saturating_sub(col),
                &tmpl_col,
                meta_style,
            );
            col = col.saturating_add(13);
        }
        if col < right_edge {
            let fence_col = format!("[{}]", sheep.fence);
            canvas.put_clipped(
                col,
                row,
                right_edge.saturating_sub(col),
                &fence_col,
                fence_style,
            );
            col = col.saturating_add((fence_col.chars().count() as u16).max(7) + 1);
        }
        if col < right_edge {
            let ch_col = format!("#{}", sheep.channel);
            canvas.put_clipped(
                col,
                row,
                right_edge.saturating_sub(col),
                &ch_col,
                chan_style,
            );
        }
        hits.push(HitArea {
            rect: Rect::new(x + 2, row, inner, 1),
            action: Action::SheepLine(index),
        });
        row += 1;
    }
    row += 1;
    let mut column = x + 2;
    let right_limit = x.saturating_add(width).saturating_sub(2);
    let create_hovered = screen.hover == Some(Action::ProposalCreate);
    if column < right_limit {
        column += canvas.primary_button(
            column,
            row,
            "[a] create",
            Action::ProposalCreate,
            create_hovered,
            hits,
        );
        column += 2;
    }
    for (label, action) in [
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
    y + height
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
    canvas.rounded_box(
        Rect::new(x, y, width, height),
        Some("create"),
        Some("p1 · ~2 min"),
        panel_border(palette),
        panel_accent_bold(palette),
        panel_ink(palette),
    );
    let mut row = y + 1;
    canvas.put_clipped(
        x + 2,
        row,
        inner,
        &proposal.confirmation_line(),
        panel_bold(palette),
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
        panel_tag(palette),
    );
    row += 1;
    let sheep = proposal
        .sheep
        .iter()
        .map(|sheep| format!("{} ({})", sheep.name, sheep.fence))
        .collect::<Vec<_>>()
        .join(" · ");
    canvas.put_clipped(x + 2, row, inner, &sheep, panel_ink(palette));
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
        panel_warn(palette),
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
        panel_muted(palette),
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
        panel_muted(palette),
    );
    row += 1;
    let mut column = x + 2;
    let right_limit = x.saturating_add(width).saturating_sub(2);
    if column < right_limit {
        column += canvas.primary_button(
            column,
            row,
            "[a] create",
            Action::ConfirmCreate,
            false,
            hits,
        );
        column += 2;
    }
    if column < right_limit {
        column += canvas.panel_button(column, row, "[d] deny", Action::ConfirmDeny, false, hits);
        column += 2;
    }
    if column < right_limit {
        let details = "enter details";
        let max_details = right_limit.saturating_sub(column);
        canvas.put_clipped(column, row, max_details, details, panel_muted(palette));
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
    y + height
}

pub(super) fn bots_options(canvas: &mut Canvas<'_>, x: u16, y: u16, hits: &mut Vec<HitArea>) {
    let palette = canvas.palette;
    let right_limit = canvas.area.right().saturating_sub(2);
    let no = "[enter] no";
    let yes = "y yes, only inside a channel, at most 2 hops";
    let mut col = x + 2;
    if col < right_limit {
        col += canvas.primary_button(col, y, no, Action::BotsNo, false, hits);
        col += 2;
    }
    if col + 2 < right_limit {
        canvas.put(col, y, "·", muted(palette));
        let yes_max = right_limit.saturating_sub(col + 2);
        canvas.put_clipped(col + 2, y, yes_max, yes, muted(palette));
        let yes_w = (yes.chars().count() as u16).min(yes_max);
        hits.push(HitArea {
            rect: Rect::new(col + 2, y, yes_w, 1),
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
    let row_w = width.saturating_sub(4) as u16;
    let max_label = width.saturating_sub(6) as u16;
    for (row_offset, (index, option)) in options.iter().enumerate().skip(start).take(6).enumerate()
    {
        let row_y = y + row_offset as u16;
        let selected = index == screen.sheep_focus;
        if selected {
            canvas.fill_rect(Rect::new(x + 2, row_y, row_w, 1), panel_ink(palette));
            canvas.put(x + 2, row_y, "▎ ", panel_accent_bold(palette));
            canvas.put_clipped(x + 4, row_y, max_label, option, panel_accent_bold(palette));
        } else {
            canvas.put(x + 2, row_y, "  ", muted(palette));
            canvas.put_clipped(x + 4, row_y, max_label, option, text(palette));
        }
        hits.push(HitArea {
            rect: Rect::new(x + 2, row_y, row_w, 1),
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
    let bar_w = (width as u16).min(canvas.area.right().saturating_sub(x));
    canvas.fill_rect(Rect::new(x, y, bar_w, 1), panel_ink(palette));
    let prefix = "▎ > ";
    canvas.put(x, y, prefix, panel_accent_bold(palette));
    let prefix_w = prefix.chars().count();
    let available = (bar_w as usize).saturating_sub(prefix_w + 1).max(4);
    let field_x = x + prefix_w as u16;
    if screen.input.text.is_empty() {
        canvas.put_clipped(
            field_x,
            y,
            available as u16,
            "type your answer and press enter...",
            panel_muted(palette),
        );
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
        canvas.put(field_x, y, &visible, panel_ink(palette));
        let cursor_col = field_x.saturating_add(cursor.saturating_sub(skip) as u16);
        if cursor_col < field_x.saturating_add(available as u16) {
            let under = chars.get(cursor).copied().unwrap_or(' ');
            let style = if cursor < chars.len() {
                panel_ink(palette).add_modifier(Modifier::REVERSED)
            } else {
                accent_bold(palette).add_modifier(Modifier::REVERSED)
            };
            canvas.put(cursor_col, y, &under.to_string(), style);
        }
    }
    hits.push(HitArea {
        rect: Rect::new(x, y, bar_w, 1),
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
    canvas.rounded_box(
        rect,
        Some(&detail.title),
        Some("?"),
        panel_border(palette),
        panel_accent_bold(palette),
        panel_ink(palette),
    );
    for (index, line) in lines
        .iter()
        .take(height.saturating_sub(4) as usize)
        .enumerate()
    {
        canvas.put_clipped(x + 3, y + 1 + index as u16, inner, line, panel_ink(palette));
    }
    canvas.put_clipped(
        x + 3,
        y.saturating_add(height - 2),
        inner,
        "esc close",
        panel_accent_bold(palette),
    );
    hits.push(HitArea {
        rect,
        action: Action::CloseDetail,
    });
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
    let width = 58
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
    let title = match kind {
        PickerKind::Tier(tier) => format!("pick {}", tier.as_str()),
        PickerKind::Fallback => "pick fallback".to_owned(),
        PickerKind::SheepCli(_) => "pick brain cli".to_owned(),
        PickerKind::SheepModel(_) => "pick model".to_owned(),
        PickerKind::SheepChannel(_) => "pick channel".to_owned(),
    };
    let count_badge = format!("{} matches", options.len());
    canvas.rounded_box(
        rect,
        Some(&title),
        Some(&count_badge),
        panel_border(palette),
        panel_accent_bold(palette),
        panel_ink(palette),
    );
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
        &format!("search: {query}_"),
        panel_muted(palette),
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
        if selected_row {
            canvas.fill_rect(Rect::new(x + 2, row_y, inner, 1), row_selected_bg(palette));
            canvas.put(x + 2, row_y, "▎ ", row_selected_accent(palette));
            canvas.put_clipped(
                x + 4,
                row_y,
                label_max,
                &option.label(),
                row_selected_accent(palette),
            );
        } else {
            canvas.put(x + 2, row_y, "  ", panel_muted(palette));
            canvas.put_clipped(x + 4, row_y, label_max, &option.label(), panel_ink(palette));
        }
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
    canvas.put_clipped(
        x + 2,
        close_y,
        inner,
        "esc close · enter select",
        panel_accent(palette),
    );
    hits.push(HitArea {
        rect: Rect::new(x + 2, close_y, 9.min(inner), 1),
        action: Action::PickerClose,
    });
}
