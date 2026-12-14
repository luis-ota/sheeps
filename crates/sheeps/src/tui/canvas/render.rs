//! Drawing for the canvas overlay.
//!
//! Geometry, pose and particle positions are integer arithmetic and never
//! allocate. Every time-based value comes from the canvas clock, which stops
//! while paused, so a paused canvas draws identical frames. Labels from the
//! snapshot pass through `sanitize::text`. The header, the footer and the
//! activity lines build short strings per frame; hit areas carry the sheep's
//! index in the snapshot, not its id.

use std::time::{Duration, Instant};

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::Span;
use ratatui::widgets::{Clear, Widget};

use super::layout::{Layout, Pasture, TILE_W, Tile};
use super::{CanvasState, Endpoint, MessageEvent, PulseKind, bot_of, motion};
use crate::sanitize;
use crate::tui::animation::Pose;
use crate::tui::input::{HitArea, HitLayer, HitTarget};
use crate::tui::sheep::SheepFace;
use crate::tui::state::{Accessory, BotId, BotStatus, BotView, Snapshot};
use crate::tui::theme::Palette;

/// Smallest canvas that still shows a pasture, a tile and the footer.
const MIN_WIDTH: u16 = 24;
const MIN_HEIGHT: u16 = 8;
/// Face inset from the tile's left edge, so it lines up with the text column.
const FACE_DX: u16 = 2;
const FACE_ROWS: u16 = 5;
const TEXT_DX: u16 = 2;
const TEXT_W: u16 = TILE_W - TEXT_DX;
const NAME_W: u16 = TILE_W - 4;
/// Face-centre offset used as the anchor for message routes.
const ANCHOR_DX: u16 = 5;
const ANCHOR_DY: u16 = 2;
const CLOSE_LABEL: &str = " [esc close] ";

/// Read-only inputs of one frame: colours and capabilities from the TUI, and
/// the real time used to read the canvas clock.
#[derive(Debug, Clone, Copy)]
pub struct Look {
    pub palette: Palette,
    pub unicode: bool,
    pub motion: bool,
    pub now: Instant,
}

#[derive(Clone, Copy)]
struct Ctx {
    palette: Palette,
    unicode: bool,
    motion: bool,
    elapsed: u64,
    selected: Option<BotId>,
}

/// Draws the canvas into `area`, registering click targets in `hits`.
pub fn draw(
    canvas: &mut CanvasState,
    snapshot: &Snapshot,
    look: Look,
    hover: Option<&HitTarget>,
    area: Rect,
    buf: &mut Buffer,
    hits: &mut Vec<HitArea>,
) {
    let palette = look.palette;
    Clear.render(area, buf);
    buf.set_style(area, palette.base());
    // Covers the whole overlay so clicks never reach the screen underneath.
    hits.push(HitArea {
        rect: area,
        target: HitTarget::CanvasBackground,
        layer: HitLayer::Overlay,
    });
    if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
        buf.set_stringn(
            area.x,
            area.y,
            "resize to at least 24x8",
            usize::from(area.width),
            palette.muted(),
        );
        return;
    }

    let header = Rect::new(area.x, area.y, area.width, 1);
    let view = Rect::new(
        area.x,
        area.y.saturating_add(1),
        area.width,
        area.height - 3,
    );
    let footer = Rect::new(area.x, area.bottom() - 2, area.width, 2);
    canvas.view_height = view.height;
    canvas.view_width = view.width;
    canvas.ensure_layout(snapshot, view.width);
    canvas.prune(look.now);
    let content_height = canvas
        .layout
        .as_ref()
        .map_or(0, |layout| layout.content_height);
    let max_scroll = content_height.saturating_sub(view.height);
    canvas.scroll = canvas.scroll.min(max_scroll);
    if canvas.follow {
        canvas.follow = false;
        if let Some(rect) = selected_rect(canvas, snapshot) {
            canvas.scroll = follow_scroll(canvas.scroll, rect, view.height).min(max_scroll);
        }
    }

    draw_header(buf, header, snapshot, canvas, look, hits);
    let Some(layout) = canvas.layout.as_ref() else {
        return;
    };
    let clock = canvas.clock(look.now);
    let ctx = Ctx {
        palette,
        unicode: look.unicode,
        motion: look.motion,
        elapsed: millis(clock),
        selected: canvas.selected,
    };
    let mut painter = Painter {
        buf: &mut *buf,
        view,
        scroll: canvas.scroll,
        unicode: look.unicode,
    };
    for pasture in &layout.pastures {
        draw_pasture(&mut painter, pasture, &ctx);
    }
    for pulse in &canvas.pulses {
        let (Some(from), Some(to)) = (
            anchor(layout, snapshot, pulse.event.from),
            anchor(layout, snapshot, pulse.event.to),
        ) else {
            continue;
        };
        let style = route_style(&ctx, pulse.event);
        draw_route(&mut painter, from, to, style, ctx.unicode);
    }
    for tile in &layout.tiles {
        draw_tile(&mut painter, tile, snapshot, &ctx, hits);
    }
    if snapshot.bots.is_empty() {
        draw_empty_tip(&mut painter, layout, &ctx);
    }
    if ctx.motion {
        for pulse in &canvas.pulses {
            let (Some(from), Some(to)) = (
                anchor(layout, snapshot, pulse.event.from),
                anchor(layout, snapshot, pulse.event.to),
            ) else {
                continue;
            };
            let length = motion::route_len(from, to);
            let since = millis(clock.saturating_sub(pulse.started));
            let (x, y) = motion::route_cell(from, to, motion::particle_index(since, length));
            let glyph = match (pulse.event.gate, ctx.unicode) {
                (true, true) => '◆',
                (true, false) => '#',
                (false, true) => '●',
                (false, false) => '*',
            };
            let style = Style::new()
                .fg(route_color(&ctx, pulse.event))
                .add_modifier(Modifier::BOLD);
            painter.cell(x, y, glyph, style);
        }
    }
    draw_footer(buf, footer, snapshot, canvas, hover, &ctx);
}

