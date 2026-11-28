# Bot chat engineering plan

**Status:** M0–M3 implemented and merged with reservations; M4-1..M4-6 are fixed, and M4–M6 remain planned.
**Date:** 2026-11-25.
**Scope:** the chat surface, its control-plane domain, the durability guarantees and the adapter contract. Build order M0–M6, tests and acceptance criteria.
**Companions:** [bot chat product](../product/bot-chat.md), [engineering foundation](foundation.md), [target architecture](../architecture/target.md), [herdr-core study](../research/herdr-core.md), [implementation notes](bot-chat-m0-m3-notes.md).

**Integration condition.** M4-1..M4-6 are fixed. Action mediation is wired into the coordinator tick, but it is opt-in and default deny: `ChatAdapter::take_requested_actions` is called only when a versioned allowlist was written explicitly for one sheep and one workspace and a human confirmed that exact revision. With no confirmed policy, the live policy stays `FencePolicy::restrictive`, its allowlist is empty and no action is polled, gated or executed. Even inside a confirmed policy, evaluation never authorizes `read` or `write` automatically: only a human-approved, turn-bound grant can release an action; everything else opens a gate that requires nonce-bound display evidence.

## 1. constraints

The plan is only valid under these constraints. If one changes, the affected milestone is re-planned, not silently adapted.

| # | constraint | consequence |
|---|---|---|
| C1 | SQLite is the authoritative store; `herdr-core` is a PTY runtime, not a database | every fact shown in the chat is read from sheeps, never rebuilt from terminal bytes |
| C2 | the TUI talks to the coordinator, never to `hc` directly | the adapter is the only component allowed to call the core |
| C3 | one writer per flock (`sheeps serve`) | chat mutations are commands to the coordinator, not direct writes from the TUI |
| C4 | a message is durable before it is dispatched | no fire-and-forget `terminal.send` |
| C5 | at most one in-flight turn per session | no overlapping turns in the same PTY |
| C6 | delivery confirmation must come from the adapter with evidence | `acked` requires recorded evidence, never "bytes written" |
| C7 | unknown is a first-class, visible state | the UI, the store and the policy all handle it explicitly |
| C8 | the terminal is restored on every exit path | RAII guard plus panic hook plus signal handling |
| C9 | the surface works at 80x24, 16 colors, `NO_COLOR` | layout and rendering are tested in that matrix |
| C10 | `herdr-core` API compatibility is negotiated, not assumed | `hc 0.1.22`, protocol generation 1, preview schema |

## 2. architecture

```text
┌────────────────────────────┐
│ sheeps TUI (ratatui)       │
│ view model · palette · gate│
└─────────────┬──────────────┘
              │ local RPC (commands) + event stream (session events)
┌─────────────▼──────────────────────────────────────────────┐
│ coordinator (`sheeps serve`)                               │
│                                                            │
│  chat domain (sheeps-core)                                 │
│    sessions · messages · queue · turns · approvals         │
│    policy · reconciler · audit                             │
│                                                            │
│  HerdrPort (sheeps-herdr)                                  │
│    ensure_terminal · send · read · interrupt · subscribe   │
└─────────────┬──────────────────────────────────────────────┘
              │ JSON-RPC over the local socket/named pipe
┌─────────────▼──────────────┐
│ herdr-core (`hc`)          │
│  holders · PTYs · events   │
└─────────────┬──────────────┘
              │
      sheep CLIs (opencode, claude, codex, pi, ...)
```

Ownership:

| component | owns | never does |
|---|---|---|
| TUI | rendering, input, hit areas, view model, drafts locally buffered | infer state, call `hc`, persist queue state |
| coordinator | queue, turns, approvals, policy, audit, reconciliation, sequence numbers | parse terminal output to decide success |
| `sheeps-herdr` | JSON-RPC transport, capability detection, core error mapping | hold domain state beyond the terminal binding |
| `herdr-core` | live terminals, processes, event delivery | be the source of truth for chat history or policy |

### 2.1 request path for one message

1. TUI sends `chat.submit {session_id, text, client_msg_id}`.
2. Coordinator opens one transaction: allocate `seq`, insert `messages`, `message_parts`, `queue_items` (`queued`), append `session_events`, commit.
3. TUI receives the new `seq` and renders the message as `queued`.
4. Dispatcher claims the item (`dispatching`), commits, then calls the adapter.
5. Adapter obtains or reuses the terminal binding and writes the delivery envelope.
6. Write returns: item becomes `dispatched`, a `turn` row is created, event emitted.
7. Adapter observes the start confirmation, writes `ack_evidence`, item becomes `acked`; the turn moves to `running`.
8. Adapter reports progress and completion; parts and turn outcome are appended with new `seq` values.
9. UI applies patches by `seq`, discarding duplicates and rejecting gaps.

Every step after step 2 is recoverable from the store alone. Nothing depends on the TUI being alive.

### 2.2 crates

| crate | new responsibilities |
|---|---|
| `sheeps` (binary) | chat route, chat widgets, gate widget, palette entries, keymap, terminal guard |
| `sheeps-core` | `chat` module: queue engine, turn lifecycle, approval engine, policy, reconciler, audit |
| `sheeps-chat-proof` | sealed render capability and `CommandEvidence`, created only by the trusted gate drawing boundary |
| `sheeps-herdr` | `ChatAdapter` trait implementation, capability manifest loading, terminal binding, event normalization |
| `sheeps-store` | migrations, repositories, sequence allocation, event log, backups |

`sheeps-core` stays free of `rusqlite` and `sheeps-herdr` types: the queue engine is a pure state machine over plain structs, with effects described as commands. This is what makes property testing possible.

## 3. data model

### 3.1 tables

All ids are ULIDs with a type prefix (`sess_`, `msg_`, `qi_`, `turn_`, `appr_`, `grt_`, `art_`, `evt_`). Timestamps are UTC ISO-8601 with milliseconds.

