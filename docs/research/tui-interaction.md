# TUI interaction technical study

**Date:** 24/11/2026  
**Scope:** feasibility and patterns for a fully interactive Rust TUI with mouse and keyboard. No project code was created.

## 1. Conclusion

The combination recommended by this study is **Ratatui 0.30.2 + Crossterm 0.29.0**. It supports:

- capture of mouse, keyboard, scroll, drag and resize;
- per-cell colors, including truecolor;
- responsive layout;
- application-defined hit-testing;
- restoring raw mode and the alternate screen;
- a custom implementation of single click, double click and hover.

The key point is that **Ratatui does not route events to widgets automatically**. Sheeps needs to keep a map of clickable areas, recompute it on every frame and normalize gestures before dispatching domain actions.

The Context7 quota was unavailable at the time of the content lookup. Validation was done against the official docs.rs documentation and the official source of the versions.

## 2. Recommended dependencies for the study

```toml
[dependencies]
ratatui = { version = "=0.30.2", default-features = false, features = ["crossterm"] }
crossterm = { version = "=0.29.0", default-features = false, features = ["events"] }
```

Pinning exact versions is justified because:

- the Herdr Core API is also a preview;
- mouse behavior varies across versions and platforms;
- upgrades must pass contract tests and native smoke tests.

## 3. Terminal lifecycle

### Verified facts

- `ratatui::init()` returns `DefaultTerminal`, not `Result`.
- `ratatui::try_init()` returns `io::Result`.
- `ratatui::run()` initializes, runs the closure and restores the terminal on normal return or on `Err`.
- `init()`, `run()` and `restore()` **do not enable or disable mouse capture**.
- `Terminal::drop()` does not restore raw mode or the alternate screen; it only tries to show the cursor.
- `std::process::exit()` may prevent `Drop` and restoration.

### Recommended pattern

Use `ratatui::run()` and a RAII guard for the mouse:

```rust
struct MouseCaptureGuard;

impl MouseCaptureGuard {
    fn enable() -> std::io::Result<Self> {
        crossterm::execute!(std::io::stdout(), crossterm::event::EnableMouseCapture)?;
        Ok(Self)
    }
}

impl Drop for MouseCaptureGuard {
    fn drop(&mut self) {
        let _ = crossterm::execute!(
            std::io::stdout(),
            crossterm::event::DisableMouseCapture
        );
    }
}
```

The guard is dropped before `ratatui::run()` restores the terminal. On panic, Ratatui's hook restores raw mode/alternate screen, and `Drop` disables the mouse during unwinding.

### Implication for Sheeps

- Mouse capture must be a concern of the experience layer;
- the domain must not know terminal details;
- tests must verify disable/restore on normal exit, error and panic;
- offer a shortcut to toggle the mouse and allow keyboard-only operation.

## 4. Event model

### Mouse

```rust
pub struct MouseEvent {
    pub kind: MouseEventKind,
    pub column: u16,
    pub row: u16,
    pub modifiers: KeyModifiers,
}

pub enum MouseEventKind {
    Down(MouseButton),
    Up(MouseButton),
    Drag(MouseButton),
    Moved,
    ScrollDown,
    ScrollUp,
    ScrollLeft,
    ScrollRight,
}
```

Important facts:

- `column` and `row` are already zero-based; do not subtract `1`;
- `Moved` is movement without a button; `Drag` is movement with a button pressed;
- each scroll event represents one step, with no numeric delta;
- `EnableMouseCapture` enables modes `1000`, `1002`, `1003`, `1015` and `1006`;
- some terminals do not correctly identify the button on `Up`/`Drag`;
- modifiers may vary by platform.

### Keyboard

- filter for `KeyEventKind::Press` so actions do not run twice;
- keep keyboard equivalents for every mouse action;
- do not depend on keyboard enhancement flags for basic behavior.

### Resize and focus

- `Event::Resize(cols, rows)` is a signal to redraw, not the definitive source of the layout;
- use `frame.area()` as the root;
- invalidate pending clicks, drags and hit areas when resizing or losing focus;
- `Frame::size()` is deprecated; use `frame.area()`.

## 5. Hit-testing

Ratatui does not do automatic routing. The application keeps a list of areas:

```text
HitArea {
    rect: Rect,
    action: UiAction,
    layer: usize,
}
```

Rules:

- recompute all areas during each successful draw;
- publish the geometry only after the draw;
- search for hits in reverse order, so overlays stay on top;
- `Rect::contains()` uses half-open bounds:

```text
x <= column < x + width
y <= row    < y + height
```

- for inline/fixed viewports, test the area first and only then convert to local coordinates;
- never subtract from `u16` before `contains()`, to avoid underflow.

### Suggested layers

1. overlays and command palette;
2. context menus and buttons;
3. tabs and sidebar;
4. sheep cards/rows;
5. terminal and scroll area;
6. decorative background.

### Recommended separation

```text
Raw event -> Gesture normalizer -> Hit-test -> UiAction -> Domain command
```

The domain receives something like `SelectBot`, `OpenDetail`, `ApproveGate` or `ScrollEvents`, not mouse coordinates.

## 6. Scroll

Keep three concepts separate:

1. the absolute mouse position in the terminal;
2. the local position within the viewport;
3. the index into the full content.

Rules:

- scroll only when the cursor is inside the scroll area;
- compute `max_scroll = content.height.saturating_sub(viewport.height)`;
- clamp the offset after a resize or a content change;
- if each visible line already stores its absolute index, do not add `scroll` again;
- choose the step per application, for example 1 or 3 lines per event;
- support `PgUp`, `PgDn`, `Ctrl+U` and `Ctrl+D` as equivalents.

## 7. Single click, double click and drag

**Crossterm 0.29 has no `MouseEventKind::DoubleClick`.** The Windows parser also treats the native flag as a regular press/release.

Recommended policy:

1. `Down(Left)` records the button, position, target and timestamp.
2. `Up(Left)` confirms a single click only if the button and position match.
3. `Drag` cancels the pending click.
4. A second `Down` on the same target within a window, for example **400 ms**, becomes a double click.
5. The single click stays pending until the window expires.
6. This way, a gesture never fires single and double at the same time.
7. Resize, loss of focus or a capture change clear the state.

The main loop must use `event::poll(timeout)` to wait until the pending click's deadline. Without a timer, an interface with a blocking `read()` cannot defer the single click.

### Target comparison

Beyond the cell, compare a stable target identifier, so that nearby clicks on different rows do not count as a double click. The target must be resolved on `Down` and reconfirmed on `Up`.

## 8. Keyboard and mouse parity

| Action | Mouse | Keyboard |
|---|---|---|
| Select sheep | click | arrows, `j`/`k` |
| Open detail | double click | `Enter` |
| Scroll | wheel/trackpad | `PgUp`/`PgDn` |
| Switch tab | click | `1`/`2`/`3`, `Tab` |
| Approve | button | `a` |
| Reject | button | `d` |
| Search | field | `/` |
| Command palette | button | `Ctrl+K` or `:` |
| Help | button | `?` |
| Close overlay | `X` | `Esc` |
| Quit | button | `q` |

The interface must never require the mouse for a critical action.

## 9. Main pitfalls

1. `ratatui::restore()` does not disable the mouse.
2. `Terminal::drop()` does not restore the whole terminal.
3. `init()` does not return `Result` in 0.30.2.
4. Do not subtract `1` from mouse coordinates.
5. Do not trust the button reported by `Up`/`Drag` on every terminal.
6. Modifiers vary across platforms.
7. Do not reuse hit areas after a resize.
8. Do not use the dimensions from `Event::Resize` for layout.
9. Do not run an action on `Down` without handling drag.
10. Do not fire single and double for the same gesture.
11. Do not use `println!` inside the alternate screen.
12. Do not use `std::process::exit()` on the normal path.

## 10. Recommended tests

- synthetic events for click, double click, drag and scroll;
- hit-testing with overlapping areas and overlays;
- zero-based coordinates and half-open bounds;
- resize keeping selection, focus and offset valid;
- loss of focus canceling gestures;
- restore on normal exit, error and panic;
- keyboard/mouse parity for each action;
- layout snapshots at 80x24, 120x32 and 160x40;
- native smoke tests on Linux, macOS and Windows;
- terminals with and without truecolor;
- `NO_COLOR` and 256/16-color fallback.

## 11. Architectural implications

- create an experience module separate from the domain;
- represent UI actions as typed enums;
- keep hit areas and gestures as ephemeral UI state;
- recompute geometry on every draw;
- use `poll()` when there are interaction timers;
- isolate capture/restore in RAII guards;
- test the event normalizer without a real terminal;
- run a smoke test with a real terminal in CI or manually per platform.

## 12. Official sources

Consulted on **24/11/2026**:

- [Ratatui 0.30.2 — init/run/panic hook](https://docs.rs/ratatui/0.30.2/ratatui/init/index.html)
- [Ratatui 0.30.2 — restore](https://docs.rs/ratatui/0.30.2/ratatui/fn.restore.html)
- [Frame::area](https://docs.rs/ratatui/0.30.2/ratatui/prelude/struct.Frame.html#method.area)
- [Terminal and viewports](https://docs.rs/ratatui/0.30.2/ratatui/prelude/struct.Terminal.html)
- [Rect::contains](https://docs.rs/ratatui/0.30.2/ratatui/layout/struct.Rect.html#method.contains)
- [Position](https://docs.rs/ratatui/0.30.2/ratatui/layout/struct.Position.html)
- [Crossterm 0.29 — MouseEvent](https://docs.rs/crossterm/0.29.0/crossterm/event/struct.MouseEvent.html)
- [MouseEventKind](https://docs.rs/crossterm/0.29.0/crossterm/event/enum.MouseEventKind.html)
- [Event](https://docs.rs/crossterm/0.29.0/crossterm/event/enum.Event.html)
- [EnableMouseCapture](https://docs.rs/crossterm/0.29.0/crossterm/event/struct.EnableMouseCapture.html)
- [DisableMouseCapture](https://docs.rs/crossterm/0.29.0/crossterm/event/struct.DisableMouseCapture.html)
- [KeyModifiers](https://docs.rs/crossterm/0.29.0/crossterm/event/struct.KeyModifiers.html)
- [poll](https://docs.rs/crossterm/0.29.0/crossterm/event/fn.poll.html) and [read](https://docs.rs/crossterm/0.29.0/crossterm/event/fn.read.html)
- [Unix parser](https://github.com/crossterm-rs/crossterm/blob/0.29/src/event/sys/unix/parse.rs)
- [Windows parser](https://github.com/crossterm-rs/crossterm/blob/0.29/src/event/sys/windows/parse.rs)