fn draw_header(
    buf: &mut Buffer,
    header: Rect,
    snapshot: &Snapshot,
    canvas: &CanvasState,
    look: Look,
    hits: &mut Vec<HitArea>,
) {
    let p = look.palette;
    buf.set_style(header, p.panel());
    let sep = if look.unicode { " · " } else { " - " };
    let pastures = canvas
        .layout
        .as_ref()
        .map_or(0, |layout| layout.pastures.len().saturating_sub(1));
    let pasture_word = if pastures == 1 { "pasture" } else { "pastures" };
    let title = format!(
        " canvas{sep}{} sheep{sep}{pastures} {pasture_word}",
        snapshot.bots.len()
    );
    buf.set_stringn(
        header.x,
        header.y,
        &title,
        usize::from(header.width),
        Style::new().fg(p.mint).add_modifier(Modifier::BOLD),
    );
    let width = u16::try_from(CLOSE_LABEL.len()).unwrap_or(0);
    if header.width > width {
        let x = header.right() - width;
        buf.set_stringn(x, header.y, CLOSE_LABEL, usize::from(width), p.muted());
        hits.push(HitArea {
            rect: Rect::new(x, header.y, width, 1),
            target: HitTarget::OverlayBackdrop,
            layer: HitLayer::Overlay,
        });
    }
}

fn draw_footer(
    buf: &mut Buffer,
    footer: Rect,
    snapshot: &Snapshot,
    canvas: &CanvasState,
    hover: Option<&HitTarget>,
    ctx: &Ctx,
) {
    let p = ctx.palette;
    let sep = if ctx.unicode { " · " } else { " - " };
    let hovered = match hover {
        Some(HitTarget::CanvasSheep { index }) => snapshot.bots.get(*index),
        _ => None,
    };
    let focused = hovered.or_else(|| {
        canvas
            .selected
            .and_then(|id| snapshot.bots.iter().find(|bot| bot.id == id))
    });
    let tip = sanitize::text(&match focused {
        Some(bot) => format!(
            "{}{sep}{}{sep}{}",
            bot.name.to_lowercase(),
            bot.status.label(),
            bot.task
        ),
        None => "no sheep selected".to_owned(),
    });
    buf.set_style(footer, p.panel());
    buf.set_stringn(
        footer.x,
        footer.y,
        &tip,
        usize::from(footer.width),
        Style::new().fg(p.ink),
    );
    let keys = if ctx.unicode {
        "←↑↓→ move · enter open · a attach · space pause · esc close"
    } else {
        "arrows move - enter open - a attach - space pause - esc close"
    };
    let mut line = String::from(keys);
    if canvas.paused {
        line.push_str(sep);
        line.push_str("paused");
    }
    buf.set_stringn(
        footer.x,
        footer.y.saturating_add(1),
        &line,
        usize::from(footer.width),
        p.muted(),
    );
}

