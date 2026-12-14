//! Canvas: a full-screen view of the real sheep, grouped into pastures.
//!
//! The canvas reads the same `Snapshot` the rest of the TUI uses. Pastures are
//! workspaces, sheep are the real bots, and gates are bots whose real state
//! carries an approval. Messages between sheep (and with the foreman bento)
//! come from `RuntimePort::drain_message_events`; until a runtime implements
//! that port the canvas draws no message lines at all.
//!
//! Motion runs on the canvas clock, not on frames. The clock stops while the
//! canvas is paused and resumes without a jump, so a paused canvas draws the
//! same frame every time and asks for no frames at all.

mod input;
mod layout;
mod motion;
mod render;
#[cfg(test)]
mod tests;

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use ratatui::layout::Rect;

pub use render::{Look, draw};

use super::state::{BotId, BotView, Snapshot};
use layout::Layout;

/// Spacing between frames while something moves: about 16 fps, well inside
/// the 16 ms render budget and far below what a terminal can repaint.
pub const FRAME_INTERVAL: Duration = Duration::from_millis(60);

/// Upper bound for in-flight pulses. Older pulses are dropped first, so a
/// burst of messages can never grow the canvas without limit.
const MAX_PULSES: usize = 32;

/// Who sent or receives a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Endpoint {
    /// The foreman, bento.
    Foreman,
    Sheep(BotId),
}

/// Pulse classification derived from endpoints and gate flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PulseKind {
    Human,
    Sheep,
    SheepToSheep,
    Gate,
}

/// A message travelling between two endpoints. `gate` marks a request for a
/// human decision; those pulses are drawn in the honey accent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MessageEvent {
    pub from: Endpoint,
    pub to: Endpoint,
    pub gate: bool,
}

impl MessageEvent {
    pub fn kind(self) -> PulseKind {
        if self.gate {
            PulseKind::Gate
        } else if matches!(
            (self.from, self.to),
            (Endpoint::Sheep(_), Endpoint::Sheep(_))
        ) {
            PulseKind::SheepToSheep
        } else if matches!(
            (self.from, self.to),
            (Endpoint::Sheep(_), Endpoint::Foreman)
        ) {
            PulseKind::Sheep
        } else {
            PulseKind::Human
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Debug, Clone, Copy)]
struct Pulse {
    event: MessageEvent,
    /// Canvas-clock time at which the message was sent.
    started: Duration,
}

/// Canvas state that outlives a single frame: selection, scroll, pause, the
/// placement cache, the canvas clock and the message pulses in flight.
#[derive(Debug)]
pub struct CanvasState {
    pub selected: Option<BotId>,
    pub paused: bool,
    pub focused: bool,
    pub scroll: u16,
    /// Set by keyboard selection and opening; the next draw scrolls the
    /// selected sheep into view once. Mouse wheel scrolling never sets it.
    pub follow: bool,
    /// Visible rows of the last drawn canvas, used for paging and clamping.
    pub view_height: u16,
    /// Columns of the last drawn canvas; navigation lays out with this width.
    pub view_width: u16,
    layout: Option<Layout>,
    pulses: VecDeque<Pulse>,
    started: Instant,
    /// Real instant at which the current pause began; `None` while running.
    frozen_at: Option<Instant>,
    /// Total time spent paused, subtracted from the clock on every read.
    paused_total: Duration,
    last_frame: Instant,
}

impl CanvasState {
    pub fn new(now: Instant) -> Self {
        Self {
            selected: None,
            paused: false,
            focused: true,
            scroll: 0,
            follow: false,
            view_height: 0,
            view_width: 80,
            layout: None,
            pulses: VecDeque::new(),
            started: now,
            frozen_at: None,
            paused_total: Duration::ZERO,
            last_frame: now,
        }
    }

    /// Opens the canvas on `prefer` when it still exists, otherwise on the
    /// first sheep. An empty flock leaves nothing selected.
    pub fn open(&mut self, snapshot: &Snapshot, prefer: Option<BotId>) {
        self.selected = prefer
            .filter(|id| snapshot.bots.iter().any(|bot| bot.id == *id))
            .or_else(|| snapshot.bots.first().map(|bot| bot.id));
        self.scroll = 0;
        self.follow = true;
    }

    /// Canvas time at `now`. While paused it stops at the moment of pausing.
    pub fn clock(&self, now: Instant) -> Duration {
        let reference = self.frozen_at.unwrap_or(now);
        reference
            .saturating_duration_since(self.started)
            .saturating_sub(self.paused_total)
    }

    /// Pauses or resumes the canvas clock. Resuming continues from the frozen
    /// time, so nothing jumps.
    pub fn toggle_pause(&mut self, now: Instant) {
        match self.frozen_at.take() {
            Some(frozen) => {
                self.paused_total += now.saturating_duration_since(frozen);
                self.paused = false;
            }
            None => {
                self.frozen_at = Some(now);
                self.paused = true;
            }
        }
    }

    pub fn set_focused(&mut self, focused: bool, now: Instant) {
        self.focused = focused;
        if focused {
            // Refocusing must not replay the motion that was skipped.
            self.last_frame = now;
        }
    }

