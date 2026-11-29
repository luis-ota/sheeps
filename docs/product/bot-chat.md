# Bot chat

**Status:** product proposal, not approved. **Implementation:** the chat ships inside the `sheeps` binary (`crates/sheeps/src/chat`); milestones and their state are tracked in the [engineering plan](../engineering/bot-chat-plan.md). Sections of this document beyond that plan are not implemented.
**Date:** 2026-11-25.
**Basis:** interaction grammar studied in the OpenCode V2 TUI, version `2.4.1`, commit `45b5bd4` (MIT), plus the internal studies of `herdr-core` and TUI patterns. Only the grammar is borrowed; no OpenCode code, assets or branding is reused.
**Companion:** [bot chat engineering plan](../engineering/bot-chat-plan.md).

## 1. what this surface is

The bot chat is where a human talks to sheep and reviews their work. It is not a chat log with a terminal attached. It is the **work record** of a flock: who was asked what, what ran, what came back, what needs a decision, and what it cost.

Three units define the surface:

| unit | meaning | owned by |
|---|---|---|
| **flock** | the scope: one pasture (repository or directory), a team of sheep, one fence (policy) | sheeps |
| **session** | one conversation between the human and one sheep, with durable history | sheeps |
| **turn** | one delivered message plus everything the sheep did in response | sheeps, observed through the adapter |

Nothing in the surface is global. There is no "current session" outside a flock, and no message without an author.

The grammar in one sentence: **every message is a durable delivery, every risky action is a visible gate, and every number has a source.**

## 2. guarantees

The chat is defined by five guarantees. A feature that breaks one of them does not ship, regardless of how useful it looks.

1. **no message is lost.** A sent message is written to durable storage before anything is dispatched; delivery is confirmed by the adapter, and an unconfirmed delivery is shown as `unknown`, never as delivered.
2. **nothing sensitive runs without a decision.** High-risk actions stop at a gate that replaces the composer, show the exact action, and are recorded with who decided, when and with what scope.
3. **nothing is invented.** Cost, tokens, context, completion and health are `unknown` when the adapter does not report them. The UI never derives them from terminal bytes, silence or an exit code alone.
4. **the terminal never breaks.** Normal exit, error, `SIGINT`, `SIGTERM` and panic all restore cursor, mouse reporting, alternate screen and title.
5. **it works at 80x24, in 16 colors, with `NO_COLOR`.** No essential action requires a wide terminal, truecolor, unicode art or a mouse.

Two supporting rules follow from them:

- **authorship is mandatory.** Human, sheep and system messages are never visually or structurally confused.
- **the conversation is the center.** The left sidebar is for the flock; there is no fixed right-hand metadata sidebar competing for width.

## 3. layout

### 3.1 wide layout

```text
┌─ flock ─────────────┬─────────────────────────────────────────────────────────┐
│ ▸ mimosa   working  │ mimosa · implementer        gate 1 · queue 2 · 04m12s   │
│   pudim    gate !   ├─────────────────────────────────────────────────────────┤
│   nuvem    ready    │ you · 14:02                                             │
│   canela   unknown  │ fix the retry in the client and run the tests           │
│                     │                                                         │
│                     │ mimosa · 14:02                                          │
│                     │ reading client/src/retry.ts                             │
│                     │ ┌ ran ────────────────────────────────────────────────┐ │
│                     │ │ cargo test retry            ok · 12.4s              │ │
│                     │ │ 18 passed, 0 failed                                 │ │
│                     │ └─────────────────────────────────────────────────────┘ │
│                     │ the retry now backs off...                              │
│                     │                                                         │
│                     ├─────────────────────────────────────────────────────────┤
│                     │ > _                                                     │
│                     ├─────────────────────────────────────────────────────────┤
│                     │ enter send · ctrl+enter queue · esc stop · ctrl+p cmd    │
└─────────────────────┴─────────────────────────────────────────────────────────┘
```

### 3.2 regions

| region | content | behavior |
|---|---|---|
| flock sidebar | sheep name, role, state word, pending gates, queue depth | primary navigation; collapsible with `ctrl+b`; never reorders on its own |
| session header | sheep, role, gate count, queue depth, elapsed time | one line, always textual |
| timeline | messages and action cards, newest at the bottom | independent scroll, follow mode, new-content counter |
| gate area | the pending approval, when one exists | **replaces** the composer; cannot be dismissed |
| composer | multiline input, hints, slash autocomplete | anchored at the bottom, max ~8 visible lines |
| hint line | one line of context-sensitive shortcuts | never a footer with ten bindings |

