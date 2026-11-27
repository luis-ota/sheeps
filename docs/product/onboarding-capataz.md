# Onboarding and the foreman

**Status:** proposal for decision. **Partly implemented:** `sheeps onboarding` ships the first-run screens and the `bento` defaults (`crates/sheeps/src/onboarding`). Decisions still open in §open questions and the broader editor, proposal and template flows are not implemented.
**Date:** 2026-11-25.
**Scope:** first run of Sheeps and the `capataz` sheep. Defines journeys, defaults, states and acceptance criteria, not schema or code.
**Basis:** [MVP](mvp.md), [TUI direction](tui-direction.md), [target architecture](../architecture/target.md), [capataz architecture](../architecture/capataz.md).

## 0. summary

- The `capataz` (foreman) **is not a new entity type**. It is a normal sheep created from the official `capataz` template with three differences: a fixed slot in the TUI, administration tools and its own conversation.
- Onboarding has **its own screen**, distinct from the panel. Bento arrives walking, jumps once and says `let's configure sheeps`.
- The screen lists **only authenticated code CLIs** (`codex`, `opencode`, `claude`, `pi` etc.) and asks `which cli do you use most? it will be my brain`. Detection is local, evidence-based and confirmed in one keystroke.
- Bento then pins **three models, `simple` / `medium` / `complex`, and one fallback CLI**, is activated and opens the chat with `let's configure your team`.
- After activation, **Bento talks to the human** to configure the team: the human describes the project, Bento suggests a workspace name, channels and a sheep combination, the human adjusts, and Bento asks each sheep's brain CLI and channel, plus whether bots may talk to each other. Setup is a conversation with defaults, not a wizard.
- **Every sheep is unique in its owner workspace** (one record, one owner, one id) and **can be shared** into other workspaces as a guest binding, never a copy.
- Bento is the owner's **right hand: broad view and broad editing** across every workspace it is bound to. Breadth is reach, not unlimited authority: destructive and privilege-expanding actions still require a human.
- It **executes** low-risk actions and **proposes** the rest. It never approves a gate, never widens its own fence, never deletes data by itself.
- Every mutation it starts is either **free and traced** or **gated** with author `capataz` and a human approver. There is no third path.
- Onboarding: one command, one screen, at most three questions before Bento is activated, first artifact within 5 minutes, no account, browser or API key.

## 1. vocabulary and identity