```sql
-- one conversation between one human and one sheep
sessions(
  id TEXT PRIMARY KEY,
  flock_id TEXT NOT NULL,
  bot_id TEXT NOT NULL,
  title TEXT NOT NULL,
  state TEXT NOT NULL,             -- ready|working|gate|queued|paused|disconnected|unknown|archived
  adapter_id TEXT NOT NULL,
  terminal_binding TEXT,           -- JSON: core_id, machine_id, terminal_id, generation
  last_seq INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  archived_at TEXT
);

messages(
  id TEXT PRIMARY KEY,
  session_id TEXT NOT NULL REFERENCES sessions(id),
  seq INTEGER NOT NULL,
  turn_id TEXT,
  origin TEXT NOT NULL,            -- human|sheep|system|sheep_to_sheep
  author_id TEXT,
  reply_to TEXT,
  created_at TEXT NOT NULL,
  UNIQUE(session_id, seq)
);

message_parts(
  id TEXT PRIMARY KEY,
  message_id TEXT NOT NULL REFERENCES messages(id),
  ordinal INTEGER NOT NULL,
  kind TEXT NOT NULL,              -- text|action|artifact|system|reasoning
  payload_json TEXT NOT NULL
);

turns(
  id TEXT PRIMARY KEY,
  session_id TEXT NOT NULL,
  request_message_id TEXT NOT NULL,
  queue_item_id TEXT NOT NULL,
  attempt INTEGER NOT NULL DEFAULT 1,
  state TEXT NOT NULL,             -- pending|running|completed|failed|cancelled|unknown
  outcome TEXT,                    -- succeeded|failed|cancelled|unknown
  started_at TEXT,
  ended_at TEXT,
  exit_code INTEGER,
  error_class TEXT,
  ack_evidence_json TEXT
);

queue_items(
  id TEXT PRIMARY KEY,
  session_id TEXT NOT NULL,
  seq INTEGER NOT NULL,
  state TEXT NOT NULL,             -- created|queued|dispatching|dispatched|acked|failed|unknown|cancelled
  body TEXT NOT NULL,
  attachments_json TEXT,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  dispatch_attempts INTEGER NOT NULL DEFAULT 0,
  dispatched_at TEXT,
  acked_at TEXT,
  ack_deadline_at TEXT,
  cancel_requested_at TEXT,
  retry_of TEXT,
  not_before TEXT,
  UNIQUE(session_id, seq)
);

approvals(
  id TEXT PRIMARY KEY,
  session_id TEXT NOT NULL,
  turn_id TEXT,
  action_kind TEXT NOT NULL,       -- push|exec|publish|deploy|delete|grant|other
  command_json TEXT NOT NULL,      -- canonicalized argv, cwd, paths, env refs
  command_hash TEXT NOT NULL,
  risk_class TEXT NOT NULL,        -- read|write|network|execute|destructive
  affected_paths_json TEXT,
  reason TEXT,
  policy_version TEXT NOT NULL,
  state TEXT NOT NULL,             -- pending|approved|denied|expired|superseded|cancelled
  scope TEXT,                      -- once|turn|flock
  requested_at TEXT NOT NULL,
  expires_at TEXT NOT NULL,
  decided_at TEXT,
  decided_by TEXT,
  decision_note TEXT
);

grants(
  id TEXT PRIMARY KEY,
  flock_id TEXT NOT NULL,
  session_id TEXT,
  approval_id TEXT NOT NULL,
  scope TEXT NOT NULL,             -- once|turn|flock
  action_kind TEXT NOT NULL,
  command_hash TEXT NOT NULL,
  paths_json TEXT,
  issued_by TEXT NOT NULL,         -- human identity only
  issued_at TEXT NOT NULL,
  expires_at TEXT NOT NULL,
  revoked_at TEXT
);

session_events(
  id TEXT PRIMARY KEY,
  session_id TEXT NOT NULL,
  seq INTEGER NOT NULL,
  kind TEXT NOT NULL,
  payload_json TEXT NOT NULL,
  created_at TEXT NOT NULL,
  UNIQUE(session_id, seq)
);

artifacts(
  id TEXT PRIMARY KEY,
  session_id TEXT NOT NULL,
  turn_id TEXT,
  kind TEXT NOT NULL,              -- diff_turn|diff_working|diff_branch|log|checks|export|review
  path TEXT,
  sha256 TEXT,
  bytes INTEGER,
  redacted INTEGER NOT NULL DEFAULT 1,
  created_at TEXT NOT NULL
);

audit_events(
  id TEXT PRIMARY KEY,
  at TEXT NOT NULL,
  actor_kind TEXT NOT NULL,        -- human|system|adapter|sheep
  actor_id TEXT,
  kind TEXT NOT NULL,              -- queue.accepted|queue.dispatched|queue.acked|queue.unknown|
                                   -- approval.requested|approval.decided|grant.issued|
                                   -- reconcile.*|adapter.capability|policy.denied
  subject_json TEXT NOT NULL,      -- ids only, never payload bodies
  prev_hash TEXT,
  hash TEXT NOT NULL
);

adapter_manifests(
  adapter_id TEXT NOT NULL,
  adapter_version TEXT NOT NULL,
  manifest_json TEXT NOT NULL,
  manifest_hash TEXT NOT NULL,
  fetched_at TEXT NOT NULL,
  PRIMARY KEY(adapter_id, adapter_version)
);

event_cursors(
  session_id TEXT PRIMARY KEY,
  core_id TEXT NOT NULL,
  last_core_seq INTEGER NOT NULL DEFAULT 0
);

drafts(
  session_id TEXT PRIMARY KEY,
  body TEXT NOT NULL,
  cursor INTEGER NOT NULL DEFAULT 0,
  updated_at TEXT NOT NULL
);
```

Notes:

- `seq` is allocated from `sessions.last_seq` inside the same transaction that writes the row. Per-session monotonicity is the contract; no global order is needed.
- `queue_items.seq` and `messages.seq` come from the same counter, so the timeline and the queue can be cross-referenced by number.
- `command_json` is the canonical form; `command_hash` is `sha256(command_json)`. Any change in argv, cwd, destination or affected paths produces a different hash and invalidates a grant.
- `audit_events.subject_json` contains ids, hashes and counts, never prompt text, file content or secrets or terminal output.
- `session_events` is the UI replay log. It is not the audit log: events are for rendering, audit is for accountability.
- `attachments_json` exists from M2 so the schema does not change for phase 2, but attachment ingestion is phase 2.

### 3.2 session state derivation

Session state is **derived** from its items, turns and gates, then persisted as a cached column for cheap listing:

```text
gate pending                               -> gate
any turn running or item in dispatching    -> working
no running turn, item(s) queued            -> queued
adapter/terminal lost                      -> disconnected
adapter alive, state unconfirmable         -> unknown
human paused                               -> paused
otherwise                                  -> ready
archived_at set                            -> archived
```

The derivation is a pure function with a total ordering of precedence exactly as above (`gate` wins over `working`, `disconnected` wins over `queued`). This function is unit-tested against every combination of inputs.

Divergence between the cached column and the derivation is a bug: a consistency check runs at boot and in tests.

## 4. herdr-core adaptation

### 4.1 port operations used by the chat

As of `hc 0.1.22`, protocol generation 1 (preview). Names follow the documented surface; exact method names are confirmed by a spike before M1.

| chat need | port operation | core method | notes |
|---|---|---|---|
| create or recover the terminal | `ensure_terminal` | `terminal.run` / `terminal.get` | labels `sheeps.flock`, `sheeps.bot`, `sheeps.session`, `sheeps.turn`; one terminal per session |
| write one delivery | `send` | `terminal.send` | text is the adapter envelope, not raw prompt; never `force` |
| read output tail | `read` | `terminal.read` | for the action card and the redacted log |
| wait for a status/turn marker | `wait` | `terminal.wait` | only when the adapter declares `turn_end` that uses it |
| interrupt | `interrupt` | signal/interrupt then staged kill | escalation recorded; `kill` does not guarantee detached children are gone |
| liveness | `describe` | `terminal.get` | exit, status, foreground, size |
| subscribe | `subscribe` | `events.subscribe` | status, exit, title, foreground, size |
| diagnose | `schema_version` | `hc schema` output cached at boot | generation and method presence |

Not used for chat: `doc.*` (never a database), `run --keep` (never a retry mechanism), screen parsing (never authority), `send --force` (never automatic).

### 4.2 terminal binding

A session binds to a terminal:

```text
core_id       stable id of the core instance
machine_id    stable id of the machine (local or SSH peer)
terminal_id   core terminal id
generation    incremented every time the binding is re-created
```

Rules:

- the binding is created at first dispatch, not at session creation, so an idle session does not hold a terminal;
- `ensure_terminal` first tries `terminal.get`; if the terminal is gone, it creates a new one and increments `generation`;
- a new generation never continues an old turn: any turn from the previous generation becomes `unknown`, and the queue pauses until the human resumes;
- labels are the only ownership signal; names are not trusted;
- `core_id` mismatch at boot invalidates every binding, because a restarted core renumbers terminals.

