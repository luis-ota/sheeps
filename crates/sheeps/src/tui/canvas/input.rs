//! Glue between the TUI reducer and the canvas: keys, clicks, wheel, the
//! frame clock and message draining. The reducer in `app.rs` only forwards
//! to these methods, so the canvas rules live in one place.

use std::time::Instant;

use crossterm::event::{KeyCode, KeyEvent};

use super::Direction;
use crate::tui::app::App;
use crate::tui::input::HitTarget;
use crate::tui::state::{Mode, Overlay};

/// Rows moved by one wheel notch.
const WHEEL_ROWS: i32 = 3;
/// Rows moved by page up and page down.
const PAGE_ROWS: i32 = 10;

impl App {
    /// Opens the canvas on the current sheep, or on the first one.
    pub(crate) fn show_canvas(&mut self) {
        self.canvas.open(&self.snapshot, self.selected_bot_id);
        self.open_overlay(Overlay::Canvas);
    }

    /// Keys while the canvas is open. `esc` is handled before this and closes it.
    pub(crate) fn canvas_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Left => self.canvas.move_selection(Direction::Left, &self.snapshot),
            KeyCode::Right => self.canvas.move_selection(Direction::Right, &self.snapshot),
            KeyCode::Up => self.canvas.move_selection(Direction::Up, &self.snapshot),
            KeyCode::Down => self.canvas.move_selection(Direction::Down, &self.snapshot),
            KeyCode::Enter => self.canvas_open_selected(false),
            KeyCode::Char('a') => self.canvas_open_selected(true),
            KeyCode::Char(' ') | KeyCode::Char('p') => self.canvas.toggle_pause(Instant::now()),
            KeyCode::PageUp => self.canvas.scroll_by(-PAGE_ROWS),
            KeyCode::PageDown => self.canvas.scroll_by(PAGE_ROWS),
            _ => return,
        }
        self.needs_redraw = true;
    }

    /// Clicks while the canvas is open. A click selects a sheep; a double
    /// click opens its detail, the same as `enter`.
    pub(crate) fn canvas_click(&mut self, target: HitTarget, double: bool) {
        match target {
            HitTarget::CanvasSheep { index } => {
                let Some(id) = self.snapshot.bots.get(index).map(|bot| bot.id) else {
                    return;
                };
                self.canvas.selected = Some(id);
                if double {
                    self.canvas_open_selected(false);
                }
            }
            HitTarget::OverlayBackdrop => self.close_overlay(),
            _ => {}
        }
        self.needs_redraw = true;
    }

    /// Wheel over the canvas scrolls the viewport; it never moves the selection.
    pub(crate) fn canvas_scroll(&mut self, delta: i16) {
        let rows = if delta < 0 { -WHEEL_ROWS } else { WHEEL_ROWS };
        self.canvas.scroll_by(rows);
        self.needs_redraw = true;
    }

    /// Opens the selected sheep: `attach` goes straight to the terminal input,
    /// otherwise the sheep's detail opens in navigation mode.
    fn canvas_open_selected(&mut self, attach: bool) {
        let Some(id) = self.canvas.selected else {
            return;
        };
        self.close_overlay();
        self.select_bot(id, attach);
        if !attach {
            self.mode = Mode::Navigate;
        }
    }

    /// Frame clock and message intake, called from the reducer tick. While the
    /// canvas is closed, queued messages are drained and discarded and no
    /// redraw is requested. `poll` is true on the runtime poll cadence, which is
    /// when messages are drained.
    pub(crate) fn canvas_tick(&mut self, now: Instant, poll: bool) {
        self.runtime
            .set_canvas_open(self.overlay == Overlay::Canvas);
        if self.overlay != Overlay::Canvas {
            // Drain and discard: nothing queued while closed is shown later.
            if poll {
                let _ = self.runtime.drain_message_events();
            }
            return;
        }
        if poll {
            for event in self.runtime.drain_message_events() {
                self.canvas.push_message(event, now);
                self.needs_redraw = true;
            }
        }
        if self
            .canvas
            .advance(now, &self.snapshot, self.options.animation)
        {
            self.needs_redraw = true;
        }
    }

    /// Next canvas frame, or `None` when the canvas is closed or still.
    pub(crate) fn canvas_deadline(&self) -> Option<Instant> {
        if self.overlay != Overlay::Canvas {
            return None;
        }
        self.canvas
            .next_deadline(&self.snapshot, self.options.animation)
    }

    /// Focus changes pause the canvas clock, like the sheep animation.
    pub(crate) fn canvas_focus(&mut self, focused: bool, now: Instant) {
        self.canvas.set_focused(focused, now);
    }
}
