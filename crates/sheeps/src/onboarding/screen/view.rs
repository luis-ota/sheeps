//! Rendering for the onboarding screen.
//!
//! Everything is drawn directly into the Ratatui buffer so each clickable
//! area matches exactly what the human sees. The layout works at 80x24, with
//! and without color and without ornamental unicode.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::widgets::Widget;
use sheeps_core::models::TIERS;

use super::cards::{
    CardMetrics, bots_options, composer, confirm_card, overlay_detail, overlay_picker,
    proposal_card, sheep_options,
};
use super::chat::Message;
use super::model::{Action, HitArea, Screen, Stage};
use super::paint::{Canvas, accent, muted, text, warn};
use crate::tui::animation::Pose;
use crate::tui::sheep::SheepFace;
use crate::tui::state::Accessory;

/// Renders the screen and publishes the hit map.
pub(crate) fn draw(screen: &Screen, area: Rect, buf: &mut Buffer) -> Vec<HitArea> {
    let mut hits = Vec::new();
    let palette = screen.palette;
    let unicode = screen.unicode;
    {
        let mut canvas = Canvas {
            buf: &mut *buf,
            area,
            palette,
            unicode,
        };
        canvas.fill();
        header(&mut canvas, screen);
    }
    let mut y = area.y + 2;
    if let Some(problem) = &screen.problem {
        let mut canvas = Canvas {
            buf: &mut *buf,
            area,
            palette,
            unicode,
        };
        let max_w = area.width.saturating_sub(4);
        canvas.put_clipped(area.x + 2, y, max_w, problem, warn(palette));
        hits.push(HitArea {
            rect: Rect::new(area.x + 2, y, max_w, 1),
            action: Action::ExplainProblem,
        });
        y += 1;
    }
    let body = Rect {
        x: area.x,
        y,
        width: area.width,
        height: area.bottom().saturating_sub(y).saturating_sub(2),
    };
    let mut canvas = Canvas {
        buf: &mut *buf,
        area,
        palette,
        unicode,
    };
    match screen.stage {
        Stage::Arriving | Stage::Welcome => welcome(&mut canvas, screen, body, &mut hits),
        Stage::CliSelect | Stage::Blocked | Stage::WaitingInput => {
            cli_screen(&mut canvas, screen, body, &mut hits)
        }
        Stage::Brain => brain(&mut canvas, screen, body, &mut hits),
        Stage::Activating => activation(&mut canvas, screen, body),
        _ => chat(&mut canvas, screen, body, &mut hits),
    }
    footer(&mut canvas, screen, &mut hits);
    if let Some(detail) = &screen.detail {
        hits.clear();
        overlay_detail(&mut canvas, screen, detail, &mut hits);
    }
    if let Some(picker) = &screen.picker {
        hits.clear();
        overlay_picker(&mut canvas, screen, picker.kind.clone(), &mut hits);
    }
    hits
}

fn header(canvas: &mut Canvas<'_>, screen: &Screen) {
    let palette = canvas.palette;
    canvas.put(
        canvas.area.x + 2,
        canvas.area.y,
        "sheeps · first run",
        accent(palette),
    );
    if let Some(counter) = screen.stage.counter() {
        let x = canvas
            .area
            .right()
            .saturating_sub(2 + counter.chars().count() as u16);
        canvas.put(x, canvas.area.y, counter, muted(palette));
    }
}

fn footer(canvas: &mut Canvas<'_>, screen: &Screen, hits: &mut Vec<HitArea>) {
    let palette = canvas.palette;
    let y = canvas.area.bottom().saturating_sub(1);
    let right_limit = canvas.area.right().saturating_sub(2);
    let hints = hints_for(screen.stage, screen.unicode);
    let mut x = canvas.area.x + 2;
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
        canvas.put_clipped(x, y, max_w, label, accent(palette));
        let visible_w = label_w.min(max_w);
        if let Some(action) = action {
            hits.push(HitArea {
                rect: Rect::new(x, y, visible_w, 1),
                action: action.clone(),
            });
        }
        x = x.saturating_add(label_w);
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
        Stage::Done => vec![("enter close", Some(Action::Done))],
        Stage::Failed => vec![
            ("enter back to the draft", None),
            ("esc exit", Some(Action::Done)),
        ],
    }
}

