# Sheeps TUI

The main Sheeps TUI uses Ratatui/Crossterm and keeps each sheep's CLI inside a
real VT parser (`vt100`) instead of a line-by-line transcript.

```sh
cargo run -p sheeps -- tui
cargo run -p sheeps -- tui --plain
NO_COLOR=1 cargo run -p sheeps -- tui
```

At this stage the `herdr-core` adapter is still disconnected: the TUI opens in
an empty state and shows the reason, without inventing bots, terminals or
approvals. `RuntimePort` is the port for plugging in the real adapter:
snapshot, canonical terminal binding, byte/status events, input, resize and
approval decisions. The UI knows nothing about JSON-RPC or SQLite.

## Leader key

The command leader defaults to `ctrl+space`, so it does not collide with
tmux/herdr. `ctrl+b` is no longer captured by the TUI and reaches the attached
CLI normally.

Override the leader with either:

```sh
SHEEPS_LEADER=ctrl+b cargo run -p sheeps -- tui
```

```toml
# $XDG_CONFIG_HOME/sheeps/config.toml
[ui]
leader = "ctrl+b"
```

Accepted forms are `ctrl+<key>`, `alt+<key>`, `shift+<key>` and combinations
such as `ctrl+shift+x`; named keys include `space`, `esc`, `enter`, `tab`,
`home`, `end`, `pageup`, `pagedown`, the arrows and `f1`..`f12`. Invalid values
fall back to the default.

## Navigation

- `↑/↓` or `j/k`: move the sidebar selection without changing expansion.
- `Enter` or double click: open and attach to the CLI.
- `a`: attach; `leader t`: observe; `leader esc`: detach.
- `/`: search; `ctrl+k`: palette; `leader g`: go to; `leader m`: context menu;
  `leader b`: toggle the sidebar; `?`: help.
- Drag the sidebar divider to resize it; `leader ]` widens, `leader [`
  narrows and `leader \` restores the default width.
- In attached mode, `Esc`, `q` and the remaining keys go to the CLI. Use the
  leader for TUI commands.

## App menu

The top bar exposes a `menu` button (also `F10`) with the session and interface
actions:

- `detach` (primary) closes only the TUI; the runtime and its agents keep
  running. `leader d` does the same.
- `quit` always asks for confirmation and then stops the runtime and its
  agents. `leader q` opens the same confirmation.
- `settings` shows the effective leader, its override and the config file.
  `leader ,`.
- `reload` re-reads the runtime snapshot without restarting agents or
  terminals. `leader r`.
- `integrations` lists the official third-party CLIs (instabox, stripe, gh,
  rclone, gcloud) with their state; install and login run only after a
  confirmation, and activation only records the owner's permission. See
  [integrations](../../../../docs/product/integrations.md).
- `help` and `about`.
- `leader a` opens about.

Inside the confirmation, `d`/`Enter` detach (the safe default), `q` quits and
`Esc` continues. Every entry has a hit area, hover highlights it and
`Up`/`Down` + `Enter` run the same command as the mouse.

## Canvas

`F10` → `open canvas`, the palette, or `leader c` opens a full-screen view of
the flock: one tile per real sheep, grouped in pastures by workspace, with the
status badge and the current activity. Arrows move between sheep, `enter`
opens the detail, `a` attaches, `space` pauses the motion and `esc` closes.
Message pulses come from `RuntimePort::drain_message_events`, which no runtime
implements yet. See [`docs/product/canvas.md`](../../../../docs/product/canvas.md).

## Mouse

- Left click selects a sheep, toggles a workspace/channel or presses a visible
  button. Actions run on press, so navigation never waits for a timer.
- Double click on a sheep or terminal attaches to it.
- Right click opens a context menu card for the workspace, channel, sheep or
  terminal under the pointer. Like Herdr, the card is drawn directly over the
  live frame; the background is not dimmed or cleared and clicking outside
  closes it. The actions are specific to the target:
  - workspace: expand/collapse, search, palette, reload, settings, help;
  - channel: expand/collapse, search, palette, reload, help;
  - sheep: open/attach, observe, mark as read, copy, search, palette, help;
  - terminal: attach/observe, scroll and page, top/bottom, copy, palette,
    search, help;
  - background: search, palette, reload, settings, about, help.

  Every entry maps to the same command as the keyboard.
- The wheel scrolls the panel under the pointer. Over the sidebar it moves the
  selection without expanding or collapsing rows.
- Clicking outside a menu closes it; moving over menu entries highlights them.
- Focus loss cancels pending gestures, restores hover state on focus gain and
  pauses animation.

Mouse capture, focus changes, bracketed paste and raw mode are restored in a
RAII guard even if the TUI panics.

## Validation

```sh
cargo test --workspace
cargo build -p sheeps
uv run python scripts/pty_mouse_smoke.py target/debug/sheeps
```

The Python script runs the real binary inside a PTY and checks mouse capture,
right-click context menus, wheel input and both the default and configured
leader keys. Rust tests cover the drawn hit map and the synthetic gesture
reducer.

## Latency benchmark

```sh
cargo run -p sheeps --release -- bench                       # 1000 samples, 12 bots
cargo run -p sheeps --release -- bench --samples 2000 --bots 24 --plain
```

For each size (80x24, 120x40, 200x60), with a deterministic synthetic backend
(no TTY), the bench reports p50/p95/p99/max for:

- `render/frame` — cost of drawing a full frame;
- `input-to-render` — key processed and frame redrawn;
- `startup/first frame` — `App::new` + first draw, including local hour
  resolution;
- `canvas/frame` — drawing the canvas overlay (same p99 target as
  `render/frame`).

p99 targets: frame <= 16 ms · input-to-render <= 50 ms · startup <= 150 ms.
The bench runtime is a synthetic fixture exclusive to the subcommand; the
interactive TUI does not use it.

## Colors and accessibility

The palette follows `docs/product/tui-direction.md`. The color level is
explicit: truecolor, 256, 16 or none. `NO_COLOR` and `--plain` disable RGB,
animation and Unicode ornaments; textual badges, borders and the ASCII sprite
remain. `SHEEPS_COLOR=truecolor|256|16|none` forces a level.

All TUI chrome text is lowercase — names, pastures, channels, buttons, titles,
help and messages. Embedded CLI output is left untouched because it belongs to
another process. The decorative empty-state foreman is named `bento`.

## Motion

Motion is optional and limited to a few frames:

- a short hop when selecting a sheep;
- a discreet sway while it works or prepares the environment;
- an occasional blink when idle or done;
- attention without blinking when it needs you;
- a short sparkle when the state becomes ready for review;
- the `bento` mascot swaying and blinking in the empty state.

`SHEEPS_NO_ANIMATION=1`, `SHEEPS_REDUCE_MOTION=1` or `--plain` disable
everything. Animation pauses when the window loses focus, never redraws
without a frame change, never animates failure/unknown and never touches the VT
terminal.
