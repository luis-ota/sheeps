//! Header, stepper, footer, key hints, and bento companion chrome.

use ratatui::layout::Rect;
use ratatui::widgets::Widget;

use super::super::model::{Action, HitArea, Screen, Stage};
use super::super::paint::{
    Canvas, accent, accent_bold, muted, panel_accent, panel_accent_bold, panel_bold, panel_border,
    panel_ink, panel_muted, panel_warn_bold, text_bold,
};
use crate::tui::animation::Pose;
use crate::tui::sheep::SheepFace;
use crate::tui::state::Accessory;

fn active_step_index(stage: Stage) -> usize {
    match stage {
        Stage::Arriving | Stage::Welcome => 0,
        Stage::CliSelect | Stage::Blocked | Stage::WaitingInput => 1,
        Stage::Brain | Stage::Activating => 2,
        Stage::TeamChat
        | Stage::Proposal
        | Stage::Adjusting
        | Stage::BotsTalk
        | Stage::SheepBrain
        | Stage::SheepModel
        | Stage::SheepChannel => 3,
        Stage::Confirming | Stage::Creating | Stage::Failed => 4,
        Stage::Done => 5,
    }
}

pub(super) fn header(canvas: &mut Canvas<'_>, screen: &Screen, shell: Rect) {
    let palette = canvas.palette;
    canvas.put_clipped(
        shell.x + 2,
        shell.y,
        shell.width.saturating_sub(4),
        "◆ sheeps · first run",
        accent_bold(palette),
    );
    if shell.width >= 74 {
        draw_stepper(canvas, screen.stage, shell);
    } else if let Some(counter) = screen.stage.counter() {
        let x = shell
            .right()
            .saturating_sub(2 + counter.chars().count() as u16);
        canvas.put(x, shell.y, counter, muted(palette));
    }
    if shell.height >= 8 {
        canvas.hline(
            shell.x + 2,
            shell.y + 1,
            shell.width.saturating_sub(4),
            muted(palette),
        );
    }
}

fn draw_stepper(canvas: &mut Canvas<'_>, stage: Stage, shell: Rect) {
    const STEPS: [&str; 5] = ["welcome", "cli", "brain", "team", "confirm"];
    let active = active_step_index(stage);
    let palette = canvas.palette;
    let total_w: u16 = STEPS
        .iter()
        .enumerate()
        .map(|(idx, name)| {
            let item_w = 2 + name.chars().count() as u16;
            let sep_w = if idx > 0 { 3 } else { 0 };
            item_w + sep_w
        })
        .sum();
    let mut x = shell.right().saturating_sub(2 + total_w);
    for (idx, name) in STEPS.iter().enumerate() {
        if idx > 0 {
            let conn_style = if idx <= active {
                accent(palette)
            } else {
                muted(palette)
            };
            canvas.put(x, shell.y, " ─ ", conn_style);
            x = x.saturating_add(3);
        }
        if idx < active {
            canvas.put(x, shell.y, "✓ ", accent(palette));
            canvas.put(x + 2, shell.y, name, accent(palette));
        } else if idx == active {
            canvas.put(x, shell.y, "● ", accent_bold(palette));
            canvas.put(x + 2, shell.y, name, text_bold(palette));
        } else {
            canvas.put(x, shell.y, "○ ", muted(palette));
            canvas.put(x + 2, shell.y, name, muted(palette));
        }
        x = x.saturating_add(2 + name.chars().count() as u16);
    }
}

pub(super) fn footer(
    canvas: &mut Canvas<'_>,
    screen: &Screen,
    shell: Rect,
    hits: &mut Vec<HitArea>,
) {
    let palette = canvas.palette;
    let y = shell.bottom().saturating_sub(1);
    let right_limit = shell.right().saturating_sub(2);
    let hints = hints_for(screen.stage, screen.unicode);
    let mut x = shell.x + 2;
    for (index, (label, action)) in hints.iter().enumerate() {
        let label_w = label.chars().count() as u16;
        let sep_w = if index > 0 { 3 } else { 0 };
        if x.saturating_add(sep_w) >= right_limit {
            break;
        }
        if index > 0 {
            canvas.put(x, y, " · ", muted(palette));
            x = x.saturating_add(3);
        }
        let max_w = right_limit.saturating_sub(x);
        if max_w == 0 {
            break;
        }
        if let Some((key_part, desc_part)) = label.split_once(' ') {
            let key_w = key_part.chars().count() as u16;
            canvas.put_clipped(x, y, max_w, key_part, accent_bold(palette));
            if max_w > key_w + 1 {
                canvas.put(x + key_w, y, " ", muted(palette));
                canvas.put_clipped(
                    x + key_w + 1,
                    y,
                    max_w.saturating_sub(key_w + 1),
                    desc_part,
                    muted(palette),
                );
            }
        } else {
            canvas.put_clipped(x, y, max_w, label, accent_bold(palette));
        }
        let visible_w = label_w.min(max_w);
        if let Some(action) = action {
            hits.push(HitArea {
                rect: Rect::new(x, y, visible_w, 1),
                action: action.clone(),
            });
        }
        x = x.saturating_add(label_w);
    }
    if let Some(toast) = &screen.toast {
        let toast_w = toast.chars().count() as u16;
        if right_limit > x.saturating_add(3)
            && right_limit.saturating_sub(x.saturating_add(3)) >= toast_w
        {
            canvas.put(
                right_limit.saturating_sub(toast_w),
                y,
                toast,
                accent_bold(palette),
            );
        }
    }
}