    /// Registers a message from the runtime. Every new message is shown as a
    /// pulse that travels from sender to receiver.
    pub fn push_message(&mut self, event: MessageEvent, now: Instant) {
        if self.pulses.len() >= MAX_PULSES {
            self.pulses.pop_front();
        }
        let started = self.clock(now);
        self.pulses.push_back(Pulse { event, started });
    }

    /// Messages still travelling.
    pub fn pulse_count(&self) -> usize {
        self.pulses.len()
    }

    /// Whether the canvas has motion to show: motion enabled, focused, not
    /// paused, and either a pulse in flight or a sheep in a moving state.
    pub fn animates(&self, snapshot: &Snapshot, motion: bool) -> bool {
        motion
            && self.focused
            && !self.paused
            && (!self.pulses.is_empty()
                || snapshot
                    .bots
                    .iter()
                    .any(|bot| motion::is_moving(bot.status)))
    }

    /// Next frame deadline, or `None` when the canvas is still.
    pub fn next_deadline(&self, snapshot: &Snapshot, motion: bool) -> Option<Instant> {
        self.animates(snapshot, motion)
            .then(|| self.last_frame + FRAME_INTERVAL)
    }

    /// Advances the clock. Returns `true` when a new frame is due and the
    /// canvas really has something to repaint.
    pub fn advance(&mut self, now: Instant, snapshot: &Snapshot, motion: bool) -> bool {
        if !self.animates(snapshot, motion) {
            return false;
        }
        if now.saturating_duration_since(self.last_frame) < FRAME_INTERVAL {
            return false;
        }
        self.last_frame = now;
        self.prune(now);
        true
    }

    /// Drops pulses whose travel time has elapsed on the canvas clock. While
    /// paused the clock is frozen, so pulses wait too.
    pub fn prune(&mut self, now: Instant) {
        let clock = self.clock(now);
        let limit = Duration::from_millis(motion::PULSE_MS);
        self.pulses
            .retain(|pulse| clock.saturating_sub(pulse.started) < limit);
    }

    /// Rebuilds the placement only when the roster or the width changed.
    pub fn ensure_layout(&mut self, snapshot: &Snapshot, width: u16) {
        let width = width.max(1);
        let fresh = self
            .layout
            .as_ref()
            .is_some_and(|layout| layout.matches(snapshot, width));
        if !fresh {
            self.layout = Some(Layout::build(snapshot, width));
        }
    }

    /// Moves the selection to the nearest sheep in `direction`. The score
    /// favours alignment: a sheep straight to the right beats a closer one
    /// diagonally below. With no selection, the first sheep is chosen.
    pub fn move_selection(&mut self, direction: Direction, snapshot: &Snapshot) {
        let width = self.view_width;
        self.ensure_layout(snapshot, width);
        let next = self
            .layout
            .as_ref()
            .and_then(|layout| nearest(layout, snapshot, self.selected, direction));
        if let Some(id) = next {
            self.selected = Some(id);
            self.follow = true;
        }
    }

    /// Scrolls by `delta` rows; the draw pass clamps against the content.
    pub fn scroll_by(&mut self, delta: i32) {
        let next = i32::from(self.scroll).saturating_add(delta).max(0);
        self.scroll = u16::try_from(next).unwrap_or(u16::MAX);
    }

    /// Largest useful scroll offset for the last drawn viewport.
    pub fn max_scroll(&self) -> u16 {
        self.layout
            .as_ref()
            .map_or(0, |layout| layout.content_height)
            .saturating_sub(self.view_height)
    }
}

/// The sheep the selection moves to, or `None` when it should stay put.
fn nearest(
    layout: &Layout,
    snapshot: &Snapshot,
    selected: Option<BotId>,
    direction: Direction,
) -> Option<BotId> {
    let Some(origin) = layout
        .tiles
        .iter()
        .find(|tile| bot_of(tile, snapshot).is_some_and(|bot| Some(bot.id) == selected))
    else {
        return layout
            .tiles
            .iter()
            .find_map(|tile| bot_of(tile, snapshot))
            .map(|bot| bot.id);
    };
    let (ox, oy) = center(origin.rect);
    let mut best: Option<(i64, BotId)> = None;
    for tile in &layout.tiles {
        let Some(bot) = bot_of(tile, snapshot) else {
            continue;
        };
        if tile.rect == origin.rect {
            continue;
        }
        let (cx, cy) = center(tile.rect);
        let (dx, dy) = (cx - ox, cy - oy);
        let (primary, secondary) = match direction {
            Direction::Left => (-dx, dy.abs()),
            Direction::Right => (dx, dy.abs()),
            Direction::Up => (-dy, dx.abs()),
            Direction::Down => (dy, dx.abs()),
        };
        if primary <= 0 {
            continue;
        }
        let score = primary + 2 * secondary;
        if best.is_none_or(|(current, _)| score < current) {
            best = Some((score, bot.id));
        }
    }
    best.map(|(_, id)| id)
}

/// The sheep a tile shows, if it is a sheep tile (the foreman has none).
pub(crate) fn bot_of<'a>(tile: &layout::Tile, snapshot: &'a Snapshot) -> Option<&'a BotView> {
    tile.bot.and_then(|index| snapshot.bots.get(index))
}

fn center(rect: Rect) -> (i64, i64) {
    (
        i64::from(rect.x) + i64::from(rect.width) / 2,
        i64::from(rect.y) + i64::from(rect.height) / 2,
    )
}