### 4.3 what a turn is

A turn is a control-plane construct. The adapter decides how a delivery maps to it, and declares the mechanism in its manifest:

| `turn_end` | detection | ack point | outcome point | allowed when |
|---|---|---|---|---|
| `protocol` | adapter emits `turn_started` / `turn_finished` carrying the delivery nonce | `turn_started` with matching nonce | `turn_finished` with matching nonce | adapter controls the bot protocol |
| `status` | observed `working` transition followed by `done`/`idle` for the bound terminal, with exactly one in-flight item | transition observed after write | terminal reports a non-idle terminal state or core exit | hostile/opaque CLI, degraded |
| `exit` | process exits | exit event after write | exit code + optional artifact checks | one-shot command, not an interactive CLI |
| `timeout` | nothing is observable | exit code if available, otherwise no ack | `ack_deadline_at` elapses → `unknown` | last resort; UI states it plainly |

Rules:

- silence is **never** a turn end. A quiet terminal produces `unknown` at the deadline, not `done`;
- an exit code only proves the process ended. Completion still depends on the turn's artifacts/checks when the adapter declares them;
- `status` mode requires that no second item can be in flight (C5), otherwise attribution is ambiguous and the item goes `unknown`;
- the adapter records `ack_evidence_json`: kind, source, observed value, timestamp, nonce. This field is what allows `acked`;
- a `turn_finished` whose nonce does not match the in-flight item is stored as a system part and ignored for delivery.

### 4.4 delivery envelope

The adapter builds the bytes written to the PTY. sheeps never concatenates a magic header into the human's text, because that pollutes the prompt and can break the bot.

```json
{
  "queue_item_id": "qi_01J...",
  "nonce": "n_01J...",
  "text": "fix the retry in the client and run the tests",
  "turn_id": "turn_01J...",
  "session_id": "sess_01J..."
}
```

The adapter decides how to deliver it:

- **protocol adapters** send the text through their own control channel and echo the nonce back;
- **wrapper adapters** run the bot behind a small sidecar that owns stdin and can report `turn_started`/`turn_finished`;
- **opaque adapters** deliver the text through `terminal.send`, observe status, and are honest about the derived `status` mode.

The envelope is internal. No adapter may require the human to type markers, and no bot is told that a nonce exists.

### 4.5 core errors

| core condition | classification | chat behavior |
|---|---|---|
| socket/pipe closed | `transport` | session `disconnected`; queue holds; reconnect action |
| terminal not found | `terminal_lost` | binding invalid; turn `unknown`; reconnect creates generation+1 |
| `blocked` status not related to a sheeps gate | `waiting_human` | session `gate` only if a sheeps approval exists; otherwise `waiting for you in the terminal` with attach |
| `missed` / `events_lost` | `event_gap` | resnapshot, mark affected turns `unknown`, audit |
| protocol generation mismatch | `incompatible` | chat refuses to dispatch; doctor explains |
| method missing | `capability_missing` | degrade per manifest; never guess an alternative |

## 5. adapter capabilities

### 5.1 manifest

Every adapter ships a manifest, validated against a versioned schema:

```toml
schema_version = 1

[adapter]
id = "opencode"
version = "0.1.0"
core_generation = 1

[capabilities]
stream = "chunked"          # none | chunked | protocol
turn_end = "protocol"       # protocol | status | exit | timeout
steer = false               # true only with a documented protocol
steer_protocol = ""         # required when steer = true
interrupt = "signal"        # signal | kill | protocol
tokens = false
cost = false
context = false
approvals = "sheeps"        # sheeps | bot | none
artifacts = ["diff_turn", "log", "checks"]
actions = ["exec", "push"]  # structured actions the adapter can request
```

Semantics:

- `approvals = "sheeps"`: the adapter routes risky actions to sheeps and waits for a decision;
- `approvals = "bot"`: the CLI handles its own prompts; sheeps surfaces them as `waiting for you in the terminal` and never claims to have approved anything;
- `approvals = "none"`: no gating is possible for that adapter; the session is labeled `ungated` and high-risk actions are refused by policy, not silently allowed;
- `tokens`, `cost` and `context` false means the corresponding UI field renders `—` with the reason; the coordinator does not estimate;
- `steer = true` requires `steer_protocol`; without it the manifest is invalid and steering stays off;
- `artifacts` names only control which review tabs appear; the data still comes from the repository and the log capture.

### 5.2 negotiation

1. At boot and at session creation, the coordinator reads the manifest from the adapter package, validates the schema, computes `manifest_hash` and stores it in `adapter_manifests`.
2. Missing manifest means the **minimal** profile: `stream = none`, `turn_end = "timeout"`, `steer = false`, `tokens = false`, `cost = false`, `approvals = "none"`, `artifacts = ["log"]`, no structured actions. The session screen says `limited adapter`.
3. Unknown keys are preserved in `manifest_json`, logged once and ignored. They never enable behavior, so a newer adapter cannot silently widen what the chat does.
4. A changed manifest hash on an existing session keeps the session working with the old capabilities until the next turn, then applies the new ones and emits `adapter.capability` in the audit.
5. Incompatible `schema_version` or `core_generation` is a hard error: no dispatch, explicit message, `doctor` shows the matrix.

### 5.3 capability behavior matrix

| capability | true | false / absent |
|---|---|---|
| `stream` | text grows in place, action cards update | messages arrive whole; no fake typing indicator |
| `tokens` / `cost` | shown per turn and aggregated | `—`, detail says the adapter does not report |
| `steer` | steering is offered with its protocol documented | `enter` while working always queues |
| `artifacts` | review tabs appear when the artifact exists | tab absent, never empty placeholder |
| `actions` | gates can exist for those actions | no gate is produced; policy refuses or the action never happens |
| `approvals = bot` | attach action for terminal prompts | sheeps gate only for mediated actions |

## 6. durable delivery queue

### 6.1 states

```text
created
  └─► queued ──► dispatching ──► dispatched ──► acked
        │             │               │
        │             ├─► cancelled   ├─► failed
        │             └─► failed      └─► unknown
        └─► cancelled
```

`ack_deadline_at` is set when the item becomes `dispatched`. `cancel requested` is a timestamp flag, not a state: the item stays `dispatched` until the adapter confirms or the deadline turns it `unknown`.

### 6.2 transition rules

| from | to | trigger | guard |
|---|---|---|---|
| created | queued | submit transaction | body non-empty, size within limit |
| queued | dispatching | dispatcher claim | session not paused/archived, no other in-flight item, adapter compatible |
| dispatching | dispatched | adapter accepted the write | write returned success |
| dispatching | failed | write failed before acceptance | error classified transport/adapter; no turn exists |
| dispatching | unknown | coordinator crashed or write result lost | recovered by reconciler; a turn may or may not exist |
| dispatched | acked | ack evidence recorded | nonce or exit evidence matches |
| dispatched | failed | adapter reports a definitive delivery failure | evidence recorded |
| dispatched | unknown | ack deadline elapsed | no ack evidence |
| dispatched | cancelled | adapter confirms cancel before ack | only if the adapter can confirm |
| queued | cancelled | human cancels | before dispatch only |
| unknown | acked | human or adapter later provides evidence | evidence recorded, actor recorded |
| unknown | failed | human decision or evidence | reason recorded |
| acked | — | terminal for delivery | delivery is final; the turn outcome is separate |

### 6.3 invariants