fn hints_for(stage: Stage, unicode: bool) -> Vec<(&'static str, Option<Action>)> {
    let choose = if unicode {
        "↑↓ choose"
    } else {
        "j/k choose"
    };
    match stage {
        Stage::Arriving | Stage::Welcome => vec![
            ("enter start", Some(Action::Start)),
            ("? what this is", Some(Action::ExplainWelcome)),
            ("esc later", Some(Action::Defer)),
        ],
        Stage::CliSelect => vec![
            (choose, None),
            ("enter confirm", Some(Action::CliConfirm)),
            ("s skip", None),
            ("r rescan", Some(Action::CliRescan)),
            ("? why these", Some(Action::ExplainCli)),
            ("esc defer", Some(Action::Defer)),
        ],
        Stage::Blocked | Stage::WaitingInput => vec![
            ("enter explain", Some(Action::ExplainCli)),
            ("r rescan", Some(Action::CliRescan)),
            ("esc defer", Some(Action::Defer)),
        ],
        Stage::Brain => vec![
            ("enter accept", Some(Action::BrainAccept)),
            ("1-3 tier", None),
            ("4 fallback", Some(Action::FallbackRow)),
            ("0 clear", Some(Action::FallbackClear)),
            ("? explain", Some(Action::ExplainBrain)),
            ("esc defer", Some(Action::Defer)),
        ],
        Stage::Activating => vec![],
        Stage::TeamChat | Stage::Adjusting => vec![
            ("enter send", None),
            ("shift+enter newline", None),
            ("esc defer", Some(Action::Defer)),
        ],
        Stage::Proposal => vec![
            ("[a] create", Some(Action::ProposalCreate)),
            ("[e] adjust", Some(Action::ProposalAdjust)),
            ("[m] model", None),
            ("[d] start over", Some(Action::ProposalRestart)),
            ("esc defer", Some(Action::Defer)),
        ],
        Stage::BotsTalk => vec![
            ("enter no", Some(Action::BotsNo)),
            ("y yes", Some(Action::BotsYes)),
            ("esc defer", Some(Action::Defer)),
        ],
        Stage::SheepBrain | Stage::SheepModel | Stage::SheepChannel => vec![
            (choose, None),
            ("enter confirm", None),
            ("s skip", None),
            ("esc defer", Some(Action::Defer)),
        ],
        Stage::Confirming => vec![
            ("[a] create", Some(Action::ConfirmCreate)),
            ("[d] deny", Some(Action::ConfirmDeny)),
            ("enter details", Some(Action::ConfirmDetails)),
            ("esc defer", Some(Action::Defer)),
        ],
        Stage::Creating => vec![("writing the team...", None)],
        Stage::Done => vec![("enter continue", Some(Action::Done))],
        Stage::Failed => vec![
            ("enter back to the draft", None),
            ("esc exit", Some(Action::Done)),
        ],
    }
}

pub(super) fn draw_sheep(
    canvas: &mut Canvas<'_>,
    rect: Rect,
    pose: Pose,
    accessory: Accessory,
    unicode: bool,
) {
    let clipped = rect.intersection(canvas.area);
    if clipped.is_empty() {
        return;
    }
    let palette = canvas.palette;
    let face = SheepFace::new(palette, accessory, unicode).pose(pose);
    face.render(clipped, canvas.buf);
}

/// Persistent compact companion card with animated bento at the top of a stage.
/// Falls back to a single prompt line on very short terminals.
pub(super) fn bento_companion(
    canvas: &mut Canvas<'_>,
    screen: &Screen,
    body: Rect,
    phase_badge: &str,
    speech: &str,
    subtext: &str,
) -> u16 {
    let palette = canvas.palette;
    let inner_w = body.width.saturating_sub(4);
    if body.height < 14 || inner_w < 30 {
        canvas.put_clipped(body.x + 2, body.y, inner_w, speech, text_bold(palette));
        return body.y + 2;
    }
    let card_x = body.x + 2;
    let card_y = body.y;
    let card_h = 6;
    canvas.rounded_box(
        Rect::new(card_x, card_y, inner_w, card_h),
        None,
        None,
        panel_border(palette),
        panel_accent_bold(palette),
        panel_ink(palette),
    );
    draw_sheep(
        canvas,
        Rect::new(card_x + 2, card_y + 1, 9, 4),
        screen.bento_pose(),
        Accessory::None,
        screen.unicode,
    );
    let text_x = card_x + 13;
    let text_w = card_x.saturating_add(inner_w).saturating_sub(text_x + 2);
    if text_w > 0 {
        canvas.put_clipped(
            text_x,
            card_y + 2,
            text_w,
            "bento",
            panel_warn_bold(palette),
        );
        if text_w > 8 {
            canvas.put(text_x + 6, card_y + 2, "·", panel_muted(palette));
            canvas.put_clipped(
                text_x + 8,
                card_y + 2,
                text_w.saturating_sub(8),
                phase_badge,
                panel_accent(palette),
            );
        }
        canvas.put_clipped(text_x, card_y + 3, text_w, speech, panel_bold(palette));
        canvas.put_clipped(text_x, card_y + 4, text_w, subtext, panel_muted(palette));
    }
    card_y + card_h + 1
}