/// Painter maps canvas coordinates to screen cells, honouring the scroll
/// offset and clipping to the viewport. Nothing is written outside it.
struct Painter<'a> {
    buf: &'a mut Buffer,
    view: Rect,
    scroll: u16,
    unicode: bool,
}

impl Painter<'_> {
    fn screen(&self, cx: u16, cy: u16) -> Option<Position> {
        if cx >= self.view.width {
            return None;
        }
        let rel = cy.checked_sub(self.scroll)?;
        if rel >= self.view.height {
            return None;
        }
        Some(Position::new(
            self.view.x.saturating_add(cx),
            self.view.y.saturating_add(rel),
        ))
    }

    fn cell(&mut self, cx: u16, cy: u16, glyph: char, style: Style) {
        let Some(pos) = self.screen(cx, cy) else {
            return;
        };
        if let Some(cell) = self.buf.cell_mut(pos) {
            cell.set_char(glyph);
            cell.set_style(style);
        }
    }

    fn text(&mut self, cx: u16, cy: u16, max: u16, text: &str, style: Style) {
        let Some(pos) = self.screen(cx, cy) else {
            return;
        };
        let room = self.view.right().saturating_sub(pos.x).min(max);
        if room == 0 {
            return;
        }
        let clipped = truncate_display_width_with_mode(text, usize::from(room), self.unicode);
        self.buf
            .set_stringn(pos.x, pos.y, clipped, usize::from(room), style);
    }

    /// `true` when the whole rectangle is inside the viewport vertically.
    fn fully_visible(&self, rect: Rect) -> bool {
        let limit = u32::from(self.scroll) + u32::from(self.view.height);
        rect.y >= self.scroll && u32::from(rect.y) + u32::from(rect.height) <= limit
    }

    /// The part of a canvas rectangle that is on screen, in canvas coordinates.
    fn visible_part(&self, rect: Rect) -> Option<Rect> {
        let top = rect.y.max(self.scroll);
        let limit = u32::from(self.scroll) + u32::from(self.view.height);
        let bottom = (u32::from(rect.y) + u32::from(rect.height)).min(limit);
        if bottom <= u32::from(top) {
            return None;
        }
        let height = u16::try_from(bottom - u32::from(top)).unwrap_or(0);
        Some(Rect::new(rect.x, top, rect.width, height))
    }

    /// Screen rectangle of a canvas rectangle that starts inside the viewport.
    fn to_screen(&self, rect: Rect) -> Rect {
        let rel = rect.y.saturating_sub(self.scroll);
        Rect::new(
            self.view.x.saturating_add(rect.x),
            self.view.y.saturating_add(rel),
            rect.width,
            rect.height,
        )
        .intersection(self.view)
    }
}

fn draw_pasture(painter: &mut Painter, pasture: &Pasture, ctx: &Ctx) {
    let rect = pasture.rect;
    if rect.width < 2 || rect.height < 2 {
        return;
    }
    let (horizontal, vertical, corners) = if ctx.unicode {
        ('─', '│', ['┌', '┐', '└', '┘'])
    } else {
        ('-', '|', ['+', '+', '+', '+'])
    };
    let border = Style::new().fg(ctx.palette.border);
    let right = rect.x.saturating_add(rect.width - 1);
    let bottom = rect.y.saturating_add(rect.height - 1);
    for x in rect.x.saturating_add(1)..right {
        painter.cell(x, rect.y, horizontal, border);
        painter.cell(x, bottom, horizontal, border);
    }
    for y in rect.y.saturating_add(1)..bottom {
        painter.cell(rect.x, y, vertical, border);
        painter.cell(right, y, vertical, border);
    }
    painter.cell(rect.x, rect.y, corners[0], border);
    painter.cell(right, rect.y, corners[1], border);
    painter.cell(rect.x, bottom, corners[2], border);
    painter.cell(right, bottom, corners[3], border);
    painter.text(
        rect.x.saturating_add(2),
        rect.y,
        rect.width.saturating_sub(4),
        &pasture.label,
        Style::new().fg(ctx.palette.muted),
    );
}

