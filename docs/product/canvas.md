# Canvas: the pasture view

**Status:** implemented in the TUI; message traffic waits for a real event source (see [limitations](#7-limitations)).
**Branch:** `feat/sheeps-canvas`.

The canvas is a full-screen view of the flock. Each sheep is the real `SheepFace`
drawn on a grid, grouped into pastures, with a status badge and its current
activity under it. Messages move between sheep and the foreman as short pulses
along lines drawn with box characters.

It is a second lens over the same state the list views use. It never invents
bots, workspaces, messages or gates.

## 1. How to open it

- `F10` (app menu) → `open canvas`.
- Command palette (`ctrl+k`) → `open canvas`.
- Leader: `ctrl+space` then `c` (the leader is configurable, see the TUI README).

Inside the canvas, `esc` or the `[esc close]` button returns to the previous
view. Attached mode is restored when the canvas closes.

## 2. Where the data comes from

| canvas element | real source |
|---|---|
| pasture | a workspace in `Snapshot.workspaces`, lowercased |
| `unpastured` pasture | sheep that belong to no workspace |
| `foreman` pasture | always first; holds bento, the foreman |
| sheep tile | `Snapshot.bots`, in workspace order |
| name, marker, status badge | `BotView.name`, `BotView.status` |
| activity line | `BotView.task`, or the pending gate's `approval.action` |
| gate highlight | `BotView.approval` is set, or the status is `Blocked` |
| accessory | `BotView.accessory` |
| messages | `RuntimePort::drain_message_events` (empty until a runtime implements it) |

Channels (`ThreadView`) are not drawn as separate pastures. A sheep is placed in
its workspace pasture, so channel membership is not shown yet.

## 3. States

| status | badge text | marker (unicode / ascii) | motion |
|---|---|---|---|
| working | `working` | `●` / `*` | hop and mint fx |
| needs you (gate, `Blocked`) | `needs you` | `!` / `!` | alert fx, honey name and activity |
| ready for review (`Done`) | `ready for review` | `✓` / `+` | steady sparkle, no loop |
| grazing (`Idle`) | `grazing` | `z` / `z` | still |
| needs help (`Failed`) | `needs help` | `×` / `x` | still |
| preparing | `preparing` | `◌` / `~` | short hop |
| unknown | `unknown` | `?` / `?` | still |

The badge text is the authoritative state. Colour and motion only support it.
`Unknown` and `Failed` never animate, as in the rest of the TUI.

## 4. Layout

- Pastures pack onto shelves from left to right. A pasture that does not fit
  wraps to the next shelf.
- Inside a pasture, sheep fill rows of at most four tiles at 80 columns (more on
  wider terminals).
- A tile is 18 by 8 cells: the face (five rows, with the accessory above it), the
  name row, the badge row and the activity row.
- The placement depends only on the roster (order and names) and the width. A
  status change never moves a sheep. Resizing recomputes the placement once; the
  selection is kept.
- Content taller than the viewport scrolls. The selected sheep is kept on screen
  when the selection moves from the keyboard; the mouse wheel scrolls freely.
- Below 24 by 8 the canvas shows `resize to at least 24x8` instead of clipping.

## 5. Messages and gates

- A message is a `MessageEvent { from, to, gate }`. It becomes a pulse that
  travels along a route: horizontal from the sender, then vertical to the
  receiver, with a corner where the two legs meet.
- A pulse lasts 900 ms. Pulses are capped at 32; the oldest is dropped first.
- Gate messages are drawn in honey with a diamond (`◆`, ascii `#`); other
  messages use mint with a dot (`●`, ascii `*`).
- Pulses for endpoints that are not on the canvas are ignored.
- Gates shown on tiles come from the real snapshot (`approval` or `Blocked`),
  not from messages.

## 6. Interaction

| action | keyboard | mouse |
|---|---|---|
| move between sheep | arrows (nearest sheep in that direction) | click |
| open the sheep's detail | `enter` | double click |
| attach to the sheep | `a` | — |
| pause or resume motion | `space` or `p` | — |
| scroll | `pgup` / `pgdn` | wheel |
| close | `esc` | `[esc close]`, or click outside a tile |

The footer shows the hovered sheep (name, status, activity) as a short tooltip.
Without hover, it shows the selected sheep. The footer's second line lists the
keys and says `paused` while the motion is paused.

## 7. Motion and performance

- Motion is a function of elapsed time. Frame steps are integer arithmetic over
  milliseconds: no floats, so no NaN, and the particle index is clamped to the
  route length.
- The canvas asks for frames at most every 60 ms, and only while something moves:
  a pulse in flight, or a working, preparing or blocked sheep. Otherwise it
  sleeps.
- Focus loss pauses the clock; refocusing does not replay skipped motion.
- `SHEEPS_NO_ANIMATION`, `SHEEPS_REDUCE_MOTION`, `--plain` or `animation = false`
  draw the still frame; routes of recent messages stay visible without particles.
- Pose, geometry and routes do not allocate. The header and footer build a few
  short strings per frame, and hit areas carry a sheep's index instead of its
  id.
- `sheeps bench` reports `canvas/frame` with the same p99 target as
  `render/frame` (<= 16 ms), at 80x24, 120x40 and 200x60.

## 8. Accessibility and degradation

- `NO_COLOR` and `--plain`: no RGB. The face uses the ascii sprite, the borders
  and routes use `+ - |`, and every badge stays as text. Tests assert that the
  whole frame is ascii in that mode.
- Selection is shown by a caret (`›`, ascii `>`) and bold, not colour alone.
- At 80x24 the canvas scrolls. A tile whose face is cut off by the viewport shows
  only its text rows.

## 9. Limitations

- **Message source.** No runtime implements `drain_message_events` yet, so the
  canvas draws no message traffic in production. The model, the port, routing and
  animation are implemented and tested with an injected fixture runtime. Wiring
  real sheep-to-sheep and bento events is a separate piece of work.
- **Gates** are shown from the snapshot's approvals only. The chat gate queue in
  the store is not read by the TUI.
- **Channels** are not separate pastures on the canvas.
- **Wide characters** are truncated by cell count of the text, not by display
  width, so CJK names may clip early.
- **Timing budget** is asserted only in release builds (`cargo test --release`).
  Debug builds are several times slower, so the test is skipped there. The bench
  covers the release measurement.
- **Animation of idle sheep** is off on purpose: idle sheep do not blink on the
  canvas, to keep it still when nothing happens.

## 10. Files

- `crates/sheeps/src/tui/canvas/mod.rs`: state, selection, message pulses, clock.
- `crates/sheeps/src/tui/canvas/layout.rs`: pasture and tile placement.
- `crates/sheeps/src/tui/canvas/motion.rs`: poses, particle index and routes (pure).
- `crates/sheeps/src/tui/canvas/render.rs`: drawing and hit areas.
- `crates/sheeps/src/tui/canvas/input.rs`: key, click, wheel and tick glue.
- `crates/sheeps/src/tui/canvas/tests.rs`: layout, motion, degradation and input tests.