These are the contract. They are asserted in code, tested by property tests and checked by a consistency job at boot.

| id | invariant |
|---|---|
| I1 | every accepted message has exactly one queue item, created in the same transaction |
| I2 | every transition that changes delivery state writes an audit event in the same transaction |
| I3 | at most one item per session is in `dispatching` or `dispatched` |
| I4 | `acked` requires `ack_evidence_json` that matches the item's nonce or a recorded exit |
| I5 | an item in `failed`, `cancelled` or `unknown` is never dispatched automatically |
| I6 | `seq` is strictly increasing per session and unique; the UI rejects gaps and duplicates |
| I7 | the body is committed before any call to the adapter |
| I8 | no automatic retry after a turn may have started; only a human resend, recorded as `retry_of` |
| I9 | a grant can only be issued by a human actor and always references an approval |
| I10 | approval and grant transitions are monotonic and never return to `pending` |

### 6.4 dispatch algorithm

```text
loop on tick and on enqueue event:
  for each session with queued items, ordered by seq:
    if session.state in {paused, archived, disconnected} -> skip
    if adapter incompatible -> mark session unknown, audit, skip
    if exists item in {dispatching, dispatched} -> skip
    item = first queued item
    tx: item.state = dispatching; item.dispatch_attempts += 1;
        item.updated_at = now; audit(queue.dispatched_attempt)
    commit
    binding = ensure_terminal(session)
    turn = tx: insert turns(pending); item.state = dispatched;
                 item.dispatched_at = now;
                 item.ack_deadline_at = now + manifest.ack_timeout;
                 audit(queue.dispatched)
    write delivery envelope via adapter.send
      ok        -> event(seq)
      error     -> classify:
                   definitive   -> item.failed, turn.failed, audit
                   ambiguous    -> item.unknown, turn.unknown, audit
```

Crashes:

- crash after the claim commit and before the write: reconciler sees `dispatching` with no turn and no write evidence, marks `unknown` (not `queued`), because the write may have happened;
- crash after the write and before the ack: `dispatched` with no evidence until the deadline → `unknown`;
- crash after ack: normal recovery from `acked` plus the turn row;
- the reconciler never re-dispatches automatically. The human decides via `/queue`.

This is at-most-once dispatch, at-least-once intent. That is the only honest model over a PTY, and the UI says so when an item is `unknown`.

### 6.5 deadlines and concurrency

| setting | default | note |
|---|---|---|
| `ack_timeout` | manifest, fallback 90 s | start confirmation; long tasks still start |
| `turn_timeout` | 30 min | completion; produces `unknown`, never `failed` by silence |
| `max_inflight_per_session` | 1 | fixed; not configurable in the MVP |
| `max_inflight_per_flock` | 4 | config; queue depth is visible |
| `cancel_grace` | 5 s | between interrupt and kill |
| `reconcile_interval` | 15 s | drift check, not a polling of output |

### 6.6 relation to the run scheduler