### 3.3 narrow layout

Below ~100 columns the sidebar collapses to a one-line flock strip (`▸ mimosa working · pudim gate! · +3`) that opens as an overlay with `ctrl+b`. At 80x24 the timeline keeps at least 12 rows, the composer at least 3, and the hint line exactly 1. No action becomes unreachable when the layout compresses.

### 3.4 width rules

- The sidebar takes at most 28 columns and at least 18; it never takes more than a third of the terminal.
- Long names truncate with an ellipsis in the middle; the full name is available on focus and in `/diag`.
- Sheep ids, session ids and paths are never abbreviated inside artifacts, exports or audit records.

## 4. timeline

### 4.1 authorship

Every block carries a textual author line: `you`, `<sheep>`, or `system`. Color and border reinforce it, but a reader without color must still tell them apart.

| origin | marker | example |
|---|---|---|
| human | `you` | `you · 14:02` |
| sheep | sheep name | `mimosa · 14:02` |
| system | `system` | `system · adapter disconnected` |

A message written by one sheep to another is shown as `mimosa → pudim` and is **never** counted as human speech. It cannot answer a gate and it cannot approve anything.

### 4.2 parts

A message is a sequence of typed parts, rendered by type:

| part | rendering |
|---|---|
| `text` | paragraph with markdown when the adapter emits markdown; plain fallback otherwise |
| `action` | card with the command, working directory, status, duration and truncated output |
| `artifact` | reference chip (`diff`, `log`, `checks`, `review.md`) that opens the artifact |
| `system` | inline state line, visually quieter than speech |
| `reasoning` | collapsed block, phase 2, only when the adapter provides it |

**Never fabricate reasoning.** If the adapter does not expose it, the UI hides the block entirely.

### 4.3 action cards

The action card is the visual unit of work, adapted from the OpenCode tool card:

```text
┌ ran ────────────────────────────────────────────────┐
│ cargo test retry                    ok · 12.4s      │
│ ~/dev/sheeps                                        │
│ 18 passed, 0 failed                                 │
│                                        [enter] open │
└─────────────────────────────────────────────────────┘
```

Rules:

- the first line always answers what ran and how it ended: `ok`, `failed`, `cancelled`, `unknown`;
- `unknown` is a valid and common outcome; it is never styled as success;
- output is truncated to a few lines by default; expanding shows the full capture plus `session_id`, `message_id`, `turn_id`, `attempt` and exit code when known;
- duration appears only when both start and end are known;
- a card for a still-running action does not animate; it carries the word `running` and a static spinner frame.

### 4.4 turns

A subtle separator marks a new turn and shows how many items are queued behind it (`— turn 3 · 2 queued`). Turn boundaries come from the control plane, not from blank lines in terminal output.

### 4.5 streaming

Streaming is optional and adapter-declared. When an adapter streams, text grows in place and the action card updates in place. When it does not, the message appears in blocks. The layout, scroll behavior and copy commands behave identically either way.

### 4.6 errors

Errors are classified and shown with a next action:

| class | example | offered action |
|---|---|---|
| transport | coordinator or core socket closed | reconnect |
| adapter | adapter crashed or protocol mismatch | inspect, restart adapter |
| sheep | the CLI reported an error or exited non-zero | retry turn, show log |
| policy | action denied or gate expired | request again, open gate |

Retry is never automatic after a turn started. Restarting something that may already have run an external action is a human decision.

### 4.7 scroll, follow and copy

- follow mode is active while the viewport is at the bottom; it suspends when the human scrolls up;
- new content while scrolled up shows `↓ 3 new`; `esc` or clicking the counter returns to the bottom;
- `pgup`/`pgdn` and wheel scroll the timeline, not the whole screen;
- `y` copies the focused block; `/copy last` copies the last sheep reply;
- a copy action always confirms visibly (`copied 812 bytes`) and never copies hidden markup;
- history is paginated by the control plane; the UI never loads an entire session at once.

### 4.8 timestamps

Relative time (`2m`) in lists, absolute time (`14:02`) in the author line, full ISO timestamp with timezone in the expanded detail. No timestamp on every wrapped line.

## 5. composer and send semantics

### 5.1 editing

