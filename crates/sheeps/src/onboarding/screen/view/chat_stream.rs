//! Conversational team-setup timeline, interaction cards, and text wrapping.

use ratatui::layout::Rect;

use super::super::cards::{
    CardMetrics, bots_options, composer, confirm_card, proposal_card, sheep_options,
};
use super::super::chat::{BOTS_QUESTION, Message, SUGGESTION, Speaker, TEAM_PROMPT};
use super::super::model::{HitArea, Screen, Stage};
use super::super::paint::{
    Canvas, accent, accent_bold, muted, panel_accent_bold, panel_ink, text, text_bold, warn,
    warn_bold,
};
use super::chrome::bento_companion;
use crate::text_editor::DEFAULT_MAX_VISIBLE_ROWS;

fn chat_phase_copy(screen: &Screen) -> (&'static str, &'static str, &'static str) {
    match screen.stage {
        Stage::TeamChat => (
            "step 3 of 3 · flock setup",
            TEAM_PROMPT,
            "describe your project in one line to generate a local flock draft.",
        ),
        Stage::Adjusting => (
            "step 3 of 3 · adjusting",
            "what should i change?",
            "name a workspace, channel or sheep · press enter to update.",
        ),
        Stage::Proposal => (
            "step 3 of 3 · suggestion",
            SUGGESTION,
            "press a to create, e to adjust, m for model, or tab to pick a sheep.",
        ),
        Stage::BotsTalk => (
            "step 3 of 3 · collaboration",
            BOTS_QUESTION,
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

pub(super) fn chat(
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

pub(in super::super) fn wrap(text: &str, width: usize) -> Vec<String> {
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
