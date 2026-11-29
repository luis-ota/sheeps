# Canvas: the pasture view

**Status:** implemented in the TUI. Message traffic comes from the chat store, but only between endpoints the canvas can name (see [limitations](#9-limitations)).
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
| messages | `RuntimePort::drain_message_events`, fed by the chat store (see §5 and §9) |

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

### Where the events come from

The HerdrRuntime reads the chat store (`state.sqlite3`) read-only, from a
background thread, once per second and only while the canvas is open. Each poll
opens the store, reads, and closes it again: no connection is held between polls,
so a `sheeps restore` is never blocked and an old file is never read. While the
canvas is closed nothing touches the store. Reopening the canvas starts from the
end of the traffic. The reader never creates or migrates the store; a missing or
incompatible store emits nothing and is retried on the next poll. Each poll reads
at most 64 new rows per table, by `rowid`, and queues at most 256 events; the
oldest are dropped first. The UI thread only takes the queue.

| chat record | from | to | gate |
|---|---|---|---|
| human message in a session | foreman | the session's sheep | no |
| sheep reply in a session | the session's sheep | foreman | no |
| sheep to sheep `{from, to}` | sheep or foreman (`capataz`) | sheep or foreman | no |
| gate still `pending` when polled | the session's sheep | foreman | yes |

A gate is reported only while it is still pending at poll time. A gate that was
decided or expired before the poll is skipped. System messages are not traffic and
produce nothing. Only ids and kinds are read: no message text, command or reason
reaches the canvas.

**When pulses appear.** Pulses need a registered sheep. A chat session is tied to
a sheep when its `--bot` name (`sheeps chat --bot`, default `mimosa`) matches an
active, not archived, row in the `bots` table at the moment the session is opened
or resumed. The session then pins that bot's canonical `BotId` in
`chat_sessions.sheep_bot_id` (migration 0014), and the chat terminal is labelled
`sheeps.bot_id` with the same ULID. The herd roster shows that terminal as a
tile, and the feed emits the rows in the table above for that pinned session.

**Registering a sheep.** `sheeps bots add <name>` is the producer. It creates an
active bot with a fresh ULID, and a chat opened with that `--bot` name pins it:

```sh
sheeps onboarding          # once: bot writes wait for a finished onboarding
sheeps bots add mimosa     # prints: added mimosa <BOT_ID>
sheeps chat --bot mimosa   # the session pins <BOT_ID>; its tile and pulses appear
```

A session opened before `bots add` pins the identity the next time it is opened.
`sheeps bots archive mimosa` keeps every pin already made: the archived name stops
pinning new sessions, and the name stays taken. The commands are in
`docs/product/bot-chat.md`. A chat never registers a bot by itself.

- Name matching is exact and case-sensitive, the same rule as the `UNIQUE`
  constraint on `bots.name`. `bots.name` is global across the store, not scoped
  to a flock.
- A name that matches no active bot pins nothing, emits nothing, and runs as
  before. No bot is created implicitly.
- The pin is set once and cannot change: a trigger aborts any update that would
  change or clear it. Renaming or archiving the bot later does not change the
  session's identity, so its tile and pulses stay on the same sheep.
- A session opened before migration 0014 has no pin until it is resumed while its
  bot exists.
- A session with no pin emits nothing, even if its name looks like a ULID. A
  display name is never used as an endpoint.
- The tile is named by the short form of its ULID. A chat tile has no run, so the
  canvas cannot attach to it: selecting it shows the notice "open it with
  `sheeps chat --bot <name>`". The chat itself stays in `sheeps chat`.

**What still emits nothing.** Mentions and handoffs have no writer. Sheep replies
(`origin = sheep`) and sheep-to-sheep messages (`origin = sheep_to_sheep`) have no
production path in this repository, so they produce no pulse today. Only the
human's messages and the sheep's pending gates produce pulses.

## 6. Interaction

| action | keyboard | mouse |
|---|---|---|
| move between sheep | arrows (nearest sheep in that direction) | click |
| open the sheep's detail | `enter` | double click |
| attach to the sheep | `a` | — |
| pause or resume motion | `space` or `p` | — |
| scroll | `pgup` / `pgdn` | wheel |
| close | `esc` | `[esc close]` button; right click closes the canvas, as it closes every overlay |

A click on empty canvas space does nothing: it never closes the canvas, so a
stray click cannot dismiss it. The right button always closes it (the same
gesture that closes the other overlays).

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
- Pausing (`space` or `p`) freezes the canvas clock. Poses, particles and pulse
  ages all read that clock, so a paused canvas draws identical frames, asks for
  no frames, and does not repaint for snapshot updates that change nothing it
  shows. Resuming continues from the frozen time without a jump.
- Focus loss pauses the clock; refocusing does not replay skipped motion.
- `SHEEPS_NO_ANIMATION`, `SHEEPS_REDUCE_MOTION`, `--plain` or `animation = false`
  draw the still frame; routes of recent messages stay visible without particles.
- Pose, geometry and routes do not allocate. The header, the footer and the
  activity lines build short strings per frame (the activity and footer text
  are sanitized copies, see below), and hit areas carry a sheep's index instead
  of its id.
- Names and workspace labels pass through `sanitize::text` once, when the
  placement is built; control and format characters never reach a cell.
- `sheeps bench` reports `canvas/frame` with the same p99 target as
  `render/frame` (<= 16 ms), at 80x24, 120x40 and 200x60.

## 8. Accessibility and degradation

- `NO_COLOR` removes colour only: box drawing, the sprite and the layout stay.
  A test asserts that no cell carries an RGB or indexed colour in that mode.
- ASCII comes from `--plain` or `TERM=dumb`, which turn off the unicode
  decoration: the sprite is the `[o]` form, the borders and routes use `+ - |`,
  and every badge stays as text. A test asserts the whole frame is ASCII in that
  mode, with the animation on or off.
- Selection is shown by a caret (`›`, ascii `>`) and bold, not colour alone.
- At 80x24 the canvas scrolls. A tile whose face is cut off by the viewport shows
  only its text rows.

## 9. Limitations

- **Message source: what is covered.** The chat-store reader is tested against a
  real store and the background worker end to end: traffic written after the
  feed starts arrives with the right endpoints; history is not replayed; a store
  that appears later is picked up; an unusable schema neither panics nor emits;
  dropping the feed ends the worker; closing the canvas stops polling and
  reopening starts from the end; a restore with lower high-water marks restarts
  from its end; messages and gates page independently; an expired gate is
  skipped; content never leaves the store read; an unknown endpoint emits
  nothing. The identity path is covered too: a registered name pins its
  identity, an unknown or archived name pins nothing and creates no bot, a pinned
  identity survives a rename and an archive, the chat terminal carries
  `sheeps.bot_id` without becoming a run, and a human message written by the
  coordinator becomes a foreman-to-tile event. The end-to-end path runs too:
  `sheeps bots add mimosa` through the bot service, then a chat opened through the
  real coordinator pins the identity and emits the event, and archiving keeps the
  pin. That test injects the roster (the set of registered ids the feed is given)
  and uses a recording chat adapter; it does not run a live herdr-core (hc).
- **Message source: what is not covered.** Only sessions whose `--bot` name
  matches a registered bot have a tile, and the tile is the chat terminal of that
  session. Registration is `sheeps bots add <name>`; a name that was never
  registered is not pinned.
  A sheep started with `sheeps chat --bot` for a name that is not registered is
  not on the canvas, and no pulse names it. Sheep replies and
  sheep-to-sheep messages have no producer, so no pulse is drawn for them. The
  canvas does not attach to chat terminals. The feed does not invent endpoints,
  and it does not accept a `--bot <ULID>` form. A restore is detected only when
  its high-water marks are lower; a restore with equal or higher marks is read as
  continuing traffic. Details and the rejected candidates (herdr events, run
  approvals, handoffs) are in `docs/architecture/canvas-messages.md`.
- **No mentions or handoffs.** No store path writes them, so no pulse is drawn for
  them. `MessageEvent` has only `gate` as a kind, so chat and gate pulses are not
  told apart beyond the honey colour.
- **Gates** are shown from the snapshot's approvals only. The gate pulses above
  come from the chat store, but the gate highlight on a tile still comes from the
  snapshot.
- **Channels** are not separate pastures on the canvas.
- **Wide characters** are truncated by cell count of the text, not by display
  width, so CJK names may clip early.
- **Timing budget.** The frame-budget test is marked `ignore` in debug builds
  (`cfg_attr(debug_assertions, ignore)`), because debug builds are several times
  slower. It runs under `cargo test --release`. The bench covers the release
  measurement.
- **Animation of idle sheep** is off on purpose: idle sheep do not blink on the
  canvas, to keep it still when nothing happens.

## 10. Files

- `crates/sheeps/src/tui/canvas/mod.rs`: state, selection, message pulses, clock.
- `crates/sheeps/src/tui/canvas/layout.rs`: pasture and tile placement.
- `crates/sheeps/src/tui/canvas/motion.rs`: poses, particle index and routes (pure).
- `crates/sheeps/src/tui/canvas/render.rs`: drawing and hit areas.
- `crates/sheeps/src/tui/canvas/input.rs`: key, click, wheel and tick glue.
- `crates/sheeps/src/tui/canvas/tests.rs`: layout, motion, degradation and input tests.
- `crates/sheeps/src/tui/message_feed/mod.rs`: the background reader, the queue and the mapping to endpoints.
- `crates/sheeps/src/tui/message_feed/tests.rs`: mapping, bounded queue, start-from-end and closed-canvas tests.
- `crates/sheeps-store/src/chat_traffic.rs`: the read-only, rowid-cursored traffic query (ids and kinds only).
- `crates/sheeps-store/tests/chat_traffic.rs`: the query against real writes, paging and content isolation.