| action | key | notes |
|---|---|---|
| send | `enter` | when idle |
| queue | `ctrl+enter` | the explicit, always-available way to enqueue |
| newline | `shift+enter`, `ctrl+j` | both must work; `shift+enter` alone is not acceptable |
| stop / cancel | `esc`, twice | first press requests cancel, second confirms |
| history | `up` / `down` | per session, persisted, global history as secondary |
| commands | `/` at start of a word | opens the command list with descriptions |
| mention sheep | `@` | inserts a sheep of the flock as an explicit recipient |
| clear | `ctrl+u` | clears the current line, never the draft silently |
| palette | `ctrl+p` | opens the command palette |

Drafts are stored per session in SQLite and survive session switching, TUI restart and crash. A draft is restored with the exact cursor position.

### 5.2 send, queue, stop

This is the most important decision in the surface, and it deliberately differs from the OpenCode default.

| session state | `enter` | `ctrl+enter` | `esc` |
|---|---|---|---|
| idle, no gate | dispatch the turn | enqueue | clear selection, then nothing |
| working | **enqueue** | enqueue | request cancel |
| awaiting gate | blocked; hint says `resolve the gate` | blocked | move focus inside the gate |
| disconnected | blocked with reason and `reconnect` action | enqueue | back |
| unknown | allowed; the UI warns that the previous turn is unresolved | enqueue | back |

Why `enter` queues while the sheep is busy: sheep run inside a PTY owned by `herdr-core`. Writing into the stdin of an interactive program mid-turn is, at best, input for the wrong prompt and, at worst, state corruption. **Steering mid-turn is opt-in**, available only when the adapter declares `steer = true` with documented semantics, and is never the default.

### 5.3 queue visibility

Queue state is always visible as text, close to the composer:

- `queue 2` in the session header, with `[enter] view` on the counter;
- `/queue` opens the list with each item's state word (`queued`, `sending`, `delivered`, `failed`, `unknown`) and age;
- an item can be cancelled before dispatch; after dispatch the action becomes `cancel requested`, which depends on the adapter and is recorded either way;
- `unknown` items are actionable: `mark delivered` (with a note) or `resend` (creates a new item marked `resend of #12`).