fn draw_tile(
    painter: &mut Painter,
    tile: &Tile,
    snapshot: &Snapshot,
    ctx: &Ctx,
    hits: &mut Vec<HitArea>,
) {
    let p = ctx.palette;
    let face_content = Rect::new(
        tile.rect.x.saturating_add(FACE_DX),
        tile.rect.y,
        TILE_W - FACE_DX,
        FACE_ROWS,
    );
    let text_x = tile.rect.x.saturating_add(TEXT_DX);
    let name_y = tile.rect.y.saturating_add(FACE_ROWS);
    let badge_y = name_y.saturating_add(1);
    let activity_y = badge_y.saturating_add(1);

    let Some(bot_index) = tile.bot else {
        // The foreman: bento wears a crown and has no status of its own.
        draw_face(
            painter,
            face_content,
            Accessory::Crown,
            Pose::default(),
            ctx,
        );
        let activity = if snapshot.bots.is_empty() {
            "no sheep yet"
        } else {
            "your team"
        };
        painter.text(
            text_x,
            name_y,
            NAME_W,
            &tile.label,
            Style::new().fg(p.ink).add_modifier(Modifier::BOLD),
        );
        painter.text(
            text_x,
            badge_y,
            TEXT_W,
            "foreman",
            Style::new().fg(p.lavender),
        );
        painter.text(
            text_x,
            activity_y,
            TEXT_W,
            activity,
            Style::new().fg(p.muted),
        );
        return;
    };
    let Some(bot) = bot_of(tile, snapshot) else {
        return;
    };
    let gated = bot.approval.is_some() || bot.status == BotStatus::Blocked;
    let selected = ctx.selected == Some(bot.id);
    let pose = motion::pose_for(
        bot.status,
        u64::try_from(bot_index).unwrap_or(0),
        ctx.elapsed,
        ctx.motion,
    );
    draw_face(painter, face_content, bot.accessory, pose, ctx);

    let status_color = p.status_color(bot.status);
    let name_style = if gated {
        Style::new().fg(p.honey).add_modifier(Modifier::BOLD)
    } else if selected {
        Style::new().fg(p.ink).add_modifier(Modifier::BOLD)
    } else {
        Style::new().fg(p.ink)
    };
    let caret = match (selected, ctx.unicode) {
        (true, true) => "›",
        (true, false) => ">",
        (false, _) => " ",
    };
    painter.text(
        tile.rect.x,
        name_y,
        1,
        caret,
        Style::new().fg(p.mint).add_modifier(Modifier::BOLD),
    );
    painter.text(
        text_x,
        name_y,
        1,
        bot.status.marker(ctx.unicode),
        Style::new().fg(status_color).add_modifier(Modifier::BOLD),
    );
    painter.text(
        text_x.saturating_add(2),
        name_y,
        NAME_W,
        &tile.label,
        name_style,
    );
    painter.text(
        text_x,
        badge_y,
        TEXT_W,
        bot.status.label(),
        Style::new().fg(status_color).add_modifier(Modifier::BOLD),
    );
    let (activity, activity_style) = activity_of(bot, p, gated);
    let activity = sanitize::text(activity);
    painter.text(text_x, activity_y, TEXT_W, &activity, activity_style);

    if let Some(visible) = painter.visible_part(tile.rect) {
        let rect = painter.to_screen(visible);
        if !rect.is_empty() {
            hits.push(HitArea {
                rect,
                target: HitTarget::CanvasSheep { index: bot_index },
                layer: HitLayer::Overlay,
            });
        }
    }
}

fn activity_of(bot: &BotView, palette: Palette, gated: bool) -> (&str, Style) {
    match &bot.approval {
        Some(approval) => (approval.action.as_str(), Style::new().fg(palette.honey)),
        None if gated => (bot.task.as_str(), Style::new().fg(palette.honey)),
        None => (bot.task.as_str(), Style::new().fg(palette.muted)),
    }
}

fn draw_face(
    painter: &mut Painter,
    face_content: Rect,
    accessory: Accessory,
    pose: Pose,
    ctx: &Ctx,
) {
    if !painter.fully_visible(face_content) {
        return;
    }
    let screen = painter.to_screen(face_content);
    if screen.is_empty() {
        return;
    }
    SheepFace::new(ctx.palette, accessory, ctx.unicode)
        .pose(pose)
        .render(screen, &mut *painter.buf);
}

fn draw_empty_tip(painter: &mut Painter, layout: &Layout, ctx: &Ctx) {
    let y = layout.content_height.saturating_add(1);
    let width = painter.view.width.saturating_sub(2);
    painter.text(
        1,
        y,
        width,
        "no sheep grazing yet",
        Style::new()
            .fg(ctx.palette.honey)
            .add_modifier(Modifier::BOLD),
    );
    painter.text(
        1,
        y.saturating_add(1),
        width,
        "ctrl+k opens the palette and every command",
        Style::new().fg(ctx.palette.muted),
    );
}