fn welcome(canvas: &mut Canvas<'_>, screen: &Screen, body: Rect, hits: &mut Vec<HitArea>) {
    let palette = canvas.palette;
    let frame = screen.arrival_frame();
    let bubble = super::chat::WELCOME;
    let typed: String = bubble.chars().take(frame.typed).collect();
    let base_y = if body.height >= 10 {
        body.y + 2
    } else {
        body.y
    };
    let sheep_x = body.x + 2 + frame.x;
    draw_sheep(
        canvas,
        Rect::new(sheep_x, base_y, 9, 5),
        frame.hop,
        Accessory::None,
        screen.unicode,
    );
    canvas.put(sheep_x + 1, base_y + 4, "bento", muted(palette));
    // Landed sheep occupies `body.x + 7..body.x + 15`; keep a 2-column gap.
    let bubble_x = body.x + 17;
    let bubble_max = canvas.area.right().saturating_sub(bubble_x + 2);
    canvas.put_clipped(bubble_x, base_y + 1, bubble_max, &typed, accent(palette));
    if typed.chars().count() == bubble.chars().count()
        && screen.arrival.motion_done(std::time::Instant::now())
    {
        canvas.put_clipped(
            bubble_x,
            base_y + 2,
            bubble_max,
            super::chat::welcome_subtitle(),
            muted(palette),
        );
        let y = base_y + 6;
        if y < body.bottom() {
            let mut x = body.x + 2;
            let right_limit = canvas.area.right().saturating_sub(2);
            for (label, action) in hints_for(Stage::Welcome, screen.unicode) {
                let Some(action) = action else {
                    continue;
                };
                if x > body.x + 2 {
                    if x.saturating_add(3) >= right_limit {
                        break;
                    }
                    canvas.put(x, y, " · ", muted(palette));
                    x += 3;
                }
                if x >= right_limit {
                    break;
                }
                let hovered = screen.hover.as_ref() == Some(&action);
                let width = canvas.button(x, y, label, action, hovered, hits);
                x += width;
            }
        }
    }
}

fn draw_sheep(canvas: &mut Canvas<'_>, rect: Rect, hop: u16, accessory: Accessory, unicode: bool) {
    let clipped = rect.intersection(canvas.area);
    if clipped.is_empty() {
        return;
    }
    let palette = canvas.palette;
    let face = SheepFace::new(palette, accessory, unicode).pose(Pose {
        hop: hop as u8,
        ..Pose::default()
    });
    face.render(clipped, canvas.buf);
}

fn cli_screen(canvas: &mut Canvas<'_>, screen: &Screen, body: Rect, hits: &mut Vec<HitArea>) {
    let palette = canvas.palette;
    let right_limit = canvas.area.right().saturating_sub(2);
    let inner_w = body.width.saturating_sub(4);
    let mut y = body.y;
    match screen.stage {
        Stage::Blocked => {
            canvas.put_clipped(body.x + 2, y, inner_w, "what to install", accent(palette));
            y += 2;
            let wrap_w = body.width.saturating_sub(6).max(16) as usize;
            let max_y = body.bottom().saturating_sub(2);
            for raw in super::persist::missing_lines(&screen.report) {
                for line in wrap(&raw, wrap_w) {
                    if y >= max_y {
                        break;
                    }
                    canvas.put_clipped(
                        body.x + 4,
                        y,
                        right_limit.saturating_sub(body.x + 4),
                        &line,
                        text(palette),
                    );
                    y += 1;
                }
            }
            if y + 1 < body.bottom() {
                canvas.put_clipped(
                    body.x + 2,
                    y + 1,
                    inner_w,
                    "install one of these clis, then press r",
                    muted(palette),
                );
            }
            return;
        }
        Stage::WaitingInput => {
            canvas.put_clipped(
                body.x + 2,
                y,
                inner_w,
                "log in to a supported cli",
                accent(palette),
            );
            y += 2;
            let wrap_w = body.width.saturating_sub(6).max(16) as usize;
            let max_y = body.bottom().saturating_sub(2);
            for raw in super::persist::login_lines(&screen.report) {
                for line in wrap(&raw, wrap_w) {
                    if y >= max_y {
                        break;
                    }
                    canvas.put_clipped(
                        body.x + 4,
                        y,
                        right_limit.saturating_sub(body.x + 4),
                        &line,
                        text(palette),
                    );
                    y += 1;
                }
            }
            if y + 1 < body.bottom() {
                canvas.put_clipped(
                    body.x + 2,
                    y + 1,
                    inner_w,
                    "then press r to rescan; sheeps never starts a login for you",
                    muted(palette),
                );
            }
            return;
        }
        _ => {}
    }
    canvas.put_clipped(
        body.x + 2,
        y,
        inner_w,
        super::chat::CLI_QUESTION,
        text(palette),
    );
    y += 2;
    let engines = screen.cli_engines();
    let recommended = screen.report.recommended_id();
    let max_rows = super::model::CLI_VISIBLE.min(body.height.saturating_sub(5).max(1) as usize);
    let visible = engines
        .iter()
        .enumerate()
        .skip(screen.cli_scroll)
        .take(max_rows);
    for (index, engine) in visible {
        let selected = index == screen.cli_selected;
        let marker = if selected { "▸ " } else { "  " };
        let style = if selected {
            accent(palette).add_modifier(Modifier::BOLD)
        } else {
            text(palette)
        };
        canvas.put(body.x + 2, y, marker, accent(palette));
        canvas.put(body.x + 4, y, engine.id(), style);
        let evidence = screen.cli_evidence(engine, recommended == Some(engine.id()));
        let column = body.x + 4 + 12;
        canvas.put_clipped(
            column,
            y,
            right_limit.saturating_sub(column),
            &evidence,
            muted(palette),
        );
        hits.push(HitArea {
            rect: Rect::new(body.x + 2, y, inner_w, 1),
            action: Action::CliRow(index),
        });
        y += 1;
    }
    let hint_y = body.bottom().saturating_sub(2);
    if hint_y > y {
        canvas.put_clipped(
            body.x + 2,
            hint_y,
            inner_w,
            "not listed? log in to a supported cli and press r.",
            muted(palette),
        );
    }
    if let Some(toast) = &screen.toast {
        let toast_y = hint_y.saturating_sub(1);
        if toast_y > y {
            canvas.put_clipped(body.x + 2, toast_y, inner_w, toast, muted(palette));
        }
    }
}

