//! CLI detection/selection and brain model-tier stage screens.

use ratatui::layout::Rect;
use sheeps_core::models::TIERS;

use super::super::model::{Action, CLI_VISIBLE, HitArea, Screen, Stage};
use super::super::paint::{
    Canvas, accent, panel_accent, panel_accent_bold, panel_bold, panel_border, panel_ink,
    panel_muted, panel_warn, panel_warn_bold, row_selected_accent, row_selected_bg,
    row_selected_muted, row_selected_warn, warn,
};
use super::chat_stream::wrap;
use super::chrome::bento_companion;

fn cli_problem_card(
    canvas: &mut Canvas<'_>,
    body: Rect,
    y: u16,
    title: &str,
    lines: Vec<String>,
    footer_hint: &str,
) {
    let palette = canvas.palette;
    let inner_w = body.width.saturating_sub(4);
    let card_h = body.bottom().saturating_sub(y).min(12);
    if card_h < 4 {
        return;
    }
    canvas.rounded_box(
        Rect::new(body.x + 2, y, inner_w, card_h),
        Some(title),
        Some("r rescan"),
        panel_border(palette),
        panel_warn_bold(palette),
        panel_ink(palette),
    );
    let wrap_w = inner_w.saturating_sub(6).max(16) as usize;
    let mut row = y + 1;
    let max_row = y + card_h - 2;
    for raw in lines {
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
        footer_hint,
        panel_muted(palette),
    );
}

pub(super) fn cli_screen(
    canvas: &mut Canvas<'_>,
    screen: &Screen,
    body: Rect,
    hits: &mut Vec<HitArea>,
) {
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
            cli_problem_card(
                canvas,
                body,
                y,
                "missing clis",
                super::super::persist::missing_lines(&screen.report),
                "install one of these clis, then press r",
            );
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
            cli_problem_card(
                canvas,
                body,
                y,
                "cli login",
                super::super::persist::login_lines(&screen.report),
                "then press r to rescan; sheeps never starts a login for you",
            );
            return;
        }
        _ => {}
    }

    let y = bento_companion(
        canvas,
        screen,
        body,
        "step 1 of 3 · cli",
        super::super::chat::CLI_QUESTION,
        "pick your primary coding cli · press ? to inspect detection signals.",
    );

    let engines = screen.cli_engines();
    let recommended = screen.report.recommended_id();
    let avail_h = body.bottom().saturating_sub(y);
    let max_rows = CLI_VISIBLE.min(avail_h.saturating_sub(4).max(1) as usize);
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

pub(super) fn brain(canvas: &mut Canvas<'_>, screen: &Screen, body: Rect, hits: &mut Vec<HitArea>) {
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