| item | decision | rationale |
|---|---|---|
| role | `capataz` (foreman) | farm term the Brazilian audience reads as "the owner's right hand"; no second metaphor |
| stable id | `capataz` | never changes; appears in logs, audit, `--json` and artifact paths |
| display name | `bento` by default, editable | follows the cute-name series (`mimosa`, `pudim`, `nuvem`); `sheep capataz rename "x"` keeps history |
| role in code | `steward` | existing internal identifier; **does not change** with this proposal |
| singular/plural | "the capataz"; there is no "capatazes" | only **one** capataz per flock in the MVP |
| binary | `sheep capataz` | same command family; no `sheep foreman`, `sheep boss` or `sheep admin` |
| template | official `capataz` | reuses install, versioning, preview and fence |
| accessory | crown | already mapped as "lead sheep, coordination role" in [tui-direction](tui-direction.md#7-reference-accessories) |
| UI state | textual badge `capataz` | the crown does not replace state |

### 1.1 lowercase rule

All visible system text and every user, bot, channel, team and workspace display name are **lowercase**, including the first character:

- labels, titles, buttons, menus, messages, states, errors and placeholders;
- display names (`bento`, `mimosa`, `pudim`), channels (`#flock`) and workspaces (`sheeps`);
- command examples and product messages.

Normalization rules:

- names typed by the human are converted to lowercase (NFC) before saving and display; if the name collides after normalization, the system refuses it and asks for another;
- the original typed value may be stored only as metadata, never as the visible name;
- internal identifiers (`capataz`, `steward`, `bot_id`, ULIDs, JSON keys, API values) **are not changed**;
- opaque values (paths, hashes, ids, third-party output) are shown as received, escaped, and do not count as system text;
- the brand is written `sheeps`, not `Sheeps`.

Do not use `delete`. Use `archive` (reversible) and `purge` (permanent, human only). Do not introduce "assistant", "root agent", "orchestrator" or "manager": the capataz **is** a sheep; its job is different.

### 1.2 object model

```text
flock (one installation, one human owner)
└── workspaces (ownership, quota, fence and audit boundary)
    ├── pastures (path + machine + branch + default fence)
    ├── teams (sheep + humans, routing only)
    ├── channels (#flock is built in)
    ├── sheep (one owner workspace each)
    └── shares (guest bindings of sheep into other workspaces)

bento (one capataz, owner workspace, one steward binding per workspace)
```

| object | definition | notes |
|---|---|---|
| flock | the whole installation and its config | `flock_id`; single human in the MVP |
| workspace | unit of isolation, quota, default fence and audit; owns members, sheep, teams, channels, pastures, routines, drafts, budgets and grants | presented in the UI as the flock and its resources, not as a new metaphor |
| pasture | resolved path + machine + expected branch (optional) + default fence inside a workspace | adding or removing one never deletes files |
| team | workspace-scoped group of sheep and humans with one purpose, a default channel and an optional budget | routing and visibility only; membership grants no capability |
| channel | workspace-scoped named thread with participants, purpose and optional pasture scope | `#flock` always exists in each workspace and cannot be archived |
| sheep | persistent agent: terminal + role + fence + one owner workspace | unique name per owner workspace; a guest workspace gets a share, never a copy |
| share | guest binding of an existing sheep into another workspace | no fork, no duplicate record; the guest run uses the target workspace context |
| run | one execution with terminal state and artifacts | the only proof of work; a guest run records both owner and run workspace |
| fence | permission profile (`read`, `write`, `act`) | applied per run from the workspace and pasture where it executes |
| gate | human approval request bound to an exact payload | never approved by Bento |
| capataz | one sheep per flock with a home workspace and one steward binding per reachable workspace | fixed UI slot and administration tools; never cloned per workspace |

Workspace is the tenancy boundary; pasture is a path inside it. A request without exactly one resolved workspace is rejected, and there is no ambient workspace.

## 2. what Bento is and is not

**is:**

1. a sheep with its own terminal, engine chosen at onboarding and durable conversation;
2. the conversational interface of the control plane: receives natural-language requests and turns them into Sheeps commands;
3. the only agent with administration tools (`sheep_ctl.*`), all mapped 1:1 to CLI commands;
4. **a shared steward**: it lives in one home workspace and holds one explicit steward binding per reachable workspace; it is never cloned per workspace;
5. **the broad reader**: state, teams, workspaces, channels, sheep, results, traces, gates, routines, shares and costs in every bound workspace;
6. **the broad editor**: sheep instructions, fence narrowing, teams, channels, workspaces, pastures, routines, template drafts and share proposals, always with a diff and an audit record;
7. the author of proposals: creation, editing and destructive cards that the human approves;
8. the default recipient: `sheep send "..."` with no target goes to it; `c` in the TUI opens its composer.

**is not:**

1. **an approver** — there is no `gate.approve` in its toolset; it approves neither its own gates nor anyone else's;
2. **a shell** — it does not receive raw `hc`, does not run `sh`, does not edit repositories; own fence: `read` over bound workspaces + an empty scratch directory;
3. **a second user** — no separate system identity, own secret or connector credential;
4. **a scheduler** — it does not create a routine that calls the capataz, to avoid orchestration recursion in the MVP;
5. **team chat** — its conversation is a work thread; no `@all`, reactions or parallel threads;
6. **the source of truth** — if it says "done", the `run`, artifact and trace decide, not the sentence;
7. **a superuser** — broad editing covers configuration, not the security envelope: it cannot change its own fence, budget, template or isolation, create grants for itself, or approve a gate;
8. **an owner** — it acts on behalf of the owner and never owns a workspace, sheep, team, channel or pasture.

Consequence: the capataz reuses 100% of the normal sheep path (registry, run, fence, trace, gate). The MVP adds a template, a toolset, a UI slot and a system prompt.

## 3. first run

### 3.1 entry

| command | behavior |
|---|---|
| `sheep` with no arguments and no flock | opens the **onboarding screen** (3.2); never the panel |
| `sheep` with no arguments and a flock | opens the TUI on the `capataz` tab |
| `sheep init` | same steps without the TUI, in prompt mode (CI, script, SSH without a mouse) |
| `sheep init --no-capataz` | creates the flock without a capataz; `sheep capataz create` later |
| `sheep init --no-input` | accepts every default; exits `3` if a gate is pending |
| `sheep init --engine <id>` | skips detection and uses the given engine |
| `sheep init --workspace <path>` | skips the workspace question; path must resolve |
| `sheep init --json` | one JSON line per step + final object; no color |

None of these asks for an API key, opens a browser or creates an account.

### 3.2 surface: onboarding is its own screen

The first run is **not** the panel with an empty state. It is a separate screen that owns the whole terminal until the first team exists.

- no sidebar, no tab bar, no flock list, no gates tab and no activity log on the first screen;
- fixed chrome: header `sheeps · first run`, a step counter (`1/3`), and a footer with the only available keys; nothing else is drawn;
- one question per screen and one primary action per screen; `enter` is always enough;
- the screen is a **state machine** (3.9), not a wizard with a back stack: `esc` defers everything and preserves the resume point;
- it works at 80x24, with `NO_COLOR`, with no ornamental unicode and without a mouse;
- the panel appears only after Bento is activated and the team chat has created the first team (`setup_done`).

The onboarding screen has three steps: **your cli** (3.4), **my brain** (3.5) and **your team** (3.7). Step 3 is a chat, not a form.

### 3.3 steps

| # | step | screen or question (literal copy) | default | writes |
|---|---|---|---|---|
| 1 | arrival | Bento walks in and jumps once (3.12) | - | nothing |
| 2 | welcome | `let's configure sheeps` | - | nothing |
| 3 | your cli | `which cli do you use most? it will be my brain` | most-used authenticated CLI | `engine.default`, `bento.engine` |
| 4 | my brain | `pick a model for each size of task` + one fallback CLI | catalog defaults | `bento.cli`, `bento.simple_model`, `bento.medium_model`, `bento.complex_model`, `bento.fallback_cli` |
| 5 | activation | `bento is awake` | - | `bento.status=active` |
| 6 | team chat | `let's configure your team` | - | thread opened |
| 7 | project | `what are you building here? one line is enough.` | - | `workspace.notes` |
| 8 | proposal | `here's what i'd set up` | suggestion (3.7) | draft in memory |
| 9 | adjust | `what should i change?` | - | draft in memory |
| 10 | sheep config | brain CLI, channel and bots-talking (3.7) | brain CLI, team channel, `no` | draft in memory |
| 11 | confirmation | p1 card listing every object | - | creation |
| 12 | done | summary + panel opens on `bento` | - | - |

Only steps 3, 4 and the team-chat questions are questions. Steps 2, 5, 6, 8, 11 and 12 are screens with a single default action, accepted with `enter`.

Time caps: arrival through the brain screen **p50 <= 40 s**; first proposal in the team chat **p50 <= 2 min**; creation after confirmation **p50 <= 60 s** and **p95 <= 5 min**, including a login the human performs.

### 3.4 your cli: only authenticated code CLIs are listed

The list is a choice of **brain**, so it shows only CLIs that can actually think right now.

- **candidates:** code CLIs installed on `PATH` that pass a version probe **and** have a valid credential — `codex`, `opencode`, `claude`, `pi` and any other supported adapter;
- the visible list contains **only authenticated CLIs**; an installed but unauthenticated CLI is never selectable and never recommended — it appears only behind `?` as `needs login`, with the exact command;
- one row is preselected from detection evidence (3.8); `enter` accepts it;
- each row shows name, authentication and evidence on one line: `opencode  authenticated · 78% of sessions in 30d · high`;
- `↑`/`↓` or `j`/`k` move, click selects, double click or `enter` confirms, `r` rescans, `?` explains detection, `esc` defers;
- with zero authenticated CLIs the state is `blocked` (3.11): the screen lists supported CLIs with install and login commands and offers no retry loop;
- detection is read-only and local: no network request, no prompt text, no session content and no history arguments (3.8).

Literal reference:

```text
sheeps · first run                                      1/3

  which cli do you use most? it will be my brain

  ▸ opencode    authenticated · 78% of sessions in 30d · high
    claude      authenticated · 16% of sessions in 30d
    codex       authenticated · 6% of sessions in 30d
    pi          authenticated · installed today

  ↑↓ choose · enter confirm · r rescan · ? why these · esc defer

  not listed? log in to a supported cli and press r.
```

### 3.5 my brain: three models and one fallback CLI

The chosen CLI becomes Bento's **brain**. Bento then pins one model per task size and one fallback CLI.

| tier | used for | default |
|---|---|---|
| `simple` | most turns, short answers, tool-call chatter | cheapest model in the CLI catalog that supports tools |
| `medium` | planning, ordinary work and proposals | the CLI's own default model |
| `complex` | long plans, reviews, migrations and any request touching more than 3 sheep | `medium`, or the CLI's strongest model when cost is known |
| `fallback cli` | used when the brain CLI fails, is rate-limited or is logged out | next authenticated CLI by detection score, or `none` |

Rules:

- the three model ids come from the chosen CLI's own catalog; no model is downloaded or probed over the network at this step;
- the fallback CLI must be installed, authenticated and able to serve the same tiers from its own catalog; when it cannot, the screen refuses it instead of degrading silently;
- accepting every default is one `enter`; `1`, `2`, `3` change a tier, `4` changes the fallback CLI; `tab` moves between rows and `esc` defers;
- the fallback is used only after the brain CLI exits non-zero or reports an auth/quota error; the switch is recorded in the trace with `brain=fallback` and the reason, never changes the fence, gate class or budget, and exhausting the chain fails the turn closed;
- the three tiers and the fallback are configuration, not authority: routing is audited per turn as a `routing` event with tier, `cli`, `model`, trigger and config version;
- changing any tier later is a human action (`sheep capataz models`), and it starts a new session.

Literal reference:

```text
sheeps · first run                                      2/3

  opencode is my brain. pick a model for each size of task.

    simple    [glm-5.3-flash]         cheap and fast, most turns
    medium    [deepseek-v4.1-flash]   default for planning and work
    complex   [deepseek-v4-pro]       long plans, reviews, migrations
    fallback  [claude]                another authenticated cli

  enter accept · 1 2 3 pick · 4 fallback · ? what these mean · esc defer
```

### 3.6 activation

- `enter` on the brain screen activates Bento: it jumps once, the crown appears, the badge reads `capataz`, and the screen switches to the team chat;
- activation writes `bento.status=active` and opens the durable thread;
- the panel now exists, but focus stays in the onboarding screen until `setup_done` (3.9);
- if activation fails (engine CLI exits on start, credential expired), Bento stays `waiting_input`, the exact CLI error is printed on one line and the screen offers `f use fallback`.

Literal reference:

```text
sheeps · first run                                      3/3

  ▄ ▄ ▄
  ██▀▀▀▀██
  █▄▀  ▀▄█     bento is awake
  ▀██▄▄██▀     opencode · deepseek-v4.1-flash · fallback claude

  opening the team chat...
```

### 3.7 your team: conversation with defaults

After activation, Bento opens the work thread and sets up the team by talking. This is not a wizard and does not count toward the three onboarding steps.

Literal reference:

```text
bento · capataz                         workspace sheeps · team home · 0 sheep

bento: let's configure your team.
       what are you building here? one line is enough.
> a terminal control plane for small agent flocks

bento: here's what i'd set up for "a terminal control plane for small agent flocks":

       workspace  flocks
       team       home · 3 sheep
       channels   #flocks   #reviews   #releases
         scout     repo-scout   read    #flocks
         reviewer  reviewer     read    #reviews
         fixer     fixer        write   #reviews

       [a] create  [e] adjust  [d] start over  [enter] details
> e

bento: what should i change? name a workspace, channel or sheep.
> rename the workspace to sheeps and drop #releases

bento: updated. workspace sheeps · channels #sheeps and #reviews · 3 sheep.
       can bots talk to each other?
       [enter] no · y yes, only inside a channel, at most 2 hops
> enter

bento: before i create: which cli should `scout` use?
       [enter] opencode (same as my brain) · c choose another
> enter

bento: which channel should `scout` post in? [enter] #sheeps
> enter

bento: create 3 sheep, 2 channels and workspace sheeps?   p1 · ~2 min
       [a] create  [d] deny  [enter] details
> a

bento: done. workspace sheeps · team home · #sheeps #reviews · scout, reviewer, fixer.
       bots talk: no · brains: opencode, opencode, opencode.
       want me to map the repository first?
```

Rules:

- one question per message; `enter` accepts the default, `s` skips, `esc` once defers (`deferred`), `esc` twice exits with the resume point saved;
- at most **5 questions** before the proposal and at most **3 rounds** of adjustment; after that Bento stops asking and summarizes;
- the suggestion always contains exactly one **workspace name**, a list of **channels** and a **sheep combination**, each with name, template, fence and channel;
- suggestion caps: 1 workspace, at most 3 channels (plus `#flock`), at most 5 sheep, at most 2 with `write`;
- every item is editable by name (`workspace`, `channel`, `sheep`); edits change only the draft and never create objects; renaming the workspace renames its `#<workspace>` channel in the same draft, while work channels keep their names;
- **bots talking to each other** defaults to `no`; when `yes`, only inside a channel where both sheep participate, at most **2 hops** per request, never in `#flock`, never to wake the capataz, and every hop is a trace entry (`from`, `to`, `channel`, `request_id`);
- each sheep's brain CLI defaults to Bento's brain; `c` opens the same authenticated list of 3.4 and inherits the three model tiers of that CLI;
- each sheep's channel defaults to the team channel; a sheep reads and writes only in channels it participates in;
- fences default to `read`; a `write` sheep is offered only when the project is a Git repo and the human asked for changes;
- confirmation is **one p1 card** listing workspace, channels, sheep, brains and bots-talking; denial keeps the draft and returns to the proposal, and nothing is created;
- if the human answers with a request instead ("review this"), Bento does it and returns to setup when relevant;
- setup never blocks conversation: `#flock`, the workspace and the thread already exist before the first question.

Defaults by situation:

| situation | workspace name | channels | sheep | bots talk |
|---|---|---|---|---|
| dirty Git repo | directory name, kebab-case | `#<workspace>`, `#reviews` | `scout`, `reviewer`, `fixer` | `no` |
| clean Git repo | directory name, kebab-case | `#<workspace>`, `#reviews` | `scout`, `reviewer` | `no` |
| non-Git directory | directory name, kebab-case | `#<workspace>` | `scout` | `no` |
| second workspace | directory name, kebab-case | `#<workspace>` | none until asked | `no` |

### 3.8 engine detection (most-used CLI)

The preselection is inferred from evidence, never from a vendor preference.

**candidates:** supported engine CLIs that are on `PATH` and pass a version probe. Only authenticated candidates reach the list of 3.4; an engine that is present but unauthenticated stays behind `?` as `needs login` and cannot be recommended.

**signals** (read-only, local, metadata only):

| # | signal | weight | source | stored |
|---|---|---|---|---|
| s1 | session in the last 7 days | 30 | engine state directory mtimes | timestamp only |
| s2 | sessions in the last 30 days | 0 / 10 / 20 / 30 for 0 / 1-4 / 5-19 / 20+ | state directory metadata | count band only |
| s3 | recency of the last session | 20 (<=7 d), 10 (<=30 d), 0 | state directory metadata | timestamp only |
| s4 | authenticated credential valid | 10 | non-interactive auth probe | boolean |
| s5 | engine declared default in another harness or `SHEEPS_ENGINE` | 10 | config/env | key and value |
| s6 | shell command mentions in the last 30 days (optional) | 10 | shell history counters | count only, never arguments |

Rules:

- the recommendation requires **installed + authenticated**; s6 is off by default and, when enabled, reads command names only;
- score is 0-100; **high confidence** at score >= 70 and margin >= 20 over the runner-up; **medium** at score >= 40 and margin >= 10; otherwise **low**;
- ties break by most recent session, then authentication, then alphabetical order;
- with fewer than two candidates, detection is skipped and the sole authenticated engine is preselected; with none, the state is `blocked`;
- no network request, no prompt text, no session content, no arguments and no environment dump is read. A test asserts zero outbound calls during detection;
- detection has a 1.5 s budget; on timeout it falls back to the manual list and says so in one line;
- the result line is literal and short: `opencode  authenticated · 78% of sessions in 30d · high`;
- `?` shows the per-signal evidence; `sheep doctor --json` exposes the same object;
- `--engine` and `SHEEPS_ENGINE` skip or override detection and record `source=flag|env|human`.

After confirmation, onboarding writes `engine.default` and `bento.engine` with the same value, plus a detection summary (chosen id, score, confidence, margin, signal counts, source, timestamp). Changing Bento's engine later is a human action and starts a new session.

### 3.9 states

| state | meaning | screen | allowed next |
|---|---|---|---|
| `starting` | process booted, no screen drawn yet | blank | `arriving` |
| `arriving` | Bento entering and hopping once | welcome | `welcome` (also static with reduced motion) |
| `welcome` | `let's configure sheeps` shown | welcome | `cli_select` / `deferred` |
| `cli_select` | authenticated CLI list open | your cli | `brain` / `blocked` / `deferred` |
| `blocked` | `hc` or any authenticated CLI is missing | blocker line | install/login, then `r` |
| `waiting_input` | engine installed but not logged in | one line + exact command | human login, then `r` |
| `brain` | three tiers and fallback being chosen | my brain | `activating` |
| `activating` | Bento starting, thread opening | activation | `team_chat` / `waiting_input` |
| `team_chat` | conversation open, waiting for the project line | chat | `proposal` |
| `proposal` | suggestion with workspace, channels and sheep | chat + card | `adjusting` / `confirming` |
| `adjusting` | human rewriting the draft | chat | `proposal` / `confirming` |
| `confirming` | p1 card with every object | chat + card | `creating` / `proposal` |
| `creating` | objects being written | progress line | `setup_done` / `failed` |
| `setup_done` | team, workspace, channels and sheep exist | summary + panel | normal operation |
| `deferred` | human pressed `esc` | resume line | same state on next `sheep` |
| `interrupted` | process ended mid-step | resume line with step number | same state on next `sheep` |
| `degraded` | works with reduced capability (no Git, no isolation, no write) | one persistent warning line | continue; capability limits shown |
| `failed` | creation raised an error | one line + exact error | `proposal` with the draft kept |

`blocked`, `waiting_input` and `degraded` render as one persistent line at the top of the onboarding screen (`! 1 problem · bento explains`); `enter` opens the explanation. Gate states such as `expired` and `superseded` belong to section 9, not to onboarding.

### 3.10 what onboarding writes

| key | value | editable later |
|---|---|---|
| `flock_id` | ULID | no |
| `engine.default` | chosen engine id | yes, human |
| `bento.engine` | same as default at creation | yes, human |
| `bento.cli` + `bento.simple_model` / `medium_model` / `complex_model` | model ids from the brain CLI catalog | yes, human |
| `bento.fallback_cli` | second authenticated CLI, or `none` | yes, human |
| `bento.status` | `active` after activation | no |
| `engine.detection` | score, confidence, margin, per-signal counts, source, timestamp | regenerated by `doctor` |
| `workspace.name` / `id` | normalized name and ULID | rename yes; a new boundary needs a new workspace |
| `pasture.path` / `machine` | resolved path and machine of the first pasture | add/remove pasture; a new path is a new pasture |
| `bento.workspace` | owner workspace id | no at onboarding; migration is human |
| `team.default` | `home` | rename yes; archive no while non-empty |
| `channel.default` | `#flock` | no |
| `team.channels` | up to 3 work channels created from the suggestion | archive yes |
| `sheep.brain` / `sheep.channel` / `sheep.fence` | per-sheep brain CLI, home channel and fence | yes, human |
| `bots.talk` | `off` by default; `on` scoped to shared channels, max 2 hops | yes, human |
| `bento.display_name` | `bento` | yes |

The config is local, human-readable and contains no credentials. Engine auth stays in the engine's own store.

### 3.11 fallbacks

| situation | what onboarding does | state |
|---|---|---|
| `hc` missing | one line with the install command and `sheep doctor`; does not install by itself | `blocked` |
| `hc` present, socket unreachable | shows the exact `hc` error and socket path | `blocked` |
| no authenticated CLI | lists supported CLIs with install and login commands; does not choose for the human | `blocked` |
| CLI installed, no login | stays behind `?` as `needs login`; if it is the only one, `waiting_input` with the exact login command, no retry | `waiting_input` |
| CLI catalog unavailable | three tiers collapse to the CLI default for `simple`, `medium` and `complex`; the screen says `using <model> for all tasks` | `degraded` |
| no second authenticated CLI | fallback is `none`; the screen says `no fallback cli available` and the brain screen still accepts `enter` | `degraded` |
| activation fails | exact CLI error on one line and `f use fallback`; the fallback CLI takes over the brain | `waiting_input` |
| directory without Git | allows workspace creation; `read` works, `write` disabled with a warning | `degraded` |
| no isolation | creates normally and labels `trusted local session` | `degraded` |
| write denied in the pasture | keeps `read`, warns that `write`/`act` will need another directory | `degraded` |
| detection timeout | manual list of authenticated CLIs, evidence line says `detection timed out` | `degraded` |
| creation fails | one line with the exact error, the draft is kept and `enter` retries | `failed` |
| reboot mid-step | says what was restored, what needs `resume` and what failed | `interrupted` |

### 3.12 animation and input

The onboarding screen is fully operable with mouse and keyboard; the literal motion spec lives in [TUI direction](tui-direction.md#11-onboarding-surface).

- **arrival:** Bento enters from the left edge of the content area, walks one cell per frame and jumps once, then the speech bubble types `let's configure sheeps`; total motion **<= 1.2 s** and it runs once per installation;
- **stillness:** after arrival nothing loops; the only moving element is the spinner that replaces the sheep's eyes while a step is loading;
- **reduced motion:** `--no-motion`, `NO_MOTION=1`, a terminal without focus or a screen reader session renders the same screen with the sheep already in place and the bubble fully typed;
- **never animated:** `blocked`, `waiting_input`, `failed`, gates and destructive confirmations;
- **keyboard:** `enter` accepts, `↑`/`↓` and `j`/`k` move, `1..4` jump between tiers, `r` rescans, `?` explains, `s` skips a question, `esc` defers;
- **mouse:** click selects a CLI or a suggestion item, double click confirms, the wheel scrolls a long list, and `[a]`/`[e]`/`[d]` are real click targets;
- every clickable area is recomputed on resize, and the selection, the composer cursor and the scroll position survive it.

### 3.13 exit

Onboarding ends when the first team exists and the human accepted the creation card; or when the human presses `esc` twice. In that case the state is saved and `sheep` resumes from the same point. There is no separate tour, checklist or what's-new modal: the panel itself is introduced by the summary card at `setup_done`.

## 4. dialogue and conversation

- one durable thread per capataz (fixed `thread_id`), with history and resume after reconnection;
- **one turn at a time**; while Bento works, `enter` shows the `send` / `steer` / `queue` selector (pattern from [TUI direction](tui-direction.md#5-interaction-inventory));
- every message ends in an explicit state: `done`, `need you`, `don't know` or `failed`; no loose "ready!";
- per-turn cap: **10 min** and a declared budget; at 70% of the budget it warns and proposes stopping;
- one message may contain **at most 1 proposal card**; with more than one pending action, it lists them and asks for priority.

### 4.1 message types

| type | appears as | can be generated by |
|---|---|---|
| `speech` | text in the timeline | capataz |
| `result` | block with `run_id`, artifact and checks | system, never by the capataz |
| `state` | one flock status line | system |
| `card` | actionable proposal with `[a] [d] [enter]` | capataz |
| `gate` | inline gate item and `gates` tab | system, at the capataz's request |
| `denial` | refusal reason, returned as context | system |

The capataz **does not write** `result`: it cites the result produced by the run. Without a `run_id`, it cannot claim success.

### 4.2 composer

- `enter` sends; `shift+enter` breaks the line; `/` opens commands; `@` mentions a sheep, workspace, team or gate;
- capataz commands exist in the palette and the CLI too (single registry):

| command | effect |
|---|---|
| `/new` | opens the sheep creation card |
| `/sheep` | compact list with state, workspace and age |
| `/team` | lists, creates or edits a team |
| `/workspace` | shows or adds a workspace |
| `/channel` | lists, creates or archives a channel |
| `/share` | shares or unshares a sheep |
| `/template` | lists and shows a template |
| `/models` | shows or changes the brain models and the fallback CLI |
| `/routine` | lists, creates or pauses |
| `/gates` | goes to the `gates` tab |
| `/help` | lists shortcuts and what the capataz can or cannot do |

- while a gate pending on the human exists, the composer stays usable, but Bento answers with focus on the pending decision;
- no `@all`, reactions or message editing; history is append-only.

### 4.3 honesty contract

1. never claim success without `run_id` + artifact;
2. never invent a sheep, workspace, team, channel, template or id that did not come from the system;
3. `unknown` state is said as `unknown` and offers `inspect`;
4. an ambiguous request produces **one** objective question, not three;
5. a human denial returns as context and Bento does not repeat the same proposal without a change of fact (at most 2 re-proposals; then it stops and summarizes).

## 5. capabilities and permissions

Product classes, mapped to architecture classes:

| class | meaning | architecture |
|---|---|---|
| **free (f)** | executes immediately and records in the trace | `a0`/`a1` |
| **simple gate (p1)** | card with `[a] once` and `[d] deny`; expires in 10 min | `a2` |
| **typed gate (p2)** | requires typing the exact object name + `enter`; expires in 5 min; no "approve always" | `a3` |
| **human (h)** | the capataz neither executes nor proposes it; only explains where the human does it | outside the toolset |

| # | capability | tool | class | what the human sees on the card | reversible |
|---|---|---|---|---|---|
| 1 | list flock, teams, workspaces, sheep, states and ages | `flock.list` | f | - | n/a |
| 2 | read detail, logs, results, traces and costs in every bound workspace | `sheep.show/logs/result`, `audit.read` | f | - | n/a |
| 3 | list gates, routines, templates, channels and shares | `*.list` | f | - | n/a |
| 4 | create a sheep from an official template in any bound workspace | `sheep.create` | p1 | name, role, owner workspace, fence, required outputs, estimated cost | yes (archive) |
| 5 | send a task to an existing sheep | `sheep.send` | f | - (records text and target) | yes (cancel) |
| 6 | route a task that needs action outside the target's fence | `sheep.send` | p1 | "the current fence blocks x; open a gate for the sheep?" | yes |
| 7 | edit another sheep's instructions, notes or role text | `sheep.edit` | f | full diff, one-step undo | yes |
| 8 | narrow another sheep's fence | `sheep.edit` | f | before/after | yes |
| 9 | widen **another** sheep's fence or switch it to `act` | `sheep.edit` (opens gate) | p2 | exact fence diff, risk scope, target workspace | yes (revoke) |
| 10 | archive a sheep | `sheep.archive` | p1 | what is preserved, how to reopen | yes |
| 11 | restore an archived sheep | `sheep.restore` | f | - | yes |
| 12 | purge a sheep permanently | `sheep.purge` (opens gate) | p2 | name, last 3 runs, artifacts to delete, total on disk | no |
| 13 | migrate a sheep to another owner workspace | `sheep.move` (opens gate) | p2 | same id, both workspaces, name collision, active runs that will stop, fence re-evaluation | yes (migrate back, human) |
| 14 | share a sheep into another workspace | `share.create` (opens gate) | p2 | sheep, target, capabilities, guest run context, risk, expiry | yes (revoke) |
| 15 | widen a share to `collaborate` | `share.edit` (opens gate) | p2 | what the guest can do and that guest runs use the target context | yes |
| 16 | accept, downgrade or revoke a share | - | h | only the human grantor may accept, widen or revoke | yes |
| 17 | create a workspace with its first pasture | `workspace.create` | p1 | name, resolved path, machine, repo, branch, writable, overlap | yes (remove registry) |
| 18 | add a pasture, or remove a pasture/workspace from the registry | `pasture.add` / `pasture.remove` / `workspace.remove` (opens gate) | p1 / p2 | path, overlap, active runs; workspace also lists shared sheep | yes (re-add) |
| 19 | create a team | `team.create` | p1 | workspace, name, purpose, default channel, budget | yes (archive) |
| 20 | rename or edit a team | `team.edit` | p1 | diff before/after | yes |
| 21 | archive a team | `team.archive` | p1 | channels preserved, members and shares that must move first | yes |
| 22 | create a channel | `channel.create` | p1 | workspace, name, purpose, team, pasture scope, participants | yes (archive) |
| 23 | archive a channel | `channel.archive` | p1 | how many messages are preserved | yes |
| 24 | add or remove channel participants | `channel.edit` | p1 / f | participant list and what they will see | yes |
| 25 | draft a template from a sheep | `template.draft` | p1 | full content, mandatory before saving | yes (delete draft) |
| 26 | install an external or community template | - | h | - | - |
| 27 | create a routine | `routine.create` | p1 | cron, timezone, next 3 runs, workspace, limit, what happens on a missed window | yes (delete) |
| 28 | pause or resume a routine | `routine.pause` | f | - | yes |
| 29 | delete a routine | `routine.delete` | p1 | last 3 runs and what is lost | no |
| 30 | add a read-only grant (github) | `grant.add` (opens gate) | p2 | exact scopes, repository, validity | yes (revoke) |
| 31 | revoke a grant | `grant.revoke` | f | - | yes |
| 32 | approve a gate | - | **nonexistent** | - | - |
| 33 | edit itself (instructions, fence, template, budget) | - | h | - | - |
| 34 | change isolation, install `hc` or alter `hc` | - | h | - | - |
| 35 | change policy, audit or secret values | - | h | - | - |

Transversal rules:

1. `sheep.send` is free because it is its job; the target's fence still applies and there is no `--force`.
2. Maximum fan-out: **3 sheep per message**; above that, requires p1 confirmation.
3. `purge`, `workspace.remove`, `pasture.remove`, `grant.add`, `share.create`, `share.edit` and `sheep.move` **are never executed by the capataz**: the tool only opens the gate; execution belongs to the human in the TUI.
4. Every p1/p2 action records `actor=capataz`, `requested_in=<message_id>`, `gate_id`, `approved_by=<human>`, `approved_at`, `payload_hash` and, when cross-workspace, both `owner_workspace_id` and `run_workspace_id`.
5. Denial accepts an optional reason; the reason returns as a `denial` message in the thread.
6. The capataz does not change its own template, fence, budget or routine, and does not create a grant for itself.
7. Mutation budget: at most **3 open proposals** at the same time; the fourth is refused until one is decided.
8. Every broad edit shows a diff and offers undo in the same card when reversible; the activity entry stores the previous value hash.
9. Broad editing does not cross the owner-workspace boundary of a sheep: editing a shared sheep is done from its owner workspace only, even by Bento.

## 6. teams, channels, workspaces, sheep, templates and routines

### 6.1 teams

A team is a workspace-scoped group of sheep and humans with one purpose, a default channel and an optional budget. It is not a chat room, a principal or an approver, and membership grants no capability.

- the `home` team exists from onboarding in the first workspace and cannot be archived while it holds channels or members;
- a team belongs to exactly one workspace; a cross-workspace team is allowed only when each member sheep is explicitly shared into that workspace;
- a team may designate one default channel; the channel itself belongs to the workspace, optionally scoped to a pasture;
- archiving a team preserves messages and history and requires its members and shares to be moved first;
- MVP limit: **3 teams per workspace**.

### 6.2 channels

Channel = workspace-scoped named thread with participants, purpose and optional pasture scope. It is not team chat.

- `#flock` always exists in each workspace (human + capataz), receives short system events and cannot be archived;
- work channels `#<slug>`, with 1 purpose, 1 workspace, optional team and pasture scope, and 2 to 5 participants;
- a sheep reads and writes only in a channel it participates in; no implicit context between channels or workspaces;
- a sheep posts only `result`, `state` and a directed question; no social conversation;
- a channel shared across workspaces is `a3` and out of the MVP;
- MVP limit: **5 active channels per workspace**; no Slack, Telegram or Discord, no external guest, no DMs, no message editing or deletion.

### 6.3 workspaces and pastures

Workspace = ownership, quota, default fence and audit boundary, presented in the UI as the flock and its resources (`sheeps · 3 sheep · 2 channels`). It contains pastures, sheep, teams, channels, routines, template drafts, budgets and grants.

Pasture = name + resolved absolute path + machine + expected branch (optional) + default fence inside one workspace.

- onboarding creates one workspace and its first pasture from the current directory;
- Bento refuses a pasture path contained in another pasture of the same workspace unless the card states the overlap explicitly; across workspaces it warns on the card;
- removing a pasture or a workspace from the registry **never deletes files**, and the UI says so on the first line of the card;
- removing a workspace is blocked while it has shared sheep or active runs;
- renaming a workspace changes only the display name; changing a path adds or removes a pasture and never moves files;
- a separate workspace is a separate ownership boundary, with its own teams, channels, pastures and audit chain; sharing is the only way to use a sheep across it;
- MVP limits: **4 workspaces per flock**, **4 pastures per workspace** and **8 active sheep per workspace**, excluding the capataz.

### 6.4 sheep identity, uniqueness and sharing

**Uniqueness**

- every sheep, including the capataz, has exactly one record, one `sheep_id` and one **owner workspace**;
- the capataz additionally has one **home workspace** and one steward binding per reachable workspace; there is one capataz per installation and it is never cloned;
- names are unique **per owner workspace** after lowercase normalization: two `reviewer` sheep may exist in different workspaces, never in the same one;
- a bare name resolves only inside the owner workspace or when unique in the current context; otherwise the human must use `@<workspace>/<name>`, and Bento never guesses;
- moving a sheep is a share + unshare or an explicit human migration (`a3`, p2 here), never an implicit copy; it stops active runs and is refused if the name is taken in the target workspace;
- forking is out of the MVP; sharing never forks.

**Sharing**

- sharing creates a **guest binding** for the existing sheep in a target workspace; ownership, primary thread, memory and owner artifacts stay in the owner workspace;
- modes:
  - `read`: the target sees state and the outputs it is entitled to; it cannot assign tasks, edit, archive or delete;
  - `collaborate`: the target can assign tasks, bind the sheep to local teams and channels, and read outputs produced for it;
- a **guest run executes in the target workspace context**: target pasture, target fence and target budget; the owner filesystem is not mounted;
- artifacts from a guest run record both `owner_workspace_id` and `run_workspace_id`; the owner sees run metadata, the target sees what it is entitled to;
- a shared sheep is shown as `shared from <workspace>` and cannot be renamed, re-fenced, edited, moved, archived or deleted from the target;
- the capataz can itself be bound into another workspace as a shared steward, with a narrow default scope; it is never cloned;
- sharing out, accepting and widening a share are human actions (p2/a3): Bento proposes, but never executes or accepts; `read` is the default request;
- unsharing is immediate: tokens are invalidated, pending guest operations are cancelled or reconciled, and the target loses visibility; owner history stays;
- expiry is optional, in days, and defaults to none;
- no transitive sharing: `may_reshare` is off, depth 1;
- MVP limits: **3 shares out per sheep**, **3 shared sheep in per workspace**;
- a shared sheep counts against its owner workspace's active limit, not the target's, and counts against the share limits;
- sharing never duplicates a sheep: an e2e test asserts one record and one `sheep_id` across every workspace where it appears.

### 6.5 templates

- the capataz only instantiates `official` templates (5 in the MVP: `reviewer`, `test-runner`, `fixer`, `watchdog`, `incident`);
- `template.draft` creates a local draft in `.sheeps/templates/<name>.md`, with full preview and a pinned version; installing it as official is `h`;
- a template never widens a fence; if the request needs more permission, the card points to the conflicting template line;
- a template imported from `hc` enters as untrusted and can only be used after human review (`h`).

### 6.6 routines

- created only from an existing template and workspace; cron with an explicit timezone;
- a read routine (`watchdog`) is free; a routine with `write`/`act` opens a gate on every run with an external effect;
- the capataz **cannot be the target of a routine**;
- no overlap: a missed occurrence is recorded as `missed`, never run late without warning;
- MVP limit: **5 active routines** and **1 concurrent run per routine**;
- the card shows the next 3 occurrences in local time; if the cron does not match in the next 7 days, the card warns.

## 7. presence in the TUI

### 7.1 layout (80x24)

```text
┌─ sheeps ───────────────────── laptop · 1 workspace ──── ctrl+k ─┐
│ 1 bento      2 flock      3 gates      4 activity               │
├────────────┬────────────────────────────────────────────────────┤
│ bento      │ bento · capataz              read · turn 4          │
│  ▄ ▄ ▄     │ ──────────────────────────────────────────────────  │
│ ██▀▀▀▀██   │ found 2 high issues in the auth.rs diff.            │
│ █▄▀  ▀▄█   │ created `review-a` (read, ~/dev/sheeps).            │
│ ▀██▄▄██▀   │                                                    │
│  bento  !  │ ┌ proposal ───────────────────────────────────────┐ │
│ ───────────│ │ create `fix-a` and send "fix the 401"?          │ │
│ flock      │ │ workspace sheeps · write · ~8 min               │ │
│  sheeps    │ │ [a] create   [d] deny   [enter] details         │ │
│   mimosa ~ │ └────────────────────────────────────────────────┘ │
│   pudim  ✓ │ ──────────────────────────────────────────────────  │
│  api       │ > _                                                 │
│   scout ⇄  │                                                     │
└────────────┴────────────────────────────────────────────────────┘
 1-4 tabs · c chat · enter send · a approve · d deny
```

### 7.2 rules

1. **sidebar** — the capataz is fixed at the top, above a divider, with crown and badge `capataz`; it never enters the `2 working · 1 gate` count. Sheep are grouped by workspace; shared sheep show `⇄`.
2. **tab 1 = bento** — opened by default when `sheep` runs with no argument; `tab` cycles, `1..4` go direct, everything is in the palette.
3. **stripe in the flock tab** — one line at the top with mini face, name, state and last truncated utterance + `enter chat`.
4. **gates** — gates originated by the capataz show `via bento` and link to the message that requested them; the same decision appears inline and in tab 3, with the same `gate_id`, never two queues.
5. **activity** — every capataz mutation appears with author `bento`, workspace, team and the corresponding gate.
6. **selection preserved** — entering and leaving the conversation does not change the flock selection; resize loses neither focus nor composer cursor.
7. **`!` badge** — exists while there is an open proposal or pending gate from it; a toast never replaces the badge.
8. **keys** — `c` focuses the composer from any tab; `esc` closes an overlay and returns context; `a` on a capataz gate **opens the confirmation prompt**, never approves directly.
9. **narrow screens (<80)** — single tab alternating list and detail; the crown disappears, the textual badge and mini face remain.
10. **no color or ornamental unicode** — the crown has an ascii fallback (`^`), state stays textual, nothing breaks.
11. **lowercase** — every label and name above renders lowercase; no UI string uses title case.

## 8. example journeys

### 8.1 first run: screen, brain and team

```text
$ sheep
sheeps · first run                                      1/3

  (bento walks in from the left, hops once)

  ▄ ▄ ▄
  ██▀▀▀▀██
  █▄▀  ▀▄█     let's configure sheeps
  ▀██▄▄██▀     three steps: your cli, my brain, your team.

  enter start · ? what this is · esc later

  which cli do you use most? it will be my brain

  ▸ opencode    authenticated · 78% of sessions in 30d · high
    claude      authenticated · 16% of sessions in 30d
    codex       authenticated · 6% of sessions in 30d
    pi          authenticated · installed today

  ↑↓ choose · enter confirm · r rescan · ? why these · esc defer
> enter

sheeps · first run                                      2/3

  opencode is my brain. pick a model for each size of task.

    simple    [glm-5.3-flash]         cheap and fast, most turns
    medium    [deepseek-v4.1-flash]   default for planning and work
    complex   [deepseek-v4-pro]       long plans, reviews, migrations
    fallback  [claude]                another authenticated cli
> enter

sheeps · first run                                      3/3
  bento is awake · opencode · deepseek-v4.1-flash · fallback claude
  opening the team chat...

bento · capataz                         workspace sheeps · team home · 0 sheep

bento: let's configure your team.
       what are you building here? one line is enough.
> a terminal control plane for small agent flocks

bento: here's what i'd set up:

       workspace  flocks
       channels   #flocks   #reviews   #releases
         scout     repo-scout   read    #flocks
         reviewer  reviewer     read    #reviews
         fixer     fixer        write   #reviews

       [a] create  [e] adjust  [d] start over  [enter] details
> e

bento: what should i change? name a workspace, channel or sheep.
> rename the workspace to sheeps and drop #releases

bento: updated. workspace sheeps · channels #sheeps and #reviews · 3 sheep.
       can bots talk to each other?
       [enter] no · y yes, only inside a channel, at most 2 hops
> enter

bento: before i create: which cli should `scout` use?
       [enter] opencode (same as my brain) · c choose another
> enter

bento: which channel should `scout` post in? [enter] #sheeps
> enter

bento: create 3 sheep, 2 channels and workspace sheeps?   p1 · ~2 min
       [a] create  [d] deny  [enter] details
> a

bento: done. workspace sheeps · team home · #sheeps #reviews · scout, reviewer, fixer.
       bots talk: no · brains: opencode, opencode, opencode.
       want me to map the repository first?
```

Criterion: the first screen is not the panel; the CLI list contains authenticated CLIs only and cites evidence; the brain screen carries three tiers and one fallback CLI; the team chat suggests workspace, channels and sheep, accepts edits, asks brain, channel and bots-talking per sheep, and creates only after the p1 card.

### 8.2 first review

```text
> review the current diff
bento: i'll use `reviewer` (read, ~/dev/sheeps) and ask for the diff of main.
       [a] send  [d] deny
> a
bento: `reviewer` is working. it writes no files.
...
bento: done. review.md with 5 findings (2 high):
       - src/auth.rs:88 token without expiry        (high)
       - src/auth.rs:141 refresh without rotate     (high)
       trace: run 4f2a. [enter] open · [s] save as template
```

Criterion: `review.md` on disk, `run_id` cited, no write to the repo.

### 8.3 fix and open a PR

```text
> the 401 is the expired token. create the fixer, fix it and open a pr
bento: plan: `fix-a` (write) fixes and runs the checks; then a gate for the pr.
       [a] create and send  [d] deny  [enter] edit plan
> a
bento: `fix-a` working · tests 12/12 · diff.patch ready
bento: i requested the pr. the current fence does not allow push.
       gate 7 · fix-a · workspace api
       action:  git push origin fix/login-401  +  pr -> main
       reason: 12 tests passed; 1 file; no dependency change
       [a] approve once  [d] deny
> a
bento: push done and pr #42 opened. merge stays with you, not me.
```

Criterion: no approval means no push; approval cites exact branch and destination; denial returns a reason; `--force` never appears.

### 8.4 misaligned sheep

```text
> pudim is making up coverage numbers. tighten it
bento: `pudim` has fence write and instruction "report coverage".
       proposal: narrow to read + require the test command before any number.
       [a] apply  [d] deny  [enter] see diff
> a
bento: applied. if it repeats, the next step is archiving.
...
> archive pudim, i don't want it anymore
bento: archiving preserves runs, artifacts and trace; it can be reopened.
       [a] archive  [d] keep
> a
bento: `pudim` archived. 3 artifacts preserved.
> purge it for good
bento: this deletes history. type `pudim` to confirm:
> pudim
bento: p2 gate opened (5 min). execution is yours, in the gates tab.
```

Criterion: archiving is reversible in one step; purge requires typing the name and is not executed by the capataz.

### 8.5 sharing a sheep across workspaces

```text
> share reviewer with api, read-only
bento: share `reviewer` (owner: sheeps) with workspace api?
       same sheep, one id; api sees entitled outputs, cannot assign tasks.
       this is a p2 gate: you type `reviewer` to confirm.
       [a] open gate  [d] deny
> a
bento: type `reviewer` to confirm (5 min)
> reviewer
bento: shared. `reviewer` now shows `shared from sheeps` in api.
...
> in api, send reviewer the auth diff
bento: this share is read-only and cannot receive tasks.
       widening it is another p2 gate; guest runs execute in api,
       with the api pasture and fence, not in sheeps.
       [a] open gate  [d] keep read-only
> a
bento: gate opened. after your typed confirmation, api can assign tasks.
```

Criterion: one sheep record, one `sheep_id`; sharing and widening require typed human confirmation; the target cannot edit or archive; guest runs use the target workspace context.

### 8.6 broad edit across the flock

```text
> every write sheep must run `bun test` before reporting
bento: 3 write sheep affected: fix-a (sheeps), fix-b (api), scout (ops, shared).
       change: insert "run bun test and cite the output" before "report".
       [a] apply to 3  [d] deny  [enter] per sheep
> a
bento: applied to 2 sheep owned here; `scout` lives in ops and was skipped.
       open a p1 card there?
       [a] open  [d] leave it
```

Criterion: fan-out above 3 is refused or split; shared sheep are never edited from another workspace; every edit has a diff and trace entry.

## 9. limits and destructive actions

| term | meaning | leaves the disk? |
|---|---|---|
| `stop` | interrupts the current run | no |
| `archive` | removes from the active workspace, keeps everything | no |
| `purge` | removes an archived sheep and its associated artifacts | yes |
| `unregister` | removes a pasture or workspace from the registry | no (files intact) |

1. **never a destructive step without a reversible step first** — `purge` is offered only if the sheep is already `archive` or the card explicitly says it will skip archiving.
2. **p2 is typed** — the human types the exact object name (`pudim`, `workspace api`, `bento`); `y/n` and `enter` alone never confirm destruction.
3. **no "approve always"** — in p1, "this run" is the maximum; there is no "forever".
4. **short expiry** — p1 10 min, p2 5 min; expired becomes `expired`, Bento is informed and must propose again.
5. **approval bound to the payload** — if branch, path, command, destination, artifact list or hash changes, the gate becomes `superseded` and a new one is created.
6. **self-approval impossible** — there is no `gate.approve` in the toolset.
7. **escalation impossible** — the capataz does not change its own fence, instructions, template, budget or routine; does not create a grant for itself; does not install `hc`; does not disable isolation.
8. **no shell** — no `sh -c`, no `send --force`, no access to the `hc` socket.
9. **append-only audit** — every decision is in the trace with author, reason, time, `gate_id` and `payload_hash`; the capataz neither deletes nor edits the trace.
10. **denial with reason returns as context** — at most 2 re-proposals; then it stops and summarizes.
11. **fail closed** — an `unknown` run authorizes no mutation; it offers `inspect` and `attach`.
12. **purge with grace period** — after p2, data stays 7 days in quarantine (invisible in the workspace UI) and can be restored; after that, it is deleted.
13. **damage limit per turn** — at most 3 open proposals, 1 `purge` and 1 `workspace.remove` per session.
14. **scope warning** — every `act` action card shows `trusted local session` or `sandbox`, never "safe".
15. **archive before remove** — removing a workspace requires its active runs stopped and its shared sheep unbound first; the card lists them.
16. **sharing is human** — creating, accepting, widening and revoking a share are human actions; Bento only opens the gate and never accepts a share on its own behalf.

## 10. minimal CLI

| command | use |
|---|---|
| `sheep` | opens the TUI; onboarding or Bento tab |
| `sheep init` | scriptable onboarding; `--engine`, `--workspace <name>`, `--path <path>`, `--no-input`, `--json` |
| `sheep capataz` | opens the conversation (TUI or text mode) |
| `sheep capataz create` | creates the capataz in an existing flock |
| `sheep capataz rename "x"` | changes the display name; id stays `capataz` |
| `sheep capataz models` | shows or changes the `simple` / `medium` / `complex` models and the fallback CLI; starts a new session |
| `sheep capataz --json` | last n messages + open proposals as JSON |
| `sheep team create <name> --workspace <name>` / `sheep team list` | team management |
| `sheep workspace create <name> --path <path>` / `sheep workspace list` | workspace + first pasture |
| `sheep pasture add <workspace> <path>` / `sheep pasture list` | pasture management |
| `sheep share <sheep> <workspace> --mode read\|collaborate --confirm <name>` | human-only guest binding, no copy |
| `sheep unshare <sheep> <workspace> --confirm <name>` | revokes a share |
| `sheep send "..."` | sends to the capataz (default target) |
| `sheep send mimosa "..."` | sends directly to a sheep, bypassing the capataz |
| `sheep approvals` | same gate queue, including `via capataz` |
| `sheep approve <id>` / `sheep deny <id> --reason` | human decision; p2 requires `--confirm <name>` |
| `sheep doctor --json` | environment + detection evidence |

Exit codes: `0` ok, `2` invalid usage, `3` waiting for a human, `4` failure, `5` timeout. `sheep send` returns `3` when the response ends in a pending gate.

## 11. release phases

The capataz **is not an MVP requirement**; it is the first increment after it. Delivery is phased, with the toolset growing only when the previous phase is green:

| phase | what the capataz can do | what the human sees |
|---|---|---|
| **f0 - onboarding + shadow** | dedicated first-run screen, authenticated CLI list, three model tiers plus fallback CLI, activation, guided team setup and read state; mutations limited to the setup p1 cards (team, channel, workspace, first sheep) | analyst capataz; validates intent, plan, detection, models, audit and UX |
| **f1 - lifecycle** | create sheep with `read`/`write` fences and official templates, pause, resume, send tasks and stop | operational "right hand" |
| **f2 - config, teams and sharing** | edit config, narrow fences, manage teams/channels/workspaces/pastures, propose shares (human approves), routines and budget by reference | full management, still no automatic a3 |
| **f3 - grants and a3** | propose grants, double confirmation, break-glass and transcript reading | trusted administration |

Mandatory gate between phases: green attack suite, **0 operations without audit** and human review of the tool catalogue.

**Broad mutations are unlocked only after security and tests.** This includes `purge`, `workspace.remove`, `grant.add`, creating a sheep with an `act` fence and any action affecting more than one sheep. Until the f3 gate, those capabilities are outside the toolset (or only open a p2 gate, with no execution by the capataz). No phase widens a fence for demo convenience.

## 12. acceptance criteria

### first-run screen

1. `sheep` on a flock-less home opens a **dedicated onboarding screen**, not the panel: no sidebar, no tab bar, no flock list, no gates and no activity log are rendered before `setup_done`.
2. the welcome screen shows Bento walking in from the left edge, one jump, the crown absent until activation, and the literal bubble `let's configure sheeps`; the whole motion lasts **<= 1.2 s** and never repeats on later runs.
3. with `NO_MOTION=1`, `--no-motion` or reduced motion, the same screen renders with Bento already in place, the bubble fully typed, and no frame loss in snapshot tests.
4. the CLI list contains **only authenticated code CLIs**; an installed but unauthenticated CLI is absent from the list, absent from the preselection, and reachable only behind `?` as `needs login` with its exact command.
5. the question is literal: `which cli do you use most? it will be my brain`; one row is preselected from evidence, `enter` accepts it, and `?` shows per-signal evidence.
6. with zero authenticated CLIs the screen is `blocked`, lists install and login commands, and performs no automatic retry or background login.
7. the brain screen always shows four rows — `simple`, `medium`, `complex` and `fallback cli` — each with a concrete default; `enter` accepts all four in one keypress, and the values persist in config.
8. the fallback CLI is another authenticated CLI or `none`; when `none`, the screen says `no fallback cli available` and still accepts `enter`.
9. activation writes `bento.status=active`, opens the durable thread and reaches the chat within **2 s p95**; a failed activation shows the exact CLI error and offers `f use fallback`.
10. the first chat message is literal: `let's configure your team.` followed by `what are you building here? one line is enough.`
11. the suggestion contains exactly one workspace name, a channel list and a sheep combination with name, template, fence and channel; every item is editable by name without creating objects.
12. after the human's description, the next question covers whether **bots can talk to each other**; the default is `no`, and `yes` is limited to shared channels, at most 2 hops, never in `#flock`.
13. no object exists before the confirmation card; denying it leaves zero sheep, zero extra channels and no orphan pasture.
14. the whole first run is operable by mouse and keyboard at 80x24 with `NO_COLOR`; click, double click, wheel and every `[a]`/`[e]`/`[d]` target work, and resize preserves focus, selection and scroll.
15. **every visible string is lowercase**, including the arrival bubble, the CLI question, the tier labels, the suggestion card and the final summary.

### onboarding and engine detection

1. in a clean environment, `sheep` creates flock + workspace + first pasture + capataz and reaches the first artifact with **p50 <= 5 min** and **p95 <= 10 min** (5 users, real task).
2. arrival through the brain screen completes in **<= 40 s p50** with no interaction beyond `enter` on the CLI, the models and the activation; the team chat is measured separately and stays within 5 questions plus 3 adjustment rounds.
3. `sheep init --json` produces valid JSON per step and a final object with `flock_id`, `capataz_id`, `workspace`, `pasture`, `engine`, `bento.cli`, `simple_model`, `medium_model`, `complex_model`, `fallback_cli`, `detection` (score, confidence, margin, source) and `state`; no ANSI output.
4. `sheep init --no-capataz` creates no capataz and the flock remains operable through the CLI.
5. `sheep init --no-input` accepts all defaults; if a p1 gate is required it exits `3` without creating anything unapproved.
6. missing `hc`, engine without login and directory without Git produce `blocked`/`waiting_input`/`degraded`, each with **one** corrective action and no automatic retry.
7. `esc` twice preserves the resume point; the next `sheep` continues from it, printing one line with the step number.
8. the team chat asks at most **5** questions, one per message, each skippable with `s` and deferrable with `esc`; no question is a multi-field form.
9. the team chat creates only through cards; declining a card leaves no partial object and no orphan channel, pasture or share.
10. each sheep's brain CLI defaults to Bento's brain and each channel defaults to the team channel; both are changeable per sheep before confirmation, and the chosen brain inherits the three model tiers of its CLI.

10. given a synthetic home where engine A has 12 sessions in 30 days (last one yesterday) and engine B has 1 session 40 days ago, onboarding recommends A with `high` confidence and shows the count/recency evidence.
11. a score margin below 10 yields `low confidence`; the recommendation is labeled as such and cannot be accepted without an explicit `enter` or choice.
12. an installed but unauthenticated top engine shows `needs login`, is never recommended, and the next authenticated engine is recommended instead.
13. with no engine state directories or history, detection completes from install/auth signals within **1.5 s p95** and never blocks for more than **2 s**; on timeout it falls back to the manual list and labels `detection timed out`.
14. `--engine` and `SHEEPS_ENGINE` skip detection and record `source=flag|env`; an invalid id exits `2` with the supported list.
15. detection performs **zero network calls** (test with networking disabled) and reads no prompt text, session content, history arguments or environment dump; only counts, timestamps and auth booleans are stored.
16. the per-signal evidence is reachable with `?` and through `sheep doctor --json`; the payload matches the stored `engine.detection` summary.
17. the chosen engine persists in flock config, is used by Bento after restart and is shown by `sheep doctor`; changing `bento.engine` requires a human confirmation and starts a new session.
18. detection is read-only: no engine config is modified and no login flow is started without an explicit human action.
19. when the human overrides the recommendation, the config stores the human choice and `source=human`, and later `doctor` runs do not silently switch it back.

### Bento: broad view and editing

20. Bento reads every team, workspace, channel, sheep, run, trace and share in each **bound** workspace; an unbound workspace produces an explicit `Deny` and is visible as unbound, never as empty.
21. editing sheep instructions or narrowing a fence executes without a gate, records a diff, a previous-value hash and a one-step undo, and appears in the activity tab.
22. widening a fence or switching to `act` opens a p2 gate with the exact diff and risk scope; Bento never executes it.
23. creating a team, channel, workspace, pasture or sheep always opens a p1 card with payload; creating or widening a share and migrating a sheep always open a p2 card; no object appears without `approved_by` in the audit.
24. approving a gate from the capataz fails because the tool does not exist (e2e tries and receives an explicit error).
25. `purge`, `workspace.remove`, `pasture.remove`, `grant.add`, `share.create`, `share.edit` and `sheep.move` are never executed by the capataz process; the tool returns `pending_gate`.
26. a p2 action without the exact object name is refused; with another object's name it is also refused; `enter` alone and `y` do not approve.
27. escalating Bento itself fails: it cannot change its own fence, instructions, budget, template or isolation, nor create a grant for itself (e2e escalation test).
28. every mutation has `gate_id` when gated and 100% of e2e cases record `actor=capataz`, `approved_by=<human>` and `payload_hash`.
29. with `unknown` state, Bento claims no success and offers `inspect`; no `unknown` run counts as ready and authorizes no mutation.
30. every speech that claims completion cites a `run_id`; a run without artifact produces no success sentence.
31. a denied proposal with a reason appears in the thread within **1 turn**; Bento does not repeat the identical proposal and stops after 2 re-proposals.
32. broad edits to shared sheep are refused from the target workspace and allowed only from the owner workspace, with an audit entry naming the owner workspace.

### teams, workspaces, sheep and sharing

33. two sheep with the same normalized name in the same owner workspace are refused; the same name in different workspaces is accepted.
34. a bare name that is ambiguous in context is never guessed: Bento asks for `@<workspace>/<name>` and shows the candidates.
35. share creation and widening require typed human confirmation (p2); Bento never accepts or executes a share. `read` exposes only entitled state/outputs, `collaborate` allows assigning tasks; both expose the same `sheep_id` and exactly one record exists.
36. a shared sheep's guest runs use the target workspace pasture, fence and budget; the owner filesystem is not mounted, and changing the owner fence does not change guest runs.
37. a shared sheep shows `shared from <workspace>` and cannot be renamed, re-fenced, edited, moved, archived or deleted from the target (e2e on every action).
38. unsharing is immediate: tokens are invalidated, pending guest operations are cancelled or reconciled, and the target loses visibility; owner history and artifacts remain.
39. share limits hold: 3 out per sheep, 3 in per workspace, depth 1; a fourth request is refused with the limit named and no partial row.
40. migrating a sheep between owner workspaces keeps the same id, stops active runs first, checks name collision and re-evaluates the fence; the card shows both workspaces and requires p2.
41. a channel non-participant can neither read nor write; team membership only routes visibility and notifications and grants no capability; `#flock` cannot be archived.
42. removing a pasture or workspace deletes no file (checksum before/after); workspace removal is blocked while shared sheep or active runs exist; archiving a team requires its members and shares to move first.
43. MVP limits are enforced and explained in the refusal: 3 teams per workspace, 4 workspaces per flock, 4 pastures per workspace, 8 active sheep per workspace (excluding the capataz), 5 active channels per workspace, 5 routines, 3 open proposals, 3 shares per sheep/workspace.
44. there is no implicit context between workspaces or channels; a shared sheep sees only channels explicitly bound to it in the workspace where the guest binding exists.

### surface and lowercase

45. the TUI works at 80x24 with `NO_COLOR` and without ornamental unicode; the crown degrades to `^`, states stay textual, nothing wraps incorrectly.
46. resize preserves selection, composer focus and scroll position; `esc`, error and panic restore cursor and terminal.
47. **every UI string renders lowercase**; a snapshot or lint test fails on an uppercase character in a label, title, button, state, system message, bot, user, channel, team or workspace name.
48. the default name is `bento`; typing `Bento` saves and displays `bento`; two names that collide after normalization are refused.
49. onboarding, card, gate, message and command examples use lowercase (`bento:`, `[a] create`, `sheep send "..."`).
50. internal identifiers (`capataz`, `steward`, `bot_id`, `run_id`, ULIDs) and opaque values are not normalized.
51. snapshot tests cover: onboarding arrival with and without motion, welcome, authenticated-only CLI list, blocked list, brain screen with four rows and with `fallback none`, activation, team chat first question, suggestion card, adjusted suggestion, per-sheep brain and channel questions, bots-talking question, p1 gate, p2 gate, workspace with shared sheep, empty workspace and a workspace at the sheep limit.

## 13. out of MVP

- a second capataz, capataz per workspace or "sub-capataz";
- capataz with a shell, raw `hc` or the ability to install external templates;
- a routine that wakes the capataz, or a capataz as routine orchestrator;
- external channels (Slack, Telegram, Discord), DMs, mentions, reactions and message editing;
- cross-workspace channels and transitive shares;
- voice, graphical avatar, web and mobile;
- marketplace, community templates and template signing;
- long-term memory for the capataz beyond facts approved in `#flock`;
- multi-tenant, role-based RBAC and more than one human approver;
- scripted engine detection through shell history arguments, prompt content or telemetry;
- forking or duplicating a sheep through sharing.

## 14. decisions

| # | question | recommendation | status |
|---|---|---|---|
| 1 | role name | `capataz` | defined by the owner |
| 2 | default name | `bento`, lowercase and changeable | defined by the owner |
| 3 | visible text and names | all lowercase; internal ids intact | defined by the owner |
| 4 | user-visible container | `workspace` is the tenancy boundary; `pasture` is a path inside it; no duplicate entity | defined by the owner |
| 5 | teams in the MVP | yes, workspace-scoped, max 3 per workspace, `home` by default | proposal |
| 6 | channel in the MVP | yes, workspace-scoped, with the scope of section 6.2 | proposal |
| 7 | capataz may execute `purge` | no; only open the p2 gate | proposal |
| 8 | capataz tab or drawer | tab 1 + stripe in the flock tab | proposal |
| 9 | 7-day quarantine on purge | confirm; alternative is direct deletion with p2 | proposal |
| 10 | unlocking broad mutations | only after the f3 security/test gate | proposal |
| 11 | onboarding surface | a dedicated first-run screen, distinct from the panel, with Bento arriving and saying `let's configure sheeps` | defined by the owner |
| 12 | brain CLI choice | list only authenticated code CLIs and ask `which cli do you use most? it will be my brain` | defined by the owner |
| 13 | models | three tiers, `simple` / `medium` / `complex`, plus one authenticated fallback CLI that can serve the tiers; all accepted with `enter` | defined by the owner |
| 14 | post-activation setup | Bento suggests workspace name, channels and sheep, the human adjusts, then per-sheep brain, channel and bots-talking | defined by the owner |
| 15 | bots talking to each other | off by default; when on, only inside shared channels, at most 2 hops, never in `#flock` | proposal |
| 16 | sheep uniqueness and sharing | one record per owner workspace; guest binding without copy; guest run uses target context | defined by the owner |
| 17 | scope of Bento's editing | broad across every bound workspace; destructive and privilege-expanding actions stay human | defined by the owner |
| 18 | detection signals | local metadata only, no network, no prompt or history content | proposal |
| 19 | default setup depth | 5 questions plus 1 adjustment loop, all skippable, `scout` and `reviewer` first in a Git repo | proposal |
