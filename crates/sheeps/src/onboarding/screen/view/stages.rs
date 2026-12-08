//! Welcome, activation, done, and failed stage screens.

use ratatui::layout::Rect;

use super::super::model::{Action, HitArea, Screen, Stage};
use super::super::paint::{
    Canvas, accent, accent_bold, muted, panel_accent, panel_accent_bold, panel_border, panel_error,
    panel_ink, panel_muted, panel_warn_bold, text, warn_bold,
};
use super::chat_stream::wrap;
use super::chrome::draw_sheep;
use crate::tui::animation::Pose;
use crate::tui::state::Accessory;

pub(super) fn welcome(
    canvas: &mut Canvas<'_>,
    screen: &Screen,
    body: Rect,
    hits: &mut Vec<HitArea>,
) {
    let palette = canvas.palette;
    let frame = screen.arrival_frame();
    let bubble = super::super::chat::WELCOME;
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
            super::super::chat::welcome_subtitle(),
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

pub(super) fn activation(canvas: &mut Canvas<'_>, screen: &Screen, body: Rect) {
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
    let fallback = match screen.fallback.as_deref() {
        Some(name) => format!("fallback {name}"),
        None => "no fallback".to_owned(),
    };
    let detail = format!(
        "{} · {} · {}",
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

pub(super) fn done_screen(
    canvas: &mut Canvas<'_>,
    screen: &Screen,
    body: Rect,
    hits: &mut Vec<HitArea>,
) {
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

pub(super) fn failed_screen(
    canvas: &mut Canvas<'_>,
    screen: &Screen,
    body: Rect,
    hits: &mut Vec<HitArea>,
) {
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