The full delivery model lives in the [engineering plan](../engineering/bot-chat-plan.md#6-durable-delivery-queue).

### 5.4 what the composer does not do

- no free shell. There is no `!` prefix. Commands with side effects come from declared adapter actions and pass through the gate model;
- no model or provider picker. The sheep is configured outside the conversation;
- no attachments or images in the MVP (phase 2);
- no silent "clear conversation". Destructive actions ask for confirmation.

## 6. gates

A gate is the human decision point for an action with external or destructive effect.

### 6.0 action mediation is opt-in: default deny

Chat action mediation is **off by default**. The coordinator asks the adapter for its requested actions only when the capataz has written an explicit, versioned allowlist and a human has confirmed that exact revision. Without such a policy:

- `take_requested_actions` is never called; there is no poll, no gate and no action;
- the live fence is restrictive, with an empty rule set;
- no action is authorized, including classes `read` and `write`.

An allowlist is a TOML file passed to `sheeps chat --action-policy <PATH>`. It names one sheep and one workspace, carries a version, and lists exact argv families. It is strict: unknown keys and unsupported schema versions are errors, not silent permissions. Empty rules mean default deny too. Confirmation happens only inside the trusted chat TUI: it displays the complete rule set, fingerprint, and one-time nonce, and accepts the confirmation key only after the sealed renderer capability proves the entire review fit on screen and was flushed. There is no CLI confirmation flag or nonce-on-stdin path; a PTY transcript or a typed nonce alone is not confirmation evidence. This boundary assumes the `sheeps` executable and its in-process TUI renderer are trusted; it is not isolation against a compromised binary or injected code in that process. The durable audit log records fingerprint, version, sheep, workspace, authenticated local human, and displayed nonce. Every authorization boundary rechecks the latest shared durable confirmation, so a replacement made by another coordinator invalidates old in-memory policy and pending gates. Changing any rule or version changes the hash, so a new human confirmation is required before mediation resumes.

Every proposed action carries the authenticated session and originating turn. The coordinator rejects a delayed or mismatched proposal before policy evaluation or grant lookup; it never attaches an accumulated action to whichever turn happens to be current. Every accepted proposal is evaluated in a fixed order: adapter capability, fence verdict (fail closed, including executable subcommands), then turn-bound grants. No action ever runs on "it was only a read": anything not already covered by a human-approved grant opens a gate. A decision is accepted only from the TUI render path, with the nonce the coordinator issued for that gate and the display mark written by that path. Grants (`once` and `turn`) are bound to the turn that asked; another turn or another session cannot use them, a `once` grant is consumed by exactly one action, and all non-flock grants are revoked in the same transaction that closes the turn.

### 6.1 the gate replaces the composer

While a gate is pending, the composer area shows the gate instead:

```text
┌ gate 7 · mimosa · push ──────────────────────────────────────────────┐
│ git push origin fix/retry                                            │
│ ~/dev/sheeps · risk: network · expires in 8m                         │
│ reason: 18 tests passed, diff reviewed                               │
│ touches: branch fix/retry -> origin                                  │
│                                                                      │
│ [a] approve once   [t] this turn   [f] this flock   [d] deny         │
└──────────────────────────────────────────────────────────────────────┘
```

- it cannot be dismissed with `esc`; `esc` only moves focus inside it;
- `enter` never approves on its own; approval requires `a`, `t` or `f` **after** the exact command is visible;
- there is one visible gate at a time, with `1 of 3` when more are pending; the sidebar and header show the count;
- the pending gate always raises a system notification, because it blocks work;
- an expired gate turns into `denied by expiry` and the sheep is told so.

### 6.2 decision scopes

| scope | meaning | default validity |
|---|---|---|
| once | this exact action, this attempt | 10 minutes |
| turn | this action family for the current turn | until the turn ends |
| flock | this action family for the flock | 1 hour, revocable in `/diag` / `sheep grants` |

A grant is bound to a canonical hash of the action, the working directory and the affected paths. If any of them changes, the grant does not apply and a new gate appears. `once` and `turn` grants are also bound to the turn that asked for them: they are revoked when that turn ends, and they never authorize a request from another turn or session. A `once` grant is consumed by one action and is then worthless.

`allow all` does not exist in the UI, and there is no `autoaccept` key in the configuration. A configuration that tries to set one fails validation with an explicit message.

### 6.3 deny

Deny is a first-class action. It takes an optional reason, ends the action, informs the sheep with the reason, and is audited. Denying is never rendered as "cancel" and never leaves the action in a runnable state.

### 6.4 what a gate can and cannot protect

A gate is a **guardrail, not a sandbox**. The sheep runs with the permissions of the user that started the core, and an arbitrary shell can bypass policy. Therefore:

- gates protect **structured, mediated actions** the adapter asks sheeps to perform: push, publish, deploy, delete, pay, change permissions, run a command outside the fence;
- prompts raised inside the sheep's own CLI are shown as `waiting for you in the terminal`, with an attach action; they are not converted into a sheeps gate and are not approved by the chat;
- `sudo`, merge, deploy, rollback and destructive deletion are always gated, with no reusable rule;
- real isolation requires a container, VM or separate Unix user. The interface says `trusted local session`, never "secure".

### 6.5 audit

Every gate records: who asked, what exactly was requested, the risk class, the policy version, the affected paths, the decision, the scope, who decided, when, and the reason. The chat shows a one-line receipt (`approved once by you · 14:07`), and the full record is in the trail.

## 7. sessions, sheep and flock

| concept | rule |
|---|---|
| flock | one pasture + team + fence; selected on start; the sidebar is its index |
| session | exactly one sheep; created with `/new <sheep>`; a sheep can have several sessions |
| open sessions | shown in the sidebar under their sheep; switching is instant and keeps draft, scroll and follow state |
| resume | durable id; `sheep --session <id>` or the session picker; state is reconciled first |
| title | derived from the first goal, lowercase, editable with `/rename` |
| tabs | phase 2; the sidebar already provides navigation in the MVP |
| archive | reversible; nothing is deleted by default; archived sessions leave the default list |
| fork | phase 2; new session id with a frozen snapshot of context |
| bot-to-bot | allowed inside the flock, always marked `sheep`, never answers gates |
| registered identity | `sheeps chat --bot <name>` keeps the name as the display name. When an active bot with that exact name exists in the `bots` table, the session also pins that bot's identity (`sheep_bot_id`) when it is opened or resumed, and the canvas can show the sheep. The name is global, not per flock, and the match is case-sensitive. A name with no active bot runs as before and creates no bot. `sheeps bots add <name>` is the only way to register one (see below). The pin cannot be changed or cleared, even by a later rename or archive. See `docs/product/canvas.md` §5 |

### 7.1 registering a sheep

Registration is explicit, from the CLI. A chat never registers a sheep itself.

```sh
sheeps onboarding          # once: bot writes wait for a finished onboarding
sheeps bots add mimosa     # prints: added mimosa <BOT_ID>
sheeps chat --bot mimosa   # the session pins <BOT_ID>
sheeps bots list           # active bots; --all adds archived ones; --json for scripts
sheeps bots archive mimosa # by name or id; nothing is deleted, pins are kept
```

- Names follow the chat's `--bot` rule, matched exactly: no empty name, at most
  200 bytes, no spaces at either end. Internal spaces are fine.
  Refused on top of that, in this order:
  - any control, zero-width or bidi format character (the terminal would show
    two names as the same text), and any whitespace other than the ASCII space,
    such as U+2028, U+2029 or a no-break space;
  - a name that parses as a bot id in either letter case (so an id always means
    that bot);
  - a name that mixes scripts. Each name uses one script of Latin, Greek or
    Cyrillic, plus the common characters: digits, space, `-`, `_` and `.`. A
    Cyrillic `а` in a Latin word is refused as a lookalike. Latin accents
    (`canela`, `pudim`, `ñandú`) and names written only in Cyrillic or Greek
    are accepted.
  - a character outside that set, such as another script (Han, Arabic) or
    punctuation like `!` or an emoji. This is a deliberate limit for now: it
    keeps the check small and explainable, and a wider script set can be added
    with its own tests.
  - a name that is not in Unicode NFC, such as `e` + U+0301 for `é`: the
    composed form is the name. A name that changes under NFKC is refused too:
    fullwidth letters, ordinal indicators (`ª`), long s (`ſ`), digraphs and
    mathematical letters all have a plainer form.
  - a combining mark that does not follow a letter (at the start, or after a
    digit, space or dot), more than two marks on one letter, and the overlay
    marks U+0334 to U+0338, which draw a stroke that imitates another letter
    (`o` with U+0338 reads as `ø`). U+034F, the combining grapheme joiner, is
    refused as an unsupported character.

Residual risk, accepted for v0.1.0. The script rule stops mixed-script
lookalikes, but not a name written entirely in one allowed script that imitates
a common word of that script: Cyrillic `ѕеа` for Latin `sea`, or a dotless `ı`
inside a Latin word. The check does not compare skeletons, so it does not see
them. Opening the script set to others, and comparing UTS #39 skeletons for
confusables, is planned for v0.2; it needs its own tests and a list of the
confusable pairs it blocks.
- A name held by an active bot is refused. A name held by an archived bot is also
  refused: archived names stay taken, since there is no rename or delete yet.
- Archiving keeps every pin already made. A new session with an archived name is
  not pinned, and it runs as before.
- Registering while a chat is open does not pin that chat. The pin is set when a
  session is opened, so run `sheeps chat --bot <name>` again after `bots add`.
- The store has one writer. A running `sheeps chat` holds it, and `bots add` and
  `bots archive` then stop at once with "the store is busy"; close the chat and
  run them again. `bots list` only reads, so it works at any time, and it prints
  "no bots yet" when the store does not exist.
- Shared namespace with automation. The automation edge (`sheeps-server`) finds a
  sheep by the same `bots` name, active rows only. It creates runs only for a bot
  that also has a `bot_versions` row, and `bots add` writes none, so a registered
  name cannot run anything through it today. The `sheeps` binary does not link
  `sheeps-server`, so no `sheeps` command reaches that path. When a bot version
  command exists, a name registered here becomes runnable there.
- What pulses still do not cover is in `docs/product/canvas.md` §9.

Exit codes of `sheeps bots`:

| code | meaning |
|---|---|
| 0 | done, or nothing to do (`archive` of an archived bot, `list` with no store) |
| 2 | invalid name or usage |
| 3 | store or config failure, including a busy store |
| 4 | no bot with that name or id |
| 5 | name taken: by an active bot, or by an archived one |
| 6 | onboarding not finished; writes are refused |

Session states, as words the human sees:

| word | meaning |
|---|---|
| `ready` | idle and able to receive a message |
| `working` | a turn is in progress |
| `gate` | waiting for a human decision |
| `queued` | idle, with items waiting |
| `paused` | intentionally paused by the human; queue holds |
| `disconnected` | adapter or terminal is gone; work did not continue |
| `unknown` | the adapter cannot confirm the state; never shown as success |
| `archived` | hidden from the default list, recoverable |

`disconnected` is not `failed`: the session and its history are preserved, and the human decides whether to reconnect, resend or archive.

## 8. commands

The palette (`ctrl+p`, or `:` outside the composer) is the index of every named action. If an action is not in the palette, it does not exist for the human.

- searchable by name and description, simple ranked substring in the MVP;
- grouped by section: session, flock, sheep, review, config;
- contextual: an inapplicable action is shown disabled with the reason (`no gate pending`);
- each entry shows its shortcut, taken from the same registry that binds the keys;
- the help overlay is generated from the same registry, so palette, help and bindings never drift.

### 8.1 slash commands

| command | effect |
|---|---|
| `/help` | shortcuts and commands |
| `/bots` | sheep in the flock, roles, states, queue and gate counts |
| `/sessions` | sessions of the flock, searchable by title |
| `/new <sheep>` | new session with a sheep; without argument, opens the sheep picker |
| `/queue` | inspect, cancel or resend queued items |
| `/approve`, `/deny` | shortcuts that focus the pending gate; they never approve without showing the action |
| `/diff [turn\|working\|branch]` | review changes; defaults to the current turn |
| `/log` | raw session log from adapter and sheep, redacted |
| `/checks` | last lint/test/typecheck result of the turn |
| `/export [md\|json]` | export the session or the current turn |
| `/diag` | ids, adapter, capabilities, versions, grants; copyable |
| `/rename <title>` | rename the session |
| `/quit` | leave; confirms when work is active |

Deliberately absent: `/models`, `/connect`, `/share`, `/unshare`, `/init`, `/compact`, `/themes`, `/editor` (the last two are phase 2).

## 9. keys and mouse

Defaults work in a plain terminal, with no leader key. `ctrl+x` as a prefix collides with readline habits and adds a learning step for no gain.

| action | default |
|---|---|
| send | `enter` |
| queue | `ctrl+enter` |
| newline | `shift+enter`, `ctrl+j` |
| stop | `esc` twice |
| palette | `ctrl+p` |
| commands | `/` |
| search | `/` outside the composer, `ctrl+f` |
| approve / deny | `a` / `d` inside the gate, or arrows + `enter` |
| copy focused block | `y` |
| toggle sidebar | `ctrl+b` |
| previous / next session | `ctrl+[` / `ctrl+]` |
| help | `?` |
| quit | `ctrl+q`, with confirmation when work is active |

Mouse is on by default: click selects, click on the gate buttons decides, wheel scrolls the region under the pointer, click on the queue counter opens the queue. `shift` always falls back to native terminal selection, and a shortcut (`ctrl+s` hint in help) toggles mouse reporting off entirely.

There is no action that requires memorized coordinates, no action reachable only by mouse, and no action reachable only by a wide terminal.

## 10. status, cost and context

The status line answers, per session: who is this sheep, what is it doing, what is waiting, and what do we know about cost.

- fields: sheep, role, state word, queue depth, gate count, elapsed turn time, tokens and cost **only when reported**;
- when the adapter does not report a metric, the field shows `—` and the detail says `adapter does not report`. It never shows an estimate, and it never derives tokens from bytes, lines or duration;
- `/diag` shows adapter id and version, capability manifest, terminal binding, session id, policy version and active grants, all copyable;
- notifications: gate pending is **always** notified; end of turn is notified only when the window is unfocused; a focus mode in phase 2 can suppress end-of-turn but never a gate;
- the terminal title reflects the flock aggregate (`sheeps · 2 working · 1 gate`) in phase 2, never message content.

## 11. review and artifacts

The review loop is part of the chat, not a separate application:

| artifact | source | use |
|---|---|---|
| turn diff | files changed during this turn, per sheep write scope | the unit of review |
| working diff | current dirty tree | what exists right now |
| branch diff | against base branch | what the branch will merge |
| turn log | adapter output, redacted | diagnosing a failure |
| checks | latest lint/test/typecheck result | evidence for accept/deny |
| export | markdown or json of a turn or session | sharing and archiving |

Review rules:

- opening `/diff` shows files, then hunks, with `n`/`p` for next/previous file and a summary line;
- a turn diff is authoritative only for the sheep's declared write scope; changes outside it are flagged;
- approving a diff in the chat does not merge anything; merge and push remain separate gated actions;
- the MVP does not use git snapshots as an undo mechanism. Undo is a scoped, journaled operation, phase 2, and refuses when there is concurrent change outside the scope;
- comment-on-hunk review is phase 2.

## 12. copy and visual rules

- every visible string is lowercase, including headings, buttons, states and sheep names;
- ids, commands, paths, model names and third-party output keep their original case;
- states are words first: color, icon and motion only reinforce them;
- `unknown` has its own neutral style and never borrows the success style;
- no blinking, no marquee, no looping idle animation; the composer caret is the only continuous motion;
- border style distinguishes focus as well as color;
- art degrades to ASCII when the terminal lacks the glyphs;
- errors say what happened, what is preserved and what to do next.

## 13. deliberately out of scope

| item | reason |
|---|---|
| model, provider, variant or "speed" selection | the sheep is configured outside the conversation; sheeps orchestrates bots, not models |
| MCP management, JS plugins, code mode | internal to the sheep; a single Rust binary does not host UI plugins |
| pairing, web, remote sharing | local-first; SSH covers remote access |
| auto-accept of any permission | contradicts audit and deny-by-default |
| git snapshot undo as a global mechanism | several sheep share one worktree; global rollback is dangerous |
| free shell in the composer | risk surface without a clear benefit |
| right-hand metadata sidebar | competes with the flock sidebar, which is the product |
| usage plans and billing | sheeps is not a model subscription client |

## 14. scope by milestone

The build order and exit criteria are in the [engineering plan](../engineering/bot-chat-plan.md#10-milestones).

| milestone | what the human can do |
|---|---|
| M0 | open the chat at 80x24, see the flock, type, leave with a clean terminal |
| M1 | read a real conversation with authorship, action cards, follow and copy |
| M2 | send, queue, cancel and resume without losing a message |
| M3 | approve or deny exact actions with audit |
| M4 | review the turn diff, log and checks; export |
| M5 | reach every action by palette, help, diag and notifications |
| M6 | survive adapter mismatch, dead terminals and reconnect without inventing state |

Phase 2 (tabs, search, attachments, undo/redo, comments on hunks, custom themes, configurable keys) starts only after the MVP is stable in real use.

## 15. acceptance criteria

- [ ] the chat opens at 80x24 with no clipping, and every action is reachable from the palette.
- [ ] killing the TUI mid-turn and reopening shows an intact history, the in-flight item as `unknown`, and every earlier message present.
- [ ] a pending gate cannot be ignored or dismissed; `enter` alone never approves; denying informs the sheep with the reason.
- [ ] no screen shows a token count, cost or completion derived from terminal bytes; missing data reads `—` with an explanation.
- [ ] normal exit, `ctrl+c`, `SIGTERM` and panic restore cursor, mouse reporting, alternate screen and title.
- [ ] `NO_COLOR=1` and `TERM=dumb` degrade without hiding actions or states.
- [ ] the audit trail answers who asked, what ran, who approved, when, and with what scope.
- [ ] a message sent while working is queued and survives a coordinator restart.
- [ ] every visible action has a keyboard equivalent and a stable click area.
- [ ] resize at any moment preserves selection, draft, cursor and scroll position.

## 16. open questions

1. Should a session survive the death of its terminal by reattaching to a new one, or only by explicit resume?
2. Who may approve besides the local human: a reviewer sheep with a management role, or nobody in the MVP?
3. Is the flock sidebar enough navigation, or do open sessions need tabs earlier than phase 2?
4. How much of the raw terminal log should be visible by default before redaction becomes the main cost?
5. What is the default retention for turn logs and exports?
6. Does the human expect one conversation per sheep, or several parallel goals per sheep from day one?

## 17. references

- OpenCode V2 TUI `2.4.1`, commit `45b5bd4`, MIT: documentation for CLI, TUI, configuration, keybinds, permissions, agents, attachments, compaction, snapshots and commands; source read for timeline, composer, session tabs, diff viewer, keymap and `session-inbox` semantics. Studied on 2026-11-25.
- [Herdr core study](../research/herdr-core.md): runtime limits, events, status and reconciliation.
- [TUI UX patterns](../research/tui-ux-patterns.md): layout, scrolling, state and command patterns.
- [TUI direction](tui-direction.md): visual language, sheep identity, onboarding and interaction requirements.
- [Product and MVP](mvp.md): domain terms, fence profiles, gate rules and MVP scope.
- [Automation and webhook experience](automation.md): the same control plane seen from the automation surface.