/// Draws the route from `from` to `to`: horizontal first, then vertical, with
/// a corner where the two legs meet.
fn draw_route(
    painter: &mut Painter,
    from: (u16, u16),
    to: (u16, u16),
    style: Style,
    unicode: bool,
) {
    let (ax, ay) = from;
    let (bx, by) = to;
    let (horizontal, vertical) = if unicode { ('─', '│') } else { ('-', '|') };
    for x in ax.min(bx)..=ax.max(bx) {
        painter.cell(x, ay, horizontal, style);
    }
    for y in ay.min(by)..=ay.max(by) {
        painter.cell(bx, y, vertical, style);
    }
    if ax != bx && ay != by {
        let from_west = bx > ax;
        let goes_south = by > ay;
        let corner = match (unicode, from_west, goes_south) {
            (true, true, true) => '┐',
            (true, true, false) => '┘',
            (true, false, true) => '┌',
            (true, false, false) => '└',
            (false, _, _) => '+',
        };
        painter.cell(bx, ay, corner, style);
    }
}

/// Face-centre anchor of an endpoint, or `None` when it is not on the canvas.
fn anchor(layout: &Layout, snapshot: &Snapshot, endpoint: Endpoint) -> Option<(u16, u16)> {
    let tile = layout.tiles.iter().find(|tile| match endpoint {
        Endpoint::Foreman => tile.bot.is_none(),
        Endpoint::Sheep(id) => bot_of(tile, snapshot).is_some_and(|bot| bot.id == id),
    })?;
    Some((
        tile.rect.x.saturating_add(FACE_DX + ANCHOR_DX),
        tile.rect.y.saturating_add(ANCHOR_DY),
    ))
}

fn route_color(ctx: &Ctx, event: MessageEvent) -> ratatui::style::Color {
    match event.kind() {
        PulseKind::Gate => ctx.palette.honey,
        PulseKind::SheepToSheep => ctx.palette.lavender,
        PulseKind::Sheep | PulseKind::Human => ctx.palette.mint,
    }
}

fn route_style(ctx: &Ctx, event: MessageEvent) -> Style {
    let color = match event.kind() {
        PulseKind::Gate => ctx.palette.honey,
        PulseKind::SheepToSheep => ctx.palette.lavender,
        PulseKind::Sheep => ctx.palette.mint,
        PulseKind::Human => ctx.palette.ink,
    };
    Style::new().fg(color)
}

pub(super) fn display_width(text: &str) -> usize {
    Span::raw(text).width()
}

pub(super) fn truncate_display_width(text: &str, max_cols: usize) -> String {
    truncate_display_width_with_mode(text, max_cols, true)
}

fn truncate_display_width_with_mode(text: &str, max_cols: usize, unicode: bool) -> String {
    if max_cols == 0 {
        return String::new();
    }
    if display_width(text) <= max_cols {
        return text.to_owned();
    }
    let ellipsis = if unicode {
        "…"
    } else if max_cols >= 4 {
        "..."
    } else {
        "."
    };
    let ellipsis_width = display_width(ellipsis);
    let mut out = String::new();
    let mut used = 0usize;
    let budget = if max_cols >= 2 && max_cols > ellipsis_width {
        max_cols - ellipsis_width
    } else if max_cols >= 2 {
        0
    } else {
        max_cols
    };
    let mut buf = [0u8; 4];
    for ch in text.chars() {
        let encoded: &str = ch.encode_utf8(&mut buf);
        let ch_width = Span::raw(encoded).width();
        if used + ch_width > budget {
            break;
        }
        out.push(ch);
        used += ch_width;
    }
    if max_cols >= 2 && used + ellipsis_width <= max_cols {
        out.push_str(ellipsis);
    }
    out
}

fn selected_rect(canvas: &CanvasState, snapshot: &Snapshot) -> Option<Rect> {
    let layout = canvas.layout.as_ref()?;
    layout
        .tiles
        .iter()
        .find(|tile| bot_of(tile, snapshot).is_some_and(|bot| Some(bot.id) == canvas.selected))
        .map(|tile| tile.rect)
}

/// Scroll offset that keeps `rect` inside a viewport of `view_height` rows,
/// moving as little as possible.
fn follow_scroll(scroll: u16, rect: Rect, view_height: u16) -> u16 {
    if rect.y < scroll {
        return rect.y;
    }
    let bottom = u32::from(rect.y) + u32::from(rect.height);
    let limit = u32::from(scroll) + u32::from(view_height);
    if bottom > limit {
        return u16::try_from(bottom - u32::from(view_height)).unwrap_or(u16::MAX);
    }
    scroll
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}
