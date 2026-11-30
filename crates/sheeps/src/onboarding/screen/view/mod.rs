//! Rendering for the onboarding screen.
//!
//! Everything is drawn directly into the Ratatui buffer so each clickable
//! area matches exactly what the human sees. The layout centers cleanly on
//! wide terminals and fits crisply at 80x24, with and without color and
//! without ornamental unicode.

mod chat_stream;
mod chrome;
mod cli_brain;
mod stages;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::cards::{overlay_detail, overlay_picker};
use super::model::{Action, FrameLayout, HitArea, Screen, Stage};
use super::paint::{Canvas, selection_colors, warn_bold};

pub(super) use chat_stream::wrap;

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
    chrome::header(&mut canvas, screen, shell);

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
        Stage::Arriving | Stage::Welcome => stages::welcome(&mut canvas, screen, body, &mut hits),
        Stage::CliSelect | Stage::Blocked | Stage::WaitingInput => {
            cli_brain::cli_screen(&mut canvas, screen, body, &mut hits)
        }
        Stage::Brain => cli_brain::brain(&mut canvas, screen, body, &mut hits),
        Stage::Activating => stages::activation(&mut canvas, screen, body),
        Stage::Done => stages::done_screen(&mut canvas, screen, body, &mut hits),
        Stage::Failed => stages::failed_screen(&mut canvas, screen, body, &mut hits),
        _ => {
            let (outer, inner) = chat_stream::chat(&mut canvas, screen, body, &mut hits);
            composer_rect = outer;
            composer_text_rect = inner;
        }
    }
    chrome::footer(&mut canvas, screen, shell, &mut hits);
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

#[cfg(test)]
#[path = "../view_tests.rs"]
mod tests;
