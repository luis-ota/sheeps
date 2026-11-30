//! Rendering for the onboarding screen.
//!
//! Everything is drawn directly into the Ratatui buffer so each clickable
//! area matches exactly what the human sees. The layout centers cleanly on
//! wide terminals and fits crisply at 80x24, with and without color and
//! without ornamental unicode.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::widgets::Widget;
use sheeps_core::models::TIERS;

use super::cards::{
    CardMetrics, bots_options, composer, confirm_card, overlay_detail, overlay_picker,
    proposal_card, sheep_options,
};
use super::chat::{Message, Speaker};
use super::model::{Action, FrameLayout, HitArea, Screen, Stage};
use super::paint::{
    Canvas, accent, accent_bold, muted, panel_accent, panel_accent_bold, panel_bold, panel_border,
    panel_error, panel_ink, panel_muted, panel_warn, panel_warn_bold, row_selected_accent,
    row_selected_bg, row_selected_muted, row_selected_warn, selection_colors, text, text_bold,
    warn, warn_bold,
};
use crate::text_editor::DEFAULT_MAX_VISIBLE_ROWS;
use crate::tui::animation::Pose;
use crate::tui::sheep::SheepFace;
use crate::tui::state::Accessory;

/// Computes the centered application shell inside `area`.
/// Wide terminals get a crisp centered frame; `80x24` and narrower use the full area.
fn shell_rect(area: Rect) -> Rect {
    let width = if area.width > 94 {
        area.width.min(96)
    } else {
        area.width
    };
    let x = area.x + area.width.saturating_sub(width) / 2;
    let (y, height) = if area.height >= 28 {
        (area.y + 1, area.height.saturating_sub(2))
    } else {
        (area.y, area.height)
    };
    Rect::new(x, y, width, height)
}

/// Renders the screen and publishes hit areas plus composer geometry.
pub(crate) fn draw_layout(screen: &Screen, area: Rect, buf: &mut Buffer) -> FrameLayout {
    let mut hits = Vec::new();
    let mut composer_rect = None;
    let mut composer_text_rect = None;
    let palette = screen.palette;
    let unicode = screen.unicode;
    let shell = shell_rect(area);
    let mut canvas = Canvas {
        buf: &mut *buf,
        area,
        palette,
        unicode,
    };
    canvas.fill();
    header(&mut canvas, screen, shell);

    let mut y = shell.y + if shell.height >= 8 { 2 } else { 1 };
    if let Some(problem) = &screen.problem
        && y < shell.bottom().saturating_sub(2)
    {
        let max_w = shell.width.saturating_sub(4);
        canvas.put_clipped(shell.x + 2, y, max_w, problem, warn_bold(palette));
        hits.push(HitArea {
            rect: Rect::new(shell.x + 2, y, max_w, 1),
            action: Action::ExplainProblem,
        });
        y += 1;
    }

    let body = Rect {
        x: shell.x,
        y,
        width: shell.width,
        height: shell.bottom().saturating_sub(y).saturating_sub(1),
    };
    match screen.stage {
        Stage::Arriving | Stage::Welcome => welcome(&mut canvas, screen, body, &mut hits),
        Stage::CliSelect | Stage::Blocked | Stage::WaitingInput => {
            cli_screen(&mut canvas, screen, body, &mut hits)
        }
        Stage::Brain => brain(&mut canvas, screen, body, &mut hits),
        Stage::Activating => activation(&mut canvas, screen, body),
        Stage::Done => done_screen(&mut canvas, screen, body, &mut hits),
        Stage::Failed => failed_screen(&mut canvas, screen, body, &mut hits),
        _ => {
            let (outer, inner) = chat(&mut canvas, screen, body, &mut hits);
            composer_rect = outer;
            composer_text_rect = inner;
        }
    }
    footer(&mut canvas, screen, shell, &mut hits);
    if let Some(detail) = &screen.detail {
        hits.clear();
        composer_rect = None;
        composer_text_rect = None;
        overlay_detail(&mut canvas, screen, detail, &mut hits);
    }
    if let Some(picker) = &screen.picker {
        hits.clear();
        composer_rect = None;
        composer_text_rect = None;
        overlay_picker(&mut canvas, screen, picker.kind.clone(), &mut hits);
    }
    drop(canvas);
    if screen.screen_selection.has_drag() {
        let (bg, fg) = selection_colors(palette);
        screen.screen_selection.highlight(buf, bg, fg);
    }
    FrameLayout {
        hits,
        composer_rect,
        composer_text_rect,
    }
}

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

