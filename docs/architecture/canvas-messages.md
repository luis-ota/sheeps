# Canvas message source

**Status:** phase 1 (investigation) done; phase 2 wires the chat store as the source, and the chat identity join (§3) is implemented.
**Scope:** `RuntimePort::drain_message_events` for the canvas (see `docs/product/canvas.md` §5 and §9).

## 1. What the canvas needs

`MessageEvent { from: Endpoint, to: Endpoint, gate }`, where an `Endpoint` is
either `Foreman` (bento, the human's side) or `Sheep(BotId)`. The canvas draws a
pulse only between endpoints that are tiles on the canvas. A source must therefore
identify both ends by an id the canvas can resolve, or emit nothing.

## 2. Candidate sources in the current code

| source | real writer today | emitter / receiver identifiable | verdict |
|---|---|---|---|
| chat `messages`, `origin = human` (composer) | `sheeps chat` → `ChatCoordinator::submit` → `submit_chat_message` | receiver: `chat_sessions.sheep_bot_id` (pinned, §3); sender: the human, the foreman side | **used** (only for a registered bot) |
| chat `messages`, `origin = sheep` (sheep reply) | none: no production path writes it | sender: `chat_sessions.sheep_bot_id` | included in the mapping, no traffic today |
| chat `messages`, `origin = sheep_to_sheep {from,to}` | none: only the domain type and tests | `from`/`to` are sheep names | **used** if written; no traffic today |
| chat `messages`, `origin = system` | `ChatCoordinator::system_message` (turn, gate, delivery notices) | none (no sheep is the author) | **skipped**: not traffic between endpoints |
| chat `chat_approvals` (gate request) | `ChatCoordinator` `request_chat_approval` (`actions.rs`) | sender: `chat_sessions.sheep_bot_id` (pinned); receiver: the human | **used** (only for a pinned session) → pulse to the foreman, `gate = true` |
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
  `sheeps.bot`. That name is not an identity.

Before this change a chat sheep never had a tile, so no event could name it. The
source emits only when a session's pinned `sheep_bot_id` is a `BotId` on the
roster. Nothing guesses names, and nothing invents an id.

**Chosen join (implemented).** The join is made by the chat side, not by the
reader:

- When a session is opened or resumed, the coordinator looks up the session's
  name in `bots` with `archived_at_ms IS NULL` (`active_bot_id_by_name`). It never
  creates a bot. A match is pinned once into `chat_sessions.sheep_bot_id`
  (migration 0014, a new column). The display name `chat_sessions.bot_id` is not
  reused: it is a title, a search key and a policy match.
- The session's terminal is spawned with `sheeps.bot_id = <ULID>` as well as
  `sheeps.bot`. `RunOwnership` needs run, attempt and spawn labels too, so the
  chat terminal never reads as a run, and `cancel` and reconcile do not touch it.
- The reader takes only `cs.sheep_bot_id`. A session without a pin is read past
  (its cursor advances) and produces no record. The display name is never an
  endpoint, not even as a fallback.
- The pin is protected by a trigger in migration 0014: once set it cannot be
  changed or cleared, so a rename or archive of the bot never re-points a session.

**Current state:** the only production writer of `bots` is `sheeps bots add
<name>`. It creates an active bot with a fresh ULID and refuses a name that an
active or archived bot already holds. `sheeps bots archive` sets
`archived_at_ms` and deletes nothing. A chat never creates a bot. With that row
the bridge works end to end: a session opened with the same `--bot` name is
pinned, its terminal carries `sheeps.bot_id`, and its human messages become
foreman-to-tile events. A session with an unregistered name stays as before and
emits nothing. So does a session opened before the pin existed that has not been
opened again since its bot was added: the pin is set on the next open. A terminal
opened before the pin is patched with the label on its next ensure. The
`--bot <ULID>` path is still not a separate option: the identity comes from the
name lookup.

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

- In the default `sheeps chat` setup (name `mimosa`) a tile and pulses exist only
  when a bot named `mimosa` is registered and active in `bots`: run
  `sheeps bots add mimosa` once. Without it, **no event is emitted**.
- Pulses for sheep replies, sheep-to-sheep messages, mentions and handoffs are
  still not emitted, even for a registered sheep: they have no production writer
  (see `docs/product/canvas.md` §5 and §9).
- `bots.name` is globally unique, not scoped to a flock. The lookup is exact and
  case-sensitive, like that constraint.
- Herdr-run sheep (`sheeps.bot_id` with a run) and chat sheep (a chat terminal
  with `sheeps.bot_id` and no run) share the identity space but not the
  ownership: a chat tile cannot be attached from the canvas.
- `MessageEvent` has no kind field beyond `gate`, so chat, mention and handoff are
  not distinguished on the canvas. Mentions and handoffs have no source today.