fn brain(canvas: &mut Canvas<'_>, screen: &Screen, body: Rect, hits: &mut Vec<HitArea>) {
    let palette = canvas.palette;
    let right_limit = canvas.area.right().saturating_sub(2);
    let inner_w = body.width.saturating_sub(4);
    let engine = screen.engine.as_deref().unwrap_or("this cli");
    let line = format!("{engine} is my brain. pick a model for each size of task.");
    canvas.put_clipped(body.x + 2, body.y, inner_w, &line, text(palette));
    let mut y = body.y + 2;
    for (index, tier) in TIERS.iter().enumerate() {
        let focused = index == screen.brain_focus;
        let marker = if focused { "▸ " } else { "  " };
        canvas.put(body.x + 2, y, marker, accent(palette));
        canvas.put(
            body.x + 4,
            y,
            tier.as_str(),
            if focused {
                accent(palette)
            } else {
                text(palette)
            },
        );
        let value = format!(" [{}]", screen.plan.get(*tier).unwrap_or("cli default"));
        let value_x = body.x + 4 + 10;
        let value_max = right_limit.saturating_sub(value_x);
        canvas.put_clipped(
            value_x,
            y,
            value_max,
            &value,
            if focused {
                accent(palette)
            } else {
                text(palette)
            },
        );
        let hint_x = value_x.saturating_add(value.chars().count() as u16 + 1);
        if hint_x < right_limit {
            canvas.put_clipped(
                hint_x,
                y,
                right_limit.saturating_sub(hint_x),
                tier.hint(),
                muted(palette),
            );
        }
        hits.push(HitArea {
            rect: Rect::new(body.x + 2, y, inner_w, 1),
            action: Action::Tier(*tier),
        });
        y += 1;
    }
    let focused = screen.brain_focus == 3;
    let marker = if focused { "▸ " } else { "  " };
    canvas.put(body.x + 2, y, marker, accent(palette));
    canvas.put(
        body.x + 4,
        y,
        "fallback",
        if focused {
            accent(palette)
        } else {
            text(palette)
        },
    );
    let value = format!(" [{}]", screen.fallback.as_deref().unwrap_or("no fallback"));
    let value_x = body.x + 4 + 10;
    let value_max = right_limit.saturating_sub(value_x);
    canvas.put_clipped(
        value_x,
        y,
        value_max,
        &value,
        if focused {
            accent(palette)
        } else {
            text(palette)
        },
    );
    let hint_x = value_x.saturating_add(value.chars().count() as u16 + 1);
    if hint_x < right_limit {
        canvas.put_clipped(
            hint_x,
            y,
            right_limit.saturating_sub(hint_x),
            if screen.fallback.is_some() {
                "another authenticated cli"
            } else {
                "no fallback cli available"
            },
            muted(palette),
        );
    }
    hits.push(HitArea {
        rect: Rect::new(body.x + 2, y, inner_w, 1),
        action: Action::FallbackRow,
    });
    y += 2;
    if screen.degraded_models && y < body.bottom() {
        canvas.put_clipped(
            body.x + 2,
            y,
            inner_w,
            "using cli default for every task",
            warn(palette),
        );
        y += 1;
    }
    if let Some(toast) = &screen.toast
        && y < body.bottom()
    {
        canvas.put_clipped(body.x + 2, y, inner_w, toast, muted(palette));
    }
}