fn header(canvas: &mut Canvas<'_>, screen: &Screen, shell: Rect) {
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

fn footer(canvas: &mut Canvas<'_>, screen: &Screen, shell: Rect, hits: &mut Vec<HitArea>) {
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

fn draw_sheep(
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
fn bento_companion(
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

fn welcome(canvas: &mut Canvas<'_>, screen: &Screen, body: Rect, hits: &mut Vec<HitArea>) {
    let palette = canvas.palette;
    let frame = screen.arrival_frame();
    let bubble = super::chat::WELCOME;
    let typed: String = bubble.chars().take(frame.typed).collect();
    let landed = typed.chars().count() == bubble.chars().count()
        && screen.arrival.motion_done(screen.anim_now);

    let card_w = body.width.saturating_sub(4).min(76);
    if card_w < 24 || body.height < 8 {
        // Ultra-narrow fallback
        canvas.put_clipped(
            body.x + 2,
            body.y,
            body.width.saturating_sub(4),
            &typed,
            accent(palette),
        );
        return;
    }
    let card_h = if body.height >= 15 {
        13
    } else if body.height >= 11 {
        10
    } else {
        body.height
    };
    let card_x = body.x + body.width.saturating_sub(card_w) / 2;
    let card_y = body.y + body.height.saturating_sub(card_h) / 2;

    canvas.rounded_box(
        Rect::new(card_x, card_y, card_w, card_h),
        Some("welcome"),
        Some("3 steps"),
        panel_border(palette),
        panel_accent_bold(palette),
        panel_ink(palette),
    );

    let hero_y = card_y + 1;
    let sheep_x = card_x + 2 + frame.x;
    let pose = if screen.stage == Stage::Arriving {
        Pose {
            hop: frame.hop as u8,
            ..screen.bento_pose()
        }
    } else {
        screen.bento_pose()
    };
    draw_sheep(
        canvas,
        Rect::new(sheep_x, hero_y, 9, 5),
        pose,
        Accessory::None,
        screen.unicode,
    );
    canvas.put(sheep_x + 1, hero_y + 4, "bento", panel_warn_bold(palette));

    // Landed sheep occupies `card_x + 7..card_x + 15`; keep a clean gap.
    let bubble_x = card_x + 18;
    let card_right = card_x + card_w - 2;
    let bubble_max = card_right.saturating_sub(bubble_x);
    if !typed.is_empty() && bubble_max > 2 {
        canvas.put(bubble_x, hero_y + 1, "◂ ", panel_accent(palette));
        canvas.put_clipped(
            bubble_x + 2,
            hero_y + 1,
            bubble_max.saturating_sub(2),
            &typed,
            panel_accent_bold(palette),
        );
    }

    if landed {
        canvas.put_clipped(
            bubble_x + 2,
            hero_y + 2,
            bubble_max.saturating_sub(2),
            super::chat::welcome_subtitle(),
            panel_ink(palette),
        );
        canvas.put_clipped(
            bubble_x + 2,
            hero_y + 3,
            bubble_max.saturating_sub(2),
            "nothing is created until you accept.",
            panel_muted(palette),
        );

        // Step preview pills inside hero card when vertical space allows.
        if card_h >= 13 && card_w >= 62 {
            let pills_y = hero_y + 6;
            let pill_w = (card_w.saturating_sub(8)) / 3;
            let steps = [
                ("1 · your cli", "detect local tools"),
                ("2 · my brain", "pick model tiers"),
                ("3 · your team", "shape your flock"),
            ];
            for (idx, (title, desc)) in steps.iter().enumerate() {
                let px = card_x + 2 + idx as u16 * (pill_w + 2);
                let pill_rect = Rect::new(px, pills_y, pill_w, 2);
                canvas.fill_rect(pill_rect, text(palette));
                canvas.put(px, pills_y, "▎", accent_bold(palette));
                canvas.put(px, pills_y + 1, "▎", muted(palette));
                canvas.put_clipped(
                    px + 2,
                    pills_y,
                    pill_w.saturating_sub(3),
                    title,
                    accent_bold(palette),
                );
                canvas.put_clipped(
                    px + 2,
                    pills_y + 1,
                    pill_w.saturating_sub(3),
                    desc,
                    muted(palette),
                );
            }
        }

        // Action CTA bar cleanly below bento label.
        let cta_y = card_y + card_h - 2;
        if cta_y > hero_y + 4 {
            let mut x = card_x + 3;
            let start_hovered = screen.hover == Some(Action::Start);
            x += canvas.primary_button(x, cta_y, "enter start", Action::Start, start_hovered, hits);
            x += 3;
            if x < card_right {
                let help_hovered = screen.hover == Some(Action::ExplainWelcome);
                x += canvas.panel_button(
                    x,
                    cta_y,
                    "? what this is",
                    Action::ExplainWelcome,
                    help_hovered,
                    hits,
                );
                x += 3;
            }
            if x < card_right {
                let defer_hovered = screen.hover == Some(Action::Defer);
                canvas.panel_muted_button(
                    x,
                    cta_y,
                    "esc later",
                    Action::Defer,
                    defer_hovered,
                    hits,
                );
            }
        }
    }
}

fn cli_screen(canvas: &mut Canvas<'_>, screen: &Screen, body: Rect, hits: &mut Vec<HitArea>) {
    let palette = canvas.palette;
    let inner_w = body.width.saturating_sub(4);
    match screen.stage {
        Stage::Blocked => {
            let y = bento_companion(
                canvas,
                screen,
                body,
                "step 1 · blocked",
                "what to install",
                "install a supported coding cli, then press r to rescan.",
            );
            let card_h = body.bottom().saturating_sub(y).min(12);
            if card_h >= 4 {
                canvas.rounded_box(
                    Rect::new(body.x + 2, y, inner_w, card_h),
                    Some("missing clis"),
                    Some("r rescan"),
                    panel_border(palette),
                    panel_warn_bold(palette),
                    panel_ink(palette),
                );
                let wrap_w = inner_w.saturating_sub(6).max(16) as usize;
                let mut row = y + 1;
                let max_row = y + card_h - 2;
                for raw in super::persist::missing_lines(&screen.report) {
                    for line in wrap(&raw, wrap_w) {
                        if row >= max_row {
                            break;
                        }
                        canvas.put(body.x + 4, row, "▸ ", panel_warn(palette));
                        canvas.put_clipped(
                            body.x + 6,
                            row,
                            inner_w.saturating_sub(8),
                            &line,
                            panel_ink(palette),
                        );
                        row += 1;
                    }
                }
                canvas.put_clipped(
                    body.x + 4,
                    y + card_h - 2,
                    inner_w.saturating_sub(6),
                    "install one of these clis, then press r",
                    panel_muted(palette),
                );
            }
            return;
        }
        Stage::WaitingInput => {
            let y = bento_companion(
                canvas,
                screen,
                body,
                "step 1 · login needed",
                "log in to a supported cli",
                "sheeps never starts a login for you; log in and press r.",
            );
            let card_h = body.bottom().saturating_sub(y).min(12);
            if card_h >= 4 {
                canvas.rounded_box(
                    Rect::new(body.x + 2, y, inner_w, card_h),
                    Some("cli login"),
                    Some("r rescan"),
                    panel_border(palette),
                    panel_warn_bold(palette),
                    panel_ink(palette),
                );
                let wrap_w = inner_w.saturating_sub(6).max(16) as usize;
                let mut row = y + 1;
                let max_row = y + card_h - 2;
                for raw in super::persist::login_lines(&screen.report) {
                    for line in wrap(&raw, wrap_w) {
                        if row >= max_row {
                            break;
                        }
                        canvas.put(body.x + 4, row, "▸ ", panel_warn(palette));
                        canvas.put_clipped(
                            body.x + 6,
                            row,
                            inner_w.saturating_sub(8),
                            &line,
                            panel_ink(palette),
                        );
                        row += 1;
                    }
                }
                canvas.put_clipped(
                    body.x + 4,
                    y + card_h - 2,
                    inner_w.saturating_sub(6),
                    "then press r to rescan; sheeps never starts a login for you",
                    panel_muted(palette),
                );
            }
            return;
        }
        _ => {}
    }

    let y = bento_companion(
        canvas,
        screen,
        body,
        "step 1 of 3 · cli",
        super::chat::CLI_QUESTION,
        "pick your primary coding cli · press ? to inspect detection signals.",
    );

    let engines = screen.cli_engines();
    let recommended = screen.report.recommended_id();
    let avail_h = body.bottom().saturating_sub(y);
    let max_rows = super::model::CLI_VISIBLE.min(avail_h.saturating_sub(4).max(1) as usize);
    let shown_rows = engines.len().min(max_rows).max(1);
    let card_h = (shown_rows as u16 + 4).min(avail_h);
    let badge = format!("{} detected", engines.len());

    if card_h >= 4 {
        canvas.rounded_box(
            Rect::new(body.x + 2, y, inner_w, card_h),
            Some("detected clis"),
            Some(&badge),
            panel_border(palette),
            panel_accent_bold(palette),
            panel_ink(palette),
        );
        let row_x = body.x + 4;
        let row_w = inner_w.saturating_sub(4);
        let right_edge = row_x + row_w;

        for (row_y, (index, engine)) in (y + 1..).zip(
            engines
                .iter()
                .enumerate()
                .skip(screen.cli_scroll)
                .take(max_rows),
        ) {
            if row_y >= y + card_h - 2 {
                break;
            }
            let selected = index == screen.cli_selected;
            let is_recommended = recommended == Some(engine.id());
            if selected {
                canvas.fill_rect(Rect::new(row_x, row_y, row_w, 1), row_selected_bg(palette));
                canvas.put(row_x, row_y, "▎ ", row_selected_accent(palette));
            } else {
                canvas.put(row_x, row_y, "  ", panel_muted(palette));
            }
            let name_style = if selected {
                row_selected_accent(palette)
            } else {
                panel_bold(palette)
            };
            canvas.put_clipped(row_x + 2, row_y, 12, engine.id(), name_style);

            let mut col = row_x + 14;
            if is_recommended && col + 14 < right_edge {
                let star_style = if selected {
                    row_selected_warn(palette)
                } else {
                    panel_warn(palette)
                };
                canvas.put(col, row_y, "★ recommended", star_style);
                col += 15;
            }
            if col < right_edge {
                let evidence = screen.cli_evidence(engine, is_recommended);
                let ev_style = if selected {
                    row_selected_muted(palette)
                } else {
                    panel_muted(palette)
                };
                canvas.put_clipped(
                    col,
                    row_y,
                    right_edge.saturating_sub(col),
                    &evidence,
                    ev_style,
                );
            }
            hits.push(HitArea {
                rect: Rect::new(row_x, row_y, row_w, 1),
                action: Action::CliRow(index),
            });
        }
        canvas.put_clipped(
            row_x,
            y + card_h - 2,
            row_w,
            "not listed? log in to a supported cli and press r.",
            panel_muted(palette),
        );
    }

    if let Some(toast) = &screen.toast {
        let toast_y = y + card_h;
        if toast_y < body.bottom() {
            canvas.put_clipped(body.x + 2, toast_y, inner_w, toast, accent(palette));
        }
    }
}

fn brain(canvas: &mut Canvas<'_>, screen: &Screen, body: Rect, hits: &mut Vec<HitArea>) {
    let palette = canvas.palette;
    let inner_w = body.width.saturating_sub(4);
    let engine = screen.engine.as_deref().unwrap_or("this cli");
    let speech = format!("{engine} is my brain. pick a model for each size of task.");
    let y = bento_companion(
        canvas,
        screen,
        body,
        "step 2 of 3 · brain",
        &speech,
        "press 1-3 to change a tier, 4 for fallback, or enter to accept.",
    );

    let avail_h = body.bottom().saturating_sub(y);
    let card_h = 7.min(avail_h);
    if card_h >= 6 {
        canvas.rounded_box(
            Rect::new(body.x + 2, y, inner_w, card_h),
            Some("model tiers"),
            Some(engine),
            panel_border(palette),
            panel_accent_bold(palette),
            panel_ink(palette),
        );
        let row_x = body.x + 4;
        let row_w = inner_w.saturating_sub(4);
        let right_edge = row_x + row_w;
        let mut row_y = y + 1;

        for (index, tier) in TIERS.iter().enumerate() {
            if row_y >= y + card_h - 1 {
                break;
            }
            let focused = index == screen.brain_focus;
            if focused {
                canvas.fill_rect(Rect::new(row_x, row_y, row_w, 1), row_selected_bg(palette));
                canvas.put(row_x, row_y, "▎ ", row_selected_accent(palette));
            } else {
                canvas.put(row_x, row_y, "  ", panel_muted(palette));
            }
            let key_label = format!("{} ", index + 1);
            canvas.put(
                row_x + 2,
                row_y,
                &key_label,
                if focused {
                    row_selected_warn(palette)
                } else {
                    panel_warn(palette)
                },
            );
            canvas.put(
                row_x + 4,
                row_y,
                tier.as_str(),
                if focused {
                    row_selected_accent(palette)
                } else {
                    panel_bold(palette)
                },
            );
            let value = format!("[{}]", screen.plan.get(*tier).unwrap_or("cli default"));
            let value_x = row_x + 14;
            let value_max = right_edge.saturating_sub(value_x);
            canvas.put_clipped(
                value_x,
                row_y,
                value_max,
                &value,
                if focused {
                    row_selected_accent(palette)
                } else {
                    panel_accent(palette)
                },
            );
            let hint_x = value_x.saturating_add(value.chars().count() as u16 + 2);
            if hint_x < right_edge {
                canvas.put_clipped(
                    hint_x,
                    row_y,
                    right_edge.saturating_sub(hint_x),
                    tier.hint(),
                    if focused {
                        row_selected_muted(palette)
                    } else {
                        panel_muted(palette)
                    },
                );
            }
            hits.push(HitArea {
                rect: Rect::new(row_x, row_y, row_w, 1),
                action: Action::Tier(*tier),
            });
            row_y += 1;
        }

        if card_h >= 7 && row_y < y + card_h - 2 {
            canvas.hline(row_x, row_y, row_w, panel_muted(palette));
            row_y += 1;
        }

        if row_y < y + card_h - 1 {
            let focused = screen.brain_focus == 3;
            if focused {
                canvas.fill_rect(Rect::new(row_x, row_y, row_w, 1), row_selected_bg(palette));
                canvas.put(row_x, row_y, "▎ ", row_selected_accent(palette));
            } else {
                canvas.put(row_x, row_y, "  ", panel_muted(palette));
            }
            canvas.put(
                row_x + 2,
                row_y,
                "4 ",
                if focused {
                    row_selected_warn(palette)
                } else {
                    panel_warn(palette)
                },
            );
            canvas.put(
                row_x + 4,
                row_y,
                "fallback",
                if focused {
                    row_selected_accent(palette)
                } else {
                    panel_bold(palette)
                },
            );
            let value = format!("[{}]", screen.fallback.as_deref().unwrap_or("no fallback"));
            let value_x = row_x + 14;
            let value_max = right_edge.saturating_sub(value_x);
            canvas.put_clipped(
                value_x,
                row_y,
                value_max,
                &value,
                if focused {
                    row_selected_accent(palette)
                } else if screen.fallback.is_some() {
                    panel_accent(palette)
                } else {
                    panel_muted(palette)
                },
            );
            let hint_x = value_x.saturating_add(value.chars().count() as u16 + 2);
            if hint_x < right_edge {
                canvas.put_clipped(
                    hint_x,
                    row_y,
                    right_edge.saturating_sub(hint_x),
                    if screen.fallback.is_some() {
                        "another authenticated cli"
                    } else {
                        "no fallback cli available"
                    },
                    if focused {
                        row_selected_muted(palette)
                    } else {
                        panel_muted(palette)
                    },
                );
            }
            hits.push(HitArea {
                rect: Rect::new(row_x, row_y, row_w, 1),
                action: Action::FallbackRow,
            });
        }
    }

    let mut status_y = y + card_h + 1;
    if screen.degraded_models && status_y < body.bottom() {
        canvas.put_clipped(
            body.x + 2,
            status_y,
            inner_w,
            "using cli default for every task",
            warn(palette),
        );
        status_y += 1;
    }
    if let Some(toast) = &screen.toast
        && status_y < body.bottom()
    {
        canvas.put_clipped(body.x + 2, status_y, inner_w, toast, accent(palette));
    }
}

fn activation(canvas: &mut Canvas<'_>, screen: &Screen, body: Rect) {
    let palette = canvas.palette;
    let engine = screen.engine.as_deref().unwrap_or("cli");
    let card_w = body.width.saturating_sub(4).min(68);
    let card_h = 9.min(body.height);
    if card_w < 24 || card_h < 6 {
        canvas.put_clipped(
            body.x + 2,
            body.y,
            body.width.saturating_sub(4),
            "bento is awake",
            accent_bold(palette),
        );
        return;
    }
    let card_x = body.x + body.width.saturating_sub(card_w) / 2;
    let card_y = body.y + body.height.saturating_sub(card_h) / 2;
    canvas.rounded_box(
        Rect::new(card_x, card_y, card_w, card_h),
        Some("activating"),
        Some(engine),
        panel_border(palette),
        panel_accent_bold(palette),
        panel_ink(palette),
    );
    draw_sheep(
        canvas,
        Rect::new(card_x + 3, card_y + 1, 9, 5),
        screen.bento_pose(),
        Accessory::Crown,
        screen.unicode,
    );
    let text_x = card_x + 15;
    let text_max = card_x + card_w - 2 - text_x.min(card_x + card_w - 2);
    canvas.put_clipped(
        text_x,
        card_y + 2,
        text_max,
        "bento is awake",
        panel_accent_bold(palette),
    );
    let fallback = screen.fallback.as_deref().unwrap_or("no fallback");
    let detail = format!(
        "{} · {} · fallback {}",
        engine,
        screen.plan.medium.as_deref().unwrap_or("cli default"),
        fallback
    );
    canvas.put_clipped(text_x, card_y + 3, text_max, &detail, panel_muted(palette));
    if let Some(status) = &screen.activation_status {
        canvas.put_clipped(text_x, card_y + 4, text_max, status, panel_accent(palette));
    }

    // Animated progress bar + braille spinner
    let bar_y = card_y + 6;
    if bar_y < card_y + card_h - 1 {
        let bar_w = card_w.saturating_sub(32).clamp(10, 28) as usize;
        let progress = screen.activation_progress();
        let filled = ((bar_w as f32) * progress).round() as usize;
        let filled = filled.min(bar_w);
        let fill_str = "█".repeat(filled);
        let rest_str = "░".repeat(bar_w.saturating_sub(filled));
        let spinner = screen.spinner_glyph();
        canvas.put(card_x + 3, bar_y, spinner, panel_accent_bold(palette));
        canvas.put(card_x + 5, bar_y, &fill_str, panel_accent(palette));
        canvas.put(
            card_x + 5 + filled as u16,
            bar_y,
            &rest_str,
            panel_muted(palette),
        );
        let label_x = card_x + 7 + bar_w as u16;
        let label_w = (card_x + card_w - 2).saturating_sub(label_x);
        if label_w > 0 {
            canvas.put_clipped(
                label_x,
                bar_y,
                label_w,
                "opening the team chat...",
                panel_muted(palette),
            );
        }
    }
}

fn done_screen(canvas: &mut Canvas<'_>, screen: &Screen, body: Rect, hits: &mut Vec<HitArea>) {
    let palette = canvas.palette;
    let card_w = body.width.saturating_sub(4).min(76);
    let card_h = 13.min(body.height);
    if card_w < 24 || card_h < 6 {
        canvas.put_clipped(
            body.x + 2,
            body.y,
            body.width.saturating_sub(4),
            "done.",
            accent_bold(palette),
        );
        hits.push(HitArea {
            rect: Rect::new(body.x + 2, body.y, 12.min(body.width.saturating_sub(4)), 1),
            action: Action::Done,
        });
        return;
    }
    let card_x = body.x + body.width.saturating_sub(card_w) / 2;
    let card_y = body.y + body.height.saturating_sub(card_h) / 2;
    canvas.rounded_box(
        Rect::new(card_x, card_y, card_w, card_h),
        Some("flock ready"),
        Some("done"),
        panel_border(palette),
        panel_accent_bold(palette),
        panel_ink(palette),
    );
    draw_sheep(
        canvas,
        Rect::new(card_x + 3, card_y + 1, 9, 5),
        screen.bento_pose(),
        Accessory::Crown,
        screen.unicode,
    );
    let text_x = card_x + 15;
    let text_w = (card_x + card_w - 2).saturating_sub(text_x);
    canvas.put_clipped(
        text_x,
        card_y + 3,
        text_w,
        "done. your flock is configured and ready.",
        panel_accent_bold(palette),
    );

    let summary_text = screen
        .messages
        .iter()
        .rev()
        .find(|m| m.text.starts_with("done."))
        .map(|m| m.text.as_str())
        .unwrap_or("done.");
    let mut row = card_y + 6;
    let wrap_w = card_w.saturating_sub(6).max(16) as usize;
    let max_row = card_y + card_h - 3;
    for raw in summary_text.split('\n') {
        for line in wrap(raw, wrap_w) {
            if row >= max_row {
                break;
            }
            canvas.put_clipped(
                card_x + 3,
                row,
                card_w.saturating_sub(6),
                &line,
                panel_ink(palette),
            );
            row += 1;
        }
    }

    let cta_y = card_y + card_h - 2;
    let hovered = screen.hover == Some(Action::Done);
    canvas.primary_button(
        card_x + 3,
        cta_y,
        "enter continue",
        Action::Done,
        hovered,
        hits,
    );
}

fn failed_screen(canvas: &mut Canvas<'_>, screen: &Screen, body: Rect, hits: &mut Vec<HitArea>) {
    let palette = canvas.palette;
    let card_w = body.width.saturating_sub(4).min(76);
    let card_h = 12.min(body.height);
    if card_w < 24 || card_h < 6 {
        canvas.put_clipped(
            body.x + 2,
            body.y,
            body.width.saturating_sub(4),
            screen.problem.as_deref().unwrap_or("something went wrong"),
            warn_bold(palette),
        );
        hits.push(HitArea {
            rect: Rect::new(body.x + 2, body.y, 12.min(body.width.saturating_sub(4)), 1),
            action: Action::Done,
        });
        return;
    }
    let card_x = body.x + body.width.saturating_sub(card_w) / 2;
    let card_y = body.y + body.height.saturating_sub(card_h) / 2;
    canvas.rounded_box(
        Rect::new(card_x, card_y, card_w, card_h),
        Some("could not finish"),
        Some("alert"),
        panel_border(palette),
        panel_error(palette),
        panel_ink(palette),
    );
    draw_sheep(
        canvas,
        Rect::new(card_x + 3, card_y + 1, 9, 5),
        screen.bento_pose(),
        Accessory::None,
        screen.unicode,
    );
    let text_x = card_x + 15;
    let text_w = (card_x + card_w - 2).saturating_sub(text_x);
    canvas.put_clipped(
        text_x,
        card_y + 2,
        text_w,
        "nothing was written to your config.",
        panel_warn_bold(palette),
    );
    let detail = screen
        .problem
        .as_deref()
        .unwrap_or("something went wrong while saving the team.");
    let wrap_w = card_w.saturating_sub(6).max(16) as usize;
    let max_row = card_y + card_h - 3;
    for (row, line) in (card_y + 6..).zip(wrap(detail, wrap_w)) {
        if row >= max_row {
            break;
        }
        canvas.put_clipped(
            card_x + 3,
            row,
            card_w.saturating_sub(6),
            &line,
            panel_ink(palette),
        );
    }
    let cta_y = card_y + card_h - 2;
    let hovered = screen.hover == Some(Action::Done);
    canvas.panel_button(card_x + 3, cta_y, "esc exit", Action::Done, hovered, hits);
}

fn chat_phase_copy(screen: &Screen) -> (&'static str, &'static str, &'static str) {
    match screen.stage {
        Stage::TeamChat => (
            "step 3 of 3 · flock setup",
            super::chat::TEAM_PROMPT,
            "describe your project in one line to generate a local flock draft.",
        ),
        Stage::Adjusting => (
            "step 3 of 3 · adjusting",
            "what should i change?",
            "name a workspace, channel or sheep · press enter to update.",
        ),
        Stage::Proposal => (
            "step 3 of 3 · suggestion",
            super::chat::SUGGESTION,
            "press a to create, e to adjust, m for model, or tab to pick a sheep.",
        ),
        Stage::BotsTalk => (
            "step 3 of 3 · collaboration",
            super::chat::BOTS_QUESTION,
            "enter for no, or y for shared-channel bot replies (max 2 hops).",
        ),
        Stage::SheepBrain | Stage::SheepModel | Stage::SheepChannel => (
            "step 3 of 3 · sheep setup",
            "fine-tune each sheep before creating",
            "use arrows and enter to pick, or s to keep the suggestion.",
        ),
        Stage::Confirming => (
            "final review · confirm",
            "review your flock before anything is created",
            "press a to create, d to deny, or enter for full details.",
        ),
        Stage::Creating => (
            "creating flock",
            "writing your team configuration...",
            "almost ready.",
        ),
        _ => ("team setup", "configuring your team", ""),
    }
}

fn chat(
    canvas: &mut Canvas<'_>,
    screen: &Screen,
    body: Rect,
    hits: &mut Vec<HitArea>,
) -> (Option<Rect>, Option<Rect>) {
    let palette = canvas.palette;
    let width = body.width.saturating_sub(4).max(20) as usize;
    let max_composer_rows = body
        .height
        .saturating_sub(2)
        .clamp(1, DEFAULT_MAX_VISIBLE_ROWS as u16) as usize;
    let metrics = CardMetrics::for_screen(screen, width, max_composer_rows);
    let bottom = body.bottom();
    let (interaction_top, timeline_bottom) = if screen.stage.has_composer() {
        let composer_top = bottom.saturating_sub(metrics.composer);
        (composer_top, composer_top.saturating_sub(1))
    } else {
        let top = bottom.saturating_sub(metrics.total() + 1);
        (top, top.saturating_sub(1))
    };

    // Show the live animated bento companion banner above the timeline when
    // there is generous vertical room; keep 80x24 chat open and breathable.
    let top = if timeline_bottom.saturating_sub(body.y) >= 13 && body.width >= 48 {
        let (phase, speech, subtext) = chat_phase_copy(screen);
        bento_companion(canvas, screen, body, phase, speech, subtext)
    } else {
        body.y
    };

    let height = timeline_bottom.saturating_sub(top) as usize;
    let stream_w = width.saturating_sub(1).max(16);
    let rows = stream_rows(&screen.messages, stream_w);
    let skip = rows
        .len()
        .saturating_sub(height.saturating_add(screen.timeline_scroll.min(rows.len())));
    let visible = rows.iter().skip(skip).take(height);
    for (y, row) in (top..).zip(visible) {
        match row {
            StreamRow::Spacer => {}
            StreamRow::BentoHeader => {
                canvas.put(body.x + 2, y, "●", accent_bold(palette));
                canvas.put(body.x + 4, y, "bento", text_bold(palette));
            }
            StreamRow::BentoLine(line) => {
                canvas.put_clipped(
                    body.x + 4,
                    y,
                    (stream_w as u16).saturating_sub(2),
                    line,
                    text(palette),
                );
            }
            StreamRow::HumanLine(line) => {
                let block_w = (stream_w as u16).min(body.right().saturating_sub(body.x + 2));
                canvas.fill_rect(Rect::new(body.x + 2, y, block_w, 1), panel_ink(palette));
                canvas.put(body.x + 2, y, "┃ ", panel_accent_bold(palette));
                canvas.put_clipped(
                    body.x + 4,
                    y,
                    block_w.saturating_sub(3),
                    line,
                    panel_ink(palette),
                );
            }
            StreamRow::SystemLine(line) => {
                canvas.put(body.x + 2, y, "┃ ", warn_bold(palette));
                canvas.put_clipped(
                    body.x + 4,
                    y,
                    (stream_w as u16).saturating_sub(2),
                    line,
                    warn(palette),
                );
            }
        }
    }

    // Subtle scrollbar track on the right edge when the timeline overflows.
    if rows.len() > height && height >= 2 {
        let track_x = body.right().saturating_sub(2);
        let thumb_h = ((height * height) / rows.len()).max(1).min(height);
        let max_skip = rows.len().saturating_sub(height).max(1);
        let thumb_top = (skip * height.saturating_sub(thumb_h)) / max_skip;
        for row_idx in 0..height {
            let y = top + row_idx as u16;
            let in_thumb = row_idx >= thumb_top && row_idx < thumb_top + thumb_h;
            canvas.put(
                track_x,
                y,
                if in_thumb { "┃" } else { "│" },
                if in_thumb {
                    accent(palette)
                } else {
                    muted(palette)
                },
            );
        }
    }

    match screen.stage {
        Stage::Proposal => {
            if let Some(proposal) = screen.proposal() {
                proposal_card(
                    canvas,
                    proposal,
                    body.x + 2,
                    interaction_top,
                    width,
                    screen,
                    hits,
                );
            }
        }
        Stage::Confirming | Stage::Creating => {
            if let Some(proposal) = screen.proposal() {
                confirm_card(canvas, proposal, body.x + 2, interaction_top, width, hits);
            }
        }
        Stage::BotsTalk => bots_options(canvas, body.x + 2, interaction_top, hits),
        Stage::SheepBrain | Stage::SheepModel | Stage::SheepChannel => {
            sheep_options(canvas, screen, body.x + 2, interaction_top, width, hits);
        }
        _ => {}
    }

    if screen.stage.has_composer() {
        if timeline_bottom >= top && timeline_bottom < interaction_top {
            canvas.hline(body.x + 2, timeline_bottom, width as u16, muted(palette));
        }
        let (outer, inner) = composer(
            canvas,
            screen,
            body.x + 2,
            interaction_top,
            width,
            max_composer_rows,
            hits,
        );
        return (
            (!outer.is_empty()).then_some(outer),
            (!inner.is_empty()).then_some(inner),
        );
    }
    if screen.stage == Stage::Confirming {
        canvas.put_clipped(
            body.x + 2,
            bottom.saturating_sub(1),
            width as u16,
            "nothing is created until you accept",
            muted(palette),
        );
    }
    (None, None)
}

enum StreamRow {
    Spacer,
    BentoHeader,
    BentoLine(String),
    HumanLine(String),
    SystemLine(String),
}

fn stream_rows(messages: &[Message], width: usize) -> Vec<StreamRow> {
    let mut out = Vec::new();
    let mut prev_speaker: Option<Speaker> = None;
    let body_width = width.saturating_sub(3).max(12);
    for message in messages {
        if !out.is_empty() && prev_speaker != Some(message.speaker) {
            out.push(StreamRow::Spacer);
        }
        match message.speaker {
            Speaker::Bento => {
                if prev_speaker != Some(Speaker::Bento) {
                    out.push(StreamRow::BentoHeader);
                }
                for raw in message.text.split('\n') {
                    for line in wrap(raw, body_width) {
                        out.push(StreamRow::BentoLine(line));
                    }
                }
            }
            Speaker::Human => {
                for raw in message.text.split('\n') {
                    for line in wrap(raw, body_width.saturating_sub(1)) {
                        out.push(StreamRow::HumanLine(line));
                    }
                }
            }
            Speaker::System => {
                for raw in message.text.split('\n') {
                    for line in wrap(raw, body_width) {
                        out.push(StreamRow::SystemLine(line));
                    }
                }
            }
        }
        prev_speaker = Some(message.speaker);
    }
    out
}

pub(super) fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(8);
    if text.chars().count() <= width {
        return vec![text.to_owned()];
    }
    let mut lines = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        let word_len = word.chars().count();
        if word_len > width {
            if !current.is_empty() {
                lines.push(std::mem::take(&mut current));
            }
            let chars: Vec<char> = word.chars().collect();
            for chunk in chars.chunks(width) {
                lines.push(chunk.iter().collect());
            }
            continue;
        }
        if current.is_empty() {
            current.push_str(word);
        } else if current.chars().count() + 1 + word_len <= width {
            current.push(' ');
            current.push_str(word);
        } else {
            lines.push(std::mem::take(&mut current));
            current.push_str(word);
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

#[cfg(test)]
#[path = "view_tests.rs"]
mod tests;
