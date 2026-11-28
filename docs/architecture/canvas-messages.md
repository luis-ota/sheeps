# Canvas message source

**Status:** phase 1 (investigation) done; phase 2 wires the chat store as the source.
**Scope:** `RuntimePort::drain_message_events` for the canvas (see `docs/product/canvas.md` §9).
**Base:** `origin/main` at `71101c2`.

## 1. What the canvas needs

`MessageEvent { from: Endpoint, to: Endpoint, gate }`, where an `Endpoint` is
either `Foreman` (bento, the human's side) or `Sheep(BotId)`. The canvas draws a
pulse only between endpoints that are tiles on the canvas. A source must therefore
identify both ends by an id the canvas can resolve, or emit nothing.

## 2. Candidate sources in the current code

| source | real writer today | emitter / receiver identifiable | verdict |
|---|---|---|---|
| chat `messages`, `origin = human` (composer) | `sheeps chat` → `ChatCoordinator::submit` → `submit_chat_message` | receiver: `chat_sessions.bot_id`; sender: the human, the foreman side | **used** (receiver resolution limited, see §4) |
| chat `messages`, `origin = sheep` (sheep reply) | none: no production path writes it | sender: `chat_sessions.bot_id` | included in the mapping, no traffic today |
| chat `messages`, `origin = sheep_to_sheep {from,to}` | none: only the domain type and tests | `from`/`to` are sheep names | **used** if written; no traffic today |
| chat `messages`, `origin = system` | `ChatCoordinator::system_message` (turn, gate, delivery notices) | none (no sheep is the author) | **skipped**: not traffic between endpoints |
| chat `chat_approvals` (gate request) | `ChatCoordinator` `request_chat_approval` (`actions.rs`) | sender: `chat_sessions.bot_id`; receiver: the human | **used** → pulse to the foreman, `gate = true` |
| handoff of the capataz | none in code. `handoff` exists only in `sheeps-browser` (human takeover of a browser tab) | — | **rejected**, nothing to observe |
| herdr events (`HerdrEvent`) | `hc` lifecycle: created, status, finished, removed | terminal ids only, no messages | **rejected**: not sheep-to-sheep traffic |
| run `approvals` (`ApprovalRecord`) | no production writer for runs: `BOT_LABEL` only appears in tests | run id → bot id would be needed | **rejected** for now: no real producer |

The chat store is the only place where traffic with a sender and a receiver is
written by a running component today.

## 3. Identity: the real blocker

Two identity spaces exist and nothing joins them:

- **Canvas tiles** come from herdr terminals labelled `sheeps.bot_id` (`BOT_LABEL`),
  whose value is a canonical ULID `BotId`. `HerdrRuntime` drops every terminal
  without that label, so chat terminals never become tiles.
- **Chat sessions** are keyed by `chat_sessions.bot_id`, a free string set by
  `sheeps chat --bot` (default `mimosa`). The chat terminal carries it as label
  `sheeps.bot`, not `sheeps.bot_id`.

Consequence: a chat sheep named `mimosa` has no canvas tile, so no event can name
it. The source emits only when a chat session's `bot_id` is the canonical `BotId`
of a bot on the roster. Nothing guesses names, and nothing invents an id.

**Current state, checked in this repository:** no producer writes the
`sheeps.bot_id` label. The roster therefore has no chat tiles, and the feed does
not emit in any supported installation today. The `--bot <ULID>` path is not a
working option: `sheeps chat` only starts a session, and nothing gives the herd
terminal that label. Making the feed emit needs a producer that labels the terminal
with the canonical id.

## 4. Chosen source and how it is read

- **Source:** the chat store (`messages`, `chat_approvals` joined to
  `chat_sessions`), read through a `ReaderStore`. That is the same store the chat
  route writes. The herd TUI opens it read-only and never creates or migrates it.
- **Ids and kinds only.** The read never touches `message_parts`,
  `queue_items`, `command_json` or any content column. The record carries the
  stored id, the session bot string and the kind.
- **Cursor:** the SQLite `rowid` high-water mark of each table. `messages` is
  append-only by trigger. `chat_approvals` is append-only by convention only: no
  trigger forbids deletes, so a deleted row would simply never be seen. A gate is
  reported only while it is still `pending` at poll time, so a decided or expired
  gate is skipped. If a poll finds a high-water mark lower than the cursor (a
  restored or replaced store), the cursor restarts at the store's end.
- **Start from the end:** the first successful read after the canvas opens stores
  the current maxima and emits nothing, so history never appears. Reopening the
  canvas starts again from the end.
- **Bounded reads:** at most 64 rows per table per poll; a rowid range scan with
  `LIMIT`, no full scans.
- **Only while the canvas is open:** the worker thread polls once per second, and
  only while the canvas is open. Each poll opens a read-only connection, reads, and
  closes it, so no connection is held across polls: a restore is not blocked, and
  an old inode is never read. While the canvas is closed the worker does not touch
  the store, and closing clears the queue.
- **Off the UI thread:** mapped events go into a queue of at most 256;
  `drain_message_events` only takes what is queued, and the oldest are dropped
  first. The UI thread never waits for the store.
- **Store missing, unusable or not at the supported schema:** the reader never
  creates or migrates a database. The worker retries on each poll and emits
  nothing; it does not panic.

## 5. Mapping to canvas endpoints

| record | from | to | gate |
|---|---|---|---|
| human message in a session | `Foreman` | session sheep | no |
| sheep reply in a session | session sheep | `Foreman` | no |
| sheep to sheep `{from, to}` | sheep or `Foreman` (`capataz`) | sheep or `Foreman` | no |
| gate request in a session | session sheep | `Foreman` | yes |
| system message | — | — | no event |

A sheep endpoint must be a `BotId` present in the latest snapshot roster. An
endpoint that fails either check produces no event.

## 6. What this does not cover

- In the default `sheeps chat` setup (name `mimosa`) no tile can be named, so **no
  event is emitted**. The wiring is real and tested, but on a stock install the
  canvas stays still for messages.
- Herdr-run sheep (`sheeps.bot_id`) and chat sheep (`sheeps.bot`) are separate
  identities. Joining them needs a producer change, not a reader change.
- `MessageEvent` has no kind field beyond `gate`, so chat, mention and handoff are
  not distinguished on the canvas. Mentions and handoffs have no source today.