fn activation(canvas: &mut Canvas<'_>, screen: &Screen, body: Rect) {
    let palette = canvas.palette;
    let right_limit = canvas.area.right().saturating_sub(2);
    let engine = screen.engine.as_deref().unwrap_or("cli");
    draw_sheep(
        canvas,
        Rect::new(body.x + 4, body.y, 9, 5),
        0,
        Accessory::Crown,
        screen.unicode,
    );
    let text_x = body.x + 15;
    let text_max = right_limit.saturating_sub(text_x);
    canvas.put_clipped(
        text_x,
        body.y + 1,
        text_max,
        "bento is awake",
        accent(palette),
    );
    let fallback = screen.fallback.as_deref().unwrap_or("no fallback");
    let detail = format!(
        "{} · {} · fallback {}",
        engine,
        screen.plan.medium.as_deref().unwrap_or("cli default"),
        fallback
    );
    canvas.put_clipped(text_x, body.y + 2, text_max, &detail, muted(palette));
    canvas.put_clipped(
        body.x + 4,
        body.y + 5,
        right_limit.saturating_sub(body.x + 4),
        "opening the team chat...",
        muted(palette),
    );
}

fn chat(canvas: &mut Canvas<'_>, screen: &Screen, body: Rect, hits: &mut Vec<HitArea>) {
    let palette = canvas.palette;
    let top = body.y;
    let width = body.width.saturating_sub(4).max(20) as usize;
    // Interaction block is anchored above the footer, with one source of
    // truth for its height.
    let metrics = CardMetrics::for_screen(screen);
    let bottom = body.bottom();
    let interaction_top = bottom.saturating_sub(metrics.total() + 1);
    let timeline_bottom = interaction_top.saturating_sub(1);
    let height = timeline_bottom.saturating_sub(top) as usize;
    let lines = message_lines(&screen.messages, width);
    let skip = lines
        .len()
        .saturating_sub(height.saturating_add(screen.timeline_scroll.min(lines.len())));
    let visible = lines.iter().skip(skip).take(height);
    for (y, (line, speaker)) in (top..).zip(visible) {
        let style = match *speaker {
            SpeakerStyle::Bento => text(palette),
            SpeakerStyle::Human => muted(palette),
            SpeakerStyle::System => warn(palette),
        };
        canvas.put(body.x + 2, y, line, style);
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
        composer(
            canvas,
            screen,
            body.x + 2,
            bottom.saturating_sub(2),
            width,
            hits,
        );
    } else if screen.stage == Stage::Confirming {
        canvas.put_clipped(
            body.x + 2,
            bottom.saturating_sub(1),
            width as u16,
            "nothing is created until you accept",
            muted(palette),
        );
    }
}

#[derive(Clone, Copy)]
enum SpeakerStyle {
    Bento,
    Human,
    System,
}

fn message_lines(messages: &[Message], width: usize) -> Vec<(String, SpeakerStyle)> {
    let mut out = Vec::new();
    for message in messages {
        let prefix = message.prefix();
        let style = match message.speaker {
            super::chat::Speaker::Bento => SpeakerStyle::Bento,
            super::chat::Speaker::Human => SpeakerStyle::Human,
            super::chat::Speaker::System => SpeakerStyle::System,
        };
        let indent = " ".repeat(prefix.chars().count());
        let mut first = true;
        for raw in message.text.split('\n') {
            for (index, line) in wrap(raw, width.saturating_sub(prefix.chars().count()))
                .iter()
                .enumerate()
            {
                let text = if first && index == 0 {
                    format!("{prefix}{line}")
                } else {
                    format!("{indent}{line}")
                };
                out.push((text, style));
            }
            first = false;
        }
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