[Target architecture](../architecture/target.md#7-queues-and-scheduler) describes the execution queue (`created`, `active`, `retry`, `completed`, `failed`, `cancelled`). The chat delivery queue is **not** a second scheduler:

- `queue_items` is the delivery layer: one human message waiting to be written to one session;
- each acked delivery opens exactly one `turn`, and a turn maps to at most one run when the work is tracked as a run;
- the run scheduler never dispatches into a session; it only runs work that the chat (or automation) already accepted;
- the two state machines do not share rows. A run may outlive a turn (background work); a turn cannot exist without a delivery.

## 7. approvals and policy

### 7.1 the honest limit

`herdr-core` runs the bot with the user's permissions. Nothing in sheeps can intercept an arbitrary command typed inside a PTY. A gate therefore protects **structured actions** that the adapter asks sheeps to perform, plus the policy decisions sheeps itself makes (spawn, write, push trigger, export with secrets).

What this means concretely:

- an adapter with `actions = ["push", "exec"]` runs its risky operations through a local action endpoint and waits for `approved|denied|expired`;
- an adapter that does not expose actions cannot be gated; the session is marked `ungated` and policy refuses commands outside the fence before the turn starts;
- provider prompts inside the CLI are surfaced as `waiting for you in the terminal`, with attach, and are never auto-answered;
- a bot can never approve an action for another bot, write a grant, or edit its own fence.

The product copy says `trusted local session`, not "secure", unless the run is inside a real sandbox.

### 7.2 risk classes

| class | examples | default |
|---|---|---|
| `read` | read files inside the pasture, list status | allow, audited |
| `write` | edit files inside the pasture, create branch | allow inside the declared write scope, audited |
| `network` | fetch dependencies, call an allowed host | gate |
| `execute` | run a non-allowlisted command | gate, deny after expiry |
| `destructive` | delete, force push, drop, rollback, deploy, publish, pay, change permissions | gate, never reusable, never auto |

Allowlisted low-risk command families (run tests, format, lint) can be configured per flock with a pattern that is matched against `command_json`, not against a shell string. A pattern that matches a destructive verb is rejected at config load.

### 7.3 evaluation order

```text
1. session/adaptor compatible?          no -> refuse (capability_missing / incompatible)
2. action inside the fence?             no -> deny (policy.denied)
3. risk class == destructive?           yes -> gate (no reusable rule)
4. active grant matches command_hash?   yes -> allow, audit grant_used
5. flock rule allows this family?       yes -> allow, audit rule_used
6. risk class in {read, write}?         yes -> allow inside scope, audit
7. otherwise                            -> gate
```

`policy_version` is frozen into the approval row. A policy change invalidates pending approvals of the classes it affects: they become `superseded`, and the adapter is told to request again.

### 7.4 approval lifecycle

```text
requested ──► pending ──human──► approved (scope once|turn|flock) ──► grant issued
                │
                ├──timeout──► expired
                ├──policy change──► superseded
                ├──turn ended──► cancelled
                └──human──► denied (with reason)
```

Details:

- one visible gate per session; additional requests queue and are counted;
- a gate created for a turn ends with that turn (`expired` at turn end for `once` and `turn` scopes);
- `flock` grants are visible in `/diag` and revocable; revocation is immediate for future actions, never retroactive;
- the grant expiry is at most 1 hour in the MVP, even for `flock`;
- deciding requires a human actor id; in a local terminal this is the OS user, recorded from the coordinator's authenticated client, not from a typed name.

### 7.5 gate UI contract

The UI must satisfy these rules, each covered by an interaction test:

- the composer is replaced, not overlaid; there is no way to type into the session while a gate is pending;
- the exact command, cwd, affected paths and expiry are visible before any decision key works;
- `enter` alone never decides; `a`, `t`, `f`, `d` do;
- `esc` only moves focus within the gate;
- the notification is emitted before the gate is rendered, exactly once per gate;
- after a decision the gate is replaced by a one-line receipt and the composer returns;
- a gate that expires while the TUI is closed is `expired` on reopen, with the reason.

### 7.6 audit

Each decision writes one `audit_events` row, hash-chained with the previous row (`prev_hash`). Required fields: approval id, session, turn, action kind, `command_hash`, risk class, policy version, decision, scope, actor, timestamp, expiry of the resulting grant.

The audit answers, without reading terminal output:

- who requested the action;
- which exact action was requested;
- which policy version evaluated it;
- who decided, when, and with which scope;
- whether the action was executed and what the receipt is.

## 8. reconciliation

### 8.1 boot sequence

1. Acquire the single-writer lock on the state directory. A second coordinator fails with an explicit message; it never shares writes.
2. Open SQLite with `WAL`, `foreign_keys=ON`, `busy_timeout`, run migrations atomically.
3. Check the consistency invariants (I1–I10) over sessions with non-terminal items. A violation is reported and the affected session is frozen as `unknown`, never silently repaired.
4. Connect to the core and **subscribe before reading snapshots**.
5. Read the core snapshot: `core_id`, terminals with `sheeps.*` labels, statuses, exit events available. Store the current `core_id`.
6. For every session: if `core_id` changed, invalidate the binding; if the terminal is missing, mark `disconnected`; if it exists, refresh status.
7. Sweep items: `dispatching` and `dispatched` are marked `unknown` when the write/ack cannot be proven; turns `running` on a missing terminal become `unknown` with `terminal_lost`.
8. Do not dispatch anything automatically from `unknown`, `failed` or a new terminal generation. Resume `queued` items only in sessions whose state is `ready` after reconciliation.
9. Publish the reconciled state as events and let the TUI replay from its last known `seq`.

### 8.2 event sequencing

- each session event has `(session_id, seq)`, allocated by the coordinator;
- core events are mapped to session events only after attribution to a session and a turn;
- a gap, `missed` or `events_lost` from the core triggers a resnapshot of the affected terminals, marks the affected turns `unknown` and records `reconcile.event_gap`;
- duplicate core events are idempotent by `(core_id, terminal_id, core_seq, kind)`;
- a TUI that reconnects asks for `after_seq`; the coordinator replays the log, then sends a snapshot marker so the TUI can drop optimistic state.

### 8.3 core restart and terminal loss

- holders keep live programs across a core update, but terminal ids may change; a `core_id` change invalidates bindings and turns;
- if the program is lost, the session becomes `disconnected`; the queue pauses; the human sees `resume session` (new terminal, generation+1) or `archive`;
- resuming never replays the last turn. It creates a new terminal and a new turn when the human sends the next message;
- `run --keep` is not used: recovering a shell is not recovering the task.

### 8.4 UI resume and terminal restoration

- the TUI stores nothing authoritative: draft is mirrored to the coordinator, scroll and focus are local and restored by session id when still valid;
- terminal guard is an RAII object created before the first draw: raw mode, alternate screen, mouse capture, bracket paste, title;
- exit paths covered: normal quit, `ctrl+c`/`ctrl+q`, `SIGINT`, `SIGTERM`, adapter failure, panic;
- the panic hook restores the terminal **before** printing the panic payload, and writes the payload to the log file too;
- restoration order: disable mouse, show cursor, leave alternate screen, reset title, reset attributes, flush;
- a `NO_MOUSE`/`ctrl+s` path disables capture without leaving the app, so native selection always works.

## 9. UI integration contract

The UI only renders a view model produced from the store and the derived state. It never computes domain state.

### 9.1 view model

```text
SessionView {
  session_id, title, bot_name, role,
  state_word, state_reason?,          // always a word
  queue_depth, gate_count,
  turn_elapsed_ms?,
  tokens?, cost?,                     // Option; None renders "—"
  capabilities: {stream, steer, artifacts, ...},
}
```

Rules:

- every `None` metric renders `—` plus `adapter does not report`; no placeholder numbers;
- `unknown` and `disconnected` have distinct words, styling and actions;
- the queue counter opens the queue overlay; it never silently drops items;
- the palette and the keymap are built from one registry; a snapshot test fails if a palette action has no binding or a binding has no palette entry;
- all layout math is recomputed per draw; hit areas are stored with the frame and discarded on resize;
- rendering targets three profiles: `truecolor`, `ansi-16`, `NO_COLOR`; the same profile matrix applies to the sheep glyphs, which fall back to ASCII.

### 9.2 state to words

| internal | word shown | icon | action |
|---|---|---|---|
| `ready` | `ready` | `✓` | type |
| `working` | `working` | `~` | queue / stop |
| `gate` | `gate` | `!` | open gate |
| `queued` | `queued 2` | `·` | view queue |
| `paused` | `paused` | `z` | resume |
| `disconnected` | `disconnected` | `×` | reconnect |
| `unknown` | `unknown` | `?` | inspect, resend |
| `archived` | `archived` | `–` | restore |

## 10. milestones

Each milestone is independently shippable and leaves the product usable. Exit criteria are enforced before the next milestone starts.

### M0 — terminal shell

**Goal:** a safe TUI skeleton that can be opened, resized and closed without damaging the terminal.

Deliverables:

- chat route: flock sidebar, session header, empty timeline, composer, hint line;
- terminal guard (raw mode, alternate screen, mouse, paste, title) with restore on every exit path;
- responsive layout for 80x24, 100x30 and 120x40, sidebar collapse and overlay;
- keymap and palette registries with the MVP entries stubbed or disabled with reasons;
- config loading for `ui.*`, `keys.*`, `policy.*` (strict TOML, origin-aware errors);
- `NO_COLOR`, 16-color and ASCII profiles;
- snapshot tests of the empty shell and interaction tests for resize.

Exit criteria:

- `snapshot` tests pass for all three sizes × three color profiles;
- a kill during draw, a panic and `SIGTERM` all restore the terminal (PTY test);
- no action is reachable only by mouse or only in a wide terminal;
- startup under 150 ms with a warm binary, excluding `hc` cold start.

### M1 — conversation, read-only

**Goal:** render a real conversation with authorship, parts and action cards.

Deliverables:

- migrations for `sessions`, `messages`, `message_parts`, `turns`, `session_events`;
- session list and session creation bound to a sheep, with a stub adapter that seeds a scripted conversation;
- timeline renderer: authors, text, action cards, artifacts, turn separators;
- follow mode, scroll suspension, new-content counter, pagination by `seq`;
- copy focused block and copy last reply;
- error taxonomy and the four error classes in the UI;
- `/export` for a session (markdown and json) with redaction on.

Exit criteria:

- a seeded 10k-message session renders the last page in under 50 ms p95 and pages without loading everything;
- authorship is distinguishable without color (snapshot with `NO_COLOR`);
- `unknown` outcomes never render with success styling;
- export contains no secret fixture and is byte-stable for the same input.

### M2 — durable queue

**Goal:** no message is lost, including across crashes.

Deliverables:

- `queue_items`, `drafts`, dispatch engine, deadlines, cancel, resend;
- `ChatAdapter` trait with a scripted fake and the `herdr-core` implementation for `exit` and `status` turn-end modes;
- `submit`, `queue`, `cancel`, `resend`, `mark delivered` commands;
- queue overlay with states and ages; header counter;
- reconciler for `dispatching`/`dispatched`, boot sweep, terminal binding and generation;
- per-session draft mirror (body + cursor);
- audit events for every delivery transition.

Exit criteria:

- crash injection at each of the four transaction points results in `unknown` or a clean state, never a duplicate dispatch;
- 1,000 queued items across 50 sessions dispatch in order, one in flight per session;
- kill the TUI mid-turn: reopen shows intact history, one `unknown` item, zero lost messages;
- `unknown` is never retried automatically, proven by adapter invocation counts;
- cancel before dispatch always succeeds; cancel after dispatch is recorded and never claims success without evidence.

### M3 — approvals

**Goal:** risky actions stop at an audited gate.

Deliverables:

- `approvals`, `grants`, policy engine with risk classes and fence profiles;
- local action endpoint for adapter-mediated actions (`exec`, `push`, `publish` in the first cut);
- gate widget replacing the composer, with exact command, cwd, paths, risk, reason, expiry;
- decision keys, scope selection, deny with reason, expiry, supersede on policy change;
- notification on gate creation;
- audit hash chain;
- `/approve`, `/deny`, `sheep grants list/revoke` and `/diag` grant view.

Exit criteria:

- an adapter cannot execute a gated action without a decision: every attempt in the E2E matrix is blocked or delayed by a gate;
- `enter` alone, clicking elsewhere, or typing during a gate cannot approve;
- deny informs the adapter with the reason and leaves no runnable action;
- expiry denies, notifies the adapter and is audited;
- a changed command, cwd or path invalidates a grant;
- the audit record answers the five questions in section 7.6 for 100% of decisions.

### M4 — artifacts and review

**Goal:** the human can review what the turn changed and why.

Deliverables:

- `artifacts` table and file layout under `.sheeps/` with hashes;
- turn diff, working diff and branch diff using the repository, not snapshots;
- per-session write scope and a conflict warning when two sessions touch the same path;
- log capture for the turn with redaction and size caps;
- checks artifact: last lint/test/typecheck result attached to the turn;
- `/diff`, `/log`, `/checks` and export of a turn;
- action card "open" opening the corresponding artifact.

Exit criteria:

- a turn diff matches `git diff` for the same scope in fixture repositories, including renames and binary files;
- changes outside the declared scope are flagged and never hidden;
- secrets in logs are redacted before persistence and before export;
- a missing artifact renders as absent with a reason, never as an empty success.

### M5 — operation

**Goal:** the surface is operable without memorizing anything.

Deliverables:

- complete palette with sections and disabled reasons;
- `/help` generated from the registry, `/bots`, `/sessions`, `/new`, `/queue`, `/diag`;
- notification policy: gate always, end of turn only when unfocused;
- per-session status line with capability-aware metrics;
- safe quit with confirmation when work is active;
- session archive/restore;
- diagnostic overlay with ids, versions, manifest, binding, grants.

Exit criteria:

- every action in the palette; every palette action has a binding; no orphan binding (snapshot test);
- `ctrl+q` with active work requires confirmation and never leaves a turn silently abandoned;
- `—` and its explanation appear for every unreported metric;
- a human can find, inspect and revoke a grant from the palette only.

### M6 — robustness

**Goal:** degradation is explicit and recoverable.

Deliverables:

- full capability negotiation with the minimal profile and the `limited adapter` state;
- reconnect with backoff for core and adapter, event gap handling, `core_id` change;
- dead terminal and dead adapter handling with distinct words and actions;
- boot consistency check for I1–I10;
- terminal matrix hardening: tmux, SSH, 16 colors, `NO_COLOR`, `TERM=dumb`, non-UTF8 locale fallback;
- performance pass on long timelines and many sessions;
- `doctor` chat section: adapter versions, generation, manifest hashes, binding health.

Exit criteria:

- removing a capability from the manifest changes the UI and the dispatch behavior exactly as the matrix in 5.3 says;
- a protocol generation mismatch refuses dispatch with a clear message and does not corrupt sessions;
- core restart during a turn leaves one `unknown`, never a duplicate;
- the full terminal matrix passes the scripted manual checklist;
- `TERM=dumb` and `NO_COLOR` keep every action reachable.

## 11. testing

### 11.1 levels

| level | target | tools |
|---|---|---|
| unit | state derivation, policy order, canonicalization, redaction, manifest validation | `cargo nextest` |
| property | queue engine over arbitrary event sequences; sequence allocation; convergence after reconcile | `proptest` |
| integration | coordinator + store + fake adapter; dispatch, ack, timeout, cancel | nextest + temp XDG |
| contract | real `hc 0.1.22` in a scratch session; terminal run/send/read/events/kill | contract fixtures |
| crash | coordinator killed at each write/commit point; restart and reconcile | failpoints + child process |
| UI | view-model rendering, snapshots, key/mouse interactions, hit areas after resize | ratatui `TestBackend` + a scripted input driver |
| terminal | restore on quit, error, signal, panic | real PTY harness |
| security | secrets absent from logs, events, exports, audit; no `--force`, no auto-approve | fixture scanning |
| performance | page latency, boot time, patch apply time, queue throughput | criterion |

### 11.2 the queue property test

Model the engine as a pure transition function. Generate arbitrary sequences of:

`submit`, `claim`, `write_ok`, `write_fail`, `ack_ok`, `ack_bad_nonce`, `timeout`, `cancel`, `crash`, `restart`, `reconcile`, `human_mark_delivered`, `resend`, `policy_change`.

After every prefix, assert I1–I10 plus:

- no item is dispatched while another is in flight in the same session;
- no item in `failed`/`cancelled`/`unknown` is ever written to the adapter;
- total items = accepted messages;
- replaying the event log from any `seq` produces the same view state as the snapshot;
- reconcile is idempotent: running it twice changes nothing.

Shrinking is mandatory; every discovered failure becomes a regression test.

### 11.3 crash matrix

| kill point | expected on restart |
|---|---|
| after submit commit, before claim | item `queued`, dispatched once later |
| after claim commit, before write | item `unknown`, no automatic write |
| during write | `unknown`, no automatic write, evidence absent |
| after write, before `dispatched` commit | `unknown` |
| after `dispatched`, before ack | `unknown` at deadline |
| after ack commit, before turn update | `acked`, turn `unknown`, visible |
| during approval decision commit | either decided with audit or still pending, never half-granted |
| during grant issue | no grant without approval reference |
| during export | no partial file exposed, temp file removed |

The adapter counts invocations through a side-channel file in the fixtures, so "no duplicate" is measured, not assumed.

### 11.4 UI and terminal tests

- snapshots: every session state, gate state, queue state, error class, capability profile × 80x24/100x30/120x40 × truecolor/ansi16/no-color;
- interaction: send, queue, cancel, approve, deny, expiry, copy, palette search, disabled reason, resize mid-gate, mouse click on gate buttons;
- accessibility: every state has a word; a `NO_COLOR` run must pass the same interaction script;
- terminal restore: capture the byte stream on quit/panic/signal and assert the restore sequence and absence of leftover mouse mode;
- resize: hit areas recomputed, selection kept, scroll position kept, gate focused item kept.

### 11.5 contract and CI

Jobs on `instabox-medium`, per the repository rule:

1. `quality`: fmt, clippy `-D warnings`, nextest, doc tests.
2. `contract`: install the pinned `hc` fixture, scratch `HOME`/XDG, assert schema generation, labels, events, exit, kill and error mapping.
3. `crash`: the crash matrix in a subprocess harness, with a hard time budget.
4. `ui`: snapshots and interaction tests; snapshots compared byte-for-byte.
5. `supply-chain`: `cargo deny`, `cargo audit`.

Rules:

- every test uses temp state directories; no test touches the real `~/.local/state/sheeps`;
- contract tests skip with an explicit message if the pinned `hc` cannot start, and fail the job in release branches;
- flaky tests are fixed or deleted, never retried silently;
- the crash job has a wall-clock budget and fails if the harness deadlocks.

### 11.6 what is not automated

- the final feel of scrolling and motion on a real terminal;
- SSH latency behavior over a real link;
- approval fatigue with real humans;
- terminal emulators not in the matrix (listed in `doctor` as untested).

These are covered by a short scripted manual checklist per release, with the terminal name and version recorded.

## 12. acceptance criteria

### 12.1 guarantees to evidence

| guarantee | evidence required to accept |
|---|---|
| no message lost | crash matrix passes; property test; adapter invocation counts prove no duplicate dispatch; 1,000-item run completes |
| nothing sensitive without a decision | E2E matrix blocks 100% of `execute` and `destructive` attempts; accidental `enter` test; audit completeness test |
| nothing invented | snapshot test asserting `—` and reason for every unreported metric; static check that the UI reads only view-model fields |
| terminal never breaks | PTY restore tests for quit, panic, `SIGINT`, `SIGTERM`; no leftover mouse/alternate-screen sequence |
| works at 80x24 | snapshot + interaction suite at 80x24, 16 colors, `NO_COLOR`, `TERM=dumb` |

### 12.2 milestone definition of done

A milestone is done when:

1. its exit criteria pass in CI on `instabox-medium`;
2. the relevant invariants are enforced in code, not only in tests;
3. the user-visible words exist and are lowercase, with no placeholder copy;
4. the audit and the `/diag` output cover the new state;
5. docs `bot-chat.md` and this plan are updated in the same change when behavior differs from the proposal;
6. no unrelated milestone scope leaked in.

### 12.3 chat release gate

Before the chat is called usable:

- [ ] a message typed while the sheep works is queued, survives a coordinator restart and is delivered once.
- [ ] killing the TUI mid-turn and reopening shows intact history and one visible `unknown` with two actions.
- [ ] a gate cannot be approved by `enter`, cannot be dismissed, and expires into `denied by expiry`.
- [ ] the audit answers requester, exact action, policy version, decider, scope and time.
- [ ] a manifest without capabilities degrades to the minimal profile and says so.
- [ ] a changed `core_id` or missing terminal never produces a duplicate turn.
- [ ] `NO_COLOR=1 TERM=dumb` at 80x24 keeps every action reachable by keyboard.
- [ ] normal exit, `ctrl+c`, `SIGTERM` and panic restore the terminal in the PTY test.
- [ ] p95 for applying a batch of 100 events to the timeline is under 30 ms on the reference laptop.
- [ ] the boot consistency check finds zero invariant violations on a synthetic 50-session store.

## 13. risks

| risk | likelihood | impact | mitigation |
|---|---|---|---|
| turn end is unreliable in a PTY | high | high | explicit `turn_end` contract, ack evidence, deadline to `unknown`, never infer from silence |
| the gate promise is mistaken for a sandbox | medium | high | product copy, `ungated` label, policy refusal, documented limit in the gate footer |
| approval fatigue leads to blind approvals | medium | high | exact command visible first, risk grouping, short scopes, no allow-all, no `enter` decision |
| several sheep write to the same worktree | high | high | declared write scope, conflict warning, worktrees as an architecture decision |
| adapter drift after core or CLI update | high | medium | manifest hash, generation check, minimal profile, contract tests pinned to `0.1.22` |
| crash between write and ack creates doubt | medium | high | `unknown` is visible and actionable; at-most-once dispatch; no silent retry |
| long timelines degrade the UI | medium | medium | pagination by `seq`, event batching, virtualized rendering |
| secrets leak into logs or exports | medium | high | redaction at capture, hash-only audit, export scan test |
| terminal left broken destroys trust | low | high | RAII guard, panic hook, PTY tests on every path |
| scope creep toward an OpenCode clone | high | medium | the guarantees and the out-of-scope list are the contract; new features answer "is this bot orchestration?" |

## 14. spikes before M2 and M3

These must be answered with a throwaway experiment, not with an assumption:

1. **exit and process group.** Does `hc` report exit code, signal and process group reliably? Can the whole group be killed? What survives `nohup`/`setsid`?
2. **turn attribution.** Can a wrapper sidecar report `turn_started`/`turn_finished` with a nonce for each of the first three engines? What is the false-positive rate of `status` mode?
3. **steering.** Is there any engine where mid-turn steering is a documented protocol rather than raw stdin?
4. **concurrency model.** One sheep at a time per flock, N sheep with disjoint scopes, or worktrees? This decides M4 conflict behavior.
5. **artifact storage.** SQLite blobs, files under `.sheeps/`, or both? What is the retention and size cap?
6. **approval identity.** Is the local OS user enough, or does the coordinator need a signed client identity for grants? Who may approve besides the human?
7. **adapter death.** Adapter dies mid-turn: immediate `failed` or `unknown` with a reconnect window? Recommendation: `unknown` with a 2-minute window, then `failed` with `ack_evidence = none`.
8. **protocol generation 2.** What is the migration plan if `hc` changes the event or terminal shape?

## 15. out of scope

- model, provider or variant selection; it belongs to the sheep configuration;
- MCP management, JS plugins, code mode, remote pairing, share links;
- a second scheduler: chat delivery is a queue, not a job scheduler;
- git snapshots as global undo; scoped journaled undo is phase 2;
- attachments and images, comment-on-hunk review, custom themes, configurable keybinds (phase 2);
- sandbox implementation. Isolation is a deployment concern; the chat labels its absence honestly.

## 16. references

- [Bot chat product](../product/bot-chat.md).
- [Engineering foundation](foundation.md): stack, coordinator, SQLite, HerdrPort, CI.
- [Target architecture](../architecture/target.md): domain entities, run states, queues, security limits.
- [Herdr core study](../research/herdr-core.md): capabilities, limits, event and status semantics.
- [TUI interaction study](../research/tui-interaction.md): mouse, hit-testing, resize, terminal restore.
- OpenCode V2 `2.4.1`, commit `45b5bd4` (MIT), studied 2026-11-25: `session-inbox` queue/steer semantics, composer behavior, permission gate, command palette and diff viewer. Grammar reference only; no code reused.
- `herdr-core` `0.1.22`, protocol generation 1, public schema and security documentation, accessed 2026-11-24/25.

## 17. audit follow-up: M4 security blockers (fixed)

The M0–M3 slice was approved for merge with reservations. Baseline: `1a4773a`
(`feat/sheeps-chat`), validated by `sheeps-chat-check-15` with
`FMT_RC=0`, `CLIPPY_RC=0` and `TEST_RC=0`. Implementation notes are in
[bot-chat-m0-m3-notes.md](bot-chat-m0-m3-notes.md).

Resolution summary:

- `once` and `turn` grants are bound to the approval turn; unused grants are
  revoked in the same transaction that closes the turn. Only `flock` survives.
- Read risk is positive-only. `rg --pre` and `--hostname-bin` escalate, and the
  shared command semantics reject destructive/executable allowlist rules.
- The fence refuses shell indirection and attached short-option values, and it
  resolves dangling symlinks before appending missing suffixes.
- `CommandEvidence` has no public constructor under any feature. The trusted
  in-process TUI render boundary (`sheeps-chat-proof::render_gate`) creates a
  private render capability only after rendering and fit-checking `env_refs`.
  The capability's nonce must match the one the coordinator issued for the
  pending gate and the store must have recorded it as displayed by that TUI
  path; see `docs/architecture/gate-evidence.md`.
- Executable identity is an authenticated canonical path, never a basename;
  relative paths, `/tmp/cat` and symlinked programs fail closed.
- Program/subcommand/option semantics are shared by fence, risk and rules.
  Unknown arguments and executable forms such as `git difftool --extcmd`,
  `cargo test`, `busybox sh` and `find -exec` gate or deny.
- Evaluation is turn-aware and grant consumption is a single conditional
  `UPDATE ... RETURNING`. Mediation must use `active_grants_for_turn`.
- Decision identity comes from `geteuid`; an unavailable identity refuses and
  audits the decision without changing the gate or issuing a grant.
- Action mediation is still not wired and the live allowlist is still empty.

Each blocker is done only when the fix and its regression test are in the same
change and the workspace is green through the shared instabox queue.

#### M4-1. A `once` grant outlives its turn

**Finding.** `ChatApproval::approve` only writes `Grant.turn_id` when the
decision scope is `DecisionScope::Turn`. A `once` grant keeps `turn_id = None`,
and `Store::consume_grant_for` only adds the turn condition
(`scope <> 'turn' OR turn_id = ?5`) for `turn` grants. A `once` approval issued
for turn A therefore remains consumable by any later turn of the same session
until it expires (`DecisionScope::Once` allows up to ten minutes).

**Why it matters.** "Once" is supposed to mean one execution for the action the
human saw in that turn. After the turn ends, the human's context is gone, but
the grant still authorizes a command in a new turn.

**Required fix.** Bind every grant to the approval turn, not only `turn`
grants, and enforce the binding in the domain and in the consumption SQL.
Alternatively, revoke unused grants when their turn closes. Whichever mechanism
wins, turn end must leave no consumable grant behind.

**Acceptance.** Approve `once` in turn A, finish A, open turn B in the same
session, and `consume_grant_for` in B returns `None` without changing the row.
A second test proves the grant that shares the approval turn can still be
consumed once.

#### M4-2. `rg --pre` and `rg --hostname-bin` are classified as read

**Finding.** `rg` is in `READ_TOKENS`, so `literal_risk` starts at
`RiskClass::Read`. The rest of the derivation only looks at literal tokens; it
does not know that `rg --pre <command>` runs an arbitrary program per file and
that `--hostname-bin <path>` executes a named binary. Both are allowed as
`read_scope` when the fence is inside.

**Why it matters.** A "read-only" classification silently reaches execution,
so the gate that should protect an executable action never appears.

**Required fix.** Treat executable-bearing options of read programs as an
escalation. At minimum `rg --pre` and `--hostname-bin` must raise the risk to
`Execute` (or `Destructive` when the carried payload is destructive) and must
never match `read_scope`. Audit the other `READ_TOKENS` entry points for the
same pattern instead of patching only `rg`.

**Acceptance.** A table-driven test covers `rg --pre 'rm -rf x'`,
`rg --pre=...`, `rg --hostname-bin ...`, and a plain `rg pattern file` that
stays read. The escalated cases must produce a gate, not an allow.

#### M4-3. The fence misses shell strings, concatenated short options and dangling symlinks

**Finding.** `Fence::check` resolves only tokens it recognizes as paths.

- **Shell string.** `sh -c 'cat /etc/passwd'` puts the whole script in one argv
  token. No token looks like a path, so the verdict is `Inside` even though the
  script reads outside the fence.
- **Concatenated short options.** `argv_path` handles `--flag=value` but not an
  attached short-option value such as `-o/tmp/out` or `-I/etc`. The token starts
  with `-` and carries no standalone path shape, so it is skipped.
- **Dangling symlink.** `resolve_from` canonicalizes the deepest existing
  ancestor and appends the missing suffix lexically. A symlink inside the root
  whose target does not exist yet is not resolved as a link, so
  `root/link/new-file` is reported inside while a write through it lands
  outside the root.

**Why it matters.** The fence is the write-scope proof behind the policy. Each
gap lets an action be certified inside while its effect is outside.

**Required fix.** Refuse to certify argv it cannot parse (shell indirection,
unknown short-option arity) instead of assuming inside. Give short options an
explicit arity table or reject attached values. Resolve the final component and
every ancestor with `symlink_metadata`/`read_link`, and reject or resolve a
dangling symlink before appending the suffix.

**Acceptance.** Regression tests under a real temp root for the three cases:
`sh -c` with an outside path is `Outside`; an attached short-option value that
escapes is `Outside`; a dangling symlink out of the root is `Outside`, while a
plain new file inside the root stays `Inside`.

#### M4-4. The allowlist denylist is incomplete

**Finding.** Destructive detection is split across three different lists:
`CommandRule::validate` (`SHELLS`/`MULTI_VERB`), `FencePolicy::new`
(`DESTRUCTIVE`) and `derive_risk` (`DESTRUCTIVE_TOKENS`). They disagree, and
all of them are finite denylists. Common destructive or execution-bearing
forms are absent, for example `mv`, `dd`, `tee`, `install`, `shred`,
`wipefs`, `find ... -delete`, `sed -i`, `perl -pi`, `python -c`, `git clean
-fdx`, `rsync --delete`, `docker rm`, `kubectl delete` and `xargs`.

**Why it matters.** A denylist that misses a verb turns a destructive action
into `Execute` or even `Read`, and a rule can then cover it. The policy fails
open exactly where it should fail closed.

**Required fix.** Make one authoritative table of destructive verbs and
executable-bearing programs, shared by rule validation and risk derivation.
Anything not positively recognized goes to `Execute`/gate, never `Read`.
Ensure a rule cannot cover any entry in that table, including through
subcommands and attached option values.

**Acceptance.** A table-driven test proves each example above gates or is
rejected on rule load; a test asserts the lists cannot drift (one source of
truth). Unknown argv stays a gate.

#### M4-5. `CommandEvidence::shown` is public and `env_refs` is invisible

**Finding.** Two separate holes in the proof:

- **Public constructor.** `CommandEvidence::shown` is `pub`, so any caller can
  fabricate a proof for an approval without `draw` having rendered it. The
  removed `from_approval`/`evidence_for` paths closed the accidental use, but
  the API still permits a deliberate one.
- **Invisible env refs.** `ActionCommand::env_refs` is part of the command hash
  and of `CommandEvidence::matches`, but the gate screen and the `draw` fit
  check only cover argv, cwd, risk and paths. A proof can therefore claim the
  human saw a command whose environment references were never on screen, and
  changing only `env_refs` invalidates a grant invisibly.

**Why it matters.** The proof is the only barrier between "the human saw this
exact command" and a decision. It must not be constructible outside the view,
and every field it covers must be visible.

**Required fix.** Move evidence creation into the UI module (`pub(crate)` or a
sealed token only `draw` can produce). Render `env_refs` in the gate and include
that line in the fit check, or remove `env_refs` from the command and the proof
until it can be shown. Do not leave a field in the equality/hash that the
screen never shows.

**Acceptance.** No public constructor outside the view (compile-fail or API
surface test). A gate with env refs renders them; a long env-ref line yields no
evidence; a changed env ref invalidates the proof exactly like a changed argv.

#### M4-6. `real_actor` still has a fallback identity

**Finding.** `real_actor()` reads the effective uid from `/proc/self/status`.
When that read fails it returns `uid:unavailable`. `require_decidable` only
rejects an empty actor id, so a decision can be recorded under that synthetic
identity and a grant issued.

**Why it matters.** A fallback identity is still an identity. It removes the
spoofable `$USER` path but keeps a decision path with no real human behind it.

**Required fix.** Obtain the effective uid from a non-spoofable syscall
(`geteuid`) and fail closed when it is unavailable: refuse the decision, show
an explicit reason, write no grant, and audit the refusal. Do not substitute a
placeholder actor.

**Acceptance.** With the uid source unavailable, `approve`/`deny` return an
error, the gate stays pending or is cancelled by the turn, and no grant row is
created. The audit record names the refusal reason, not a fake actor.
