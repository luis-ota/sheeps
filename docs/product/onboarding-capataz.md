# Onboarding and the foreman

**Status:** proposal for decision; no implementation.
**Date:** 2026-11-25.
**Scope:** first run of Sheeps and the `capataz` sheep. Defines journeys, defaults, states and acceptance criteria, not schema or code.
**Basis:** [MVP](mvp.md), [TUI direction](tui-direction.md), [target architecture](../architecture/target.md), [capataz architecture](../architecture/capataz.md).

## 0. summary

- The `capataz` (foreman) **is not a new entity type**. It is a normal sheep created from the official `capataz` template with three differences: a fixed slot in the TUI, administration tools and its own conversation.
- Onboarding **detects the engine CLI the human uses most** and configures Bento with it. Detection is local, evidence-based and confirmed in one keystroke.
- After creation, **Bento talks to the human** to set up teams, channels, workspaces and the first sheep. Setup is a conversation with defaults, not a wizard.
- **Every sheep is unique per workspace** (one record, one home workspace, one id) and **can be shared** into other workspaces without duplication.
- Bento is the owner's **right hand: broad view and broad editing** across the whole flock. Breadth is reach, not unlimited authority: destructive and privilege-expanding actions still require a human.
- It **executes** low-risk actions and **proposes** the rest. It never approves a gate, never widens its own fence, never deletes data by itself.
- Every mutation it starts is either **free and traced** or **gated** with author `capataz` and a human approver. There is no third path.
- Onboarding: one command, at most three questions before Bento speaks, first artifact within 5 minutes, no account, browser or API key.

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
| accessory | crown | already mapped as "lead sheep, coordination role" in [tui-direction](tui-direction.md#7-acessorios-de-referencia) |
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
├── bento (capataz, fixed, flock-wide)
└── teams
    ├── channels (#flock is built in, others belong to one team)
    └── workspaces
        ├── sheep (one home workspace each)
        └── sheep shares (same sheep, visible elsewhere)
```

| object | definition | notes |
|---|---|---|
| flock | the whole installation and its config | `flock_id`; single human in the MVP |
| team | named group with purpose, default workspace access and channel set | organization + access scope, not a chat room |
| channel | named thread with participants, purpose and one team | `#flock` always exists and cannot be archived |
| workspace | name + resolved path + machine + expected branch (optional) + default fence + notes | this is the user-visible container; schema and logs keep the internal name `pasture` |
| sheep | persistent agent: terminal + role + fence + home workspace | unique per workspace; shareable, never copied by sharing; the capataz is flock-wide and has no home workspace |
| share | membership row granting another workspace visibility or collaboration on an existing sheep | no fork, no duplicate record |
| run | one execution with terminal state and artifacts | the only proof of work |
| fence | permission profile (`read`, `write`, `act`) | applied per run, from the home workspace |
| gate | human approval request bound to an exact payload | never approved by Bento |

There is no second "workspace" entity hidden behind the scenes. The architecture's `pasture` **is** this workspace; the user-facing name changes, the storage key does not.

## 2. what Bento is and is not

**is:**

1. a sheep with its own terminal, engine chosen at onboarding and durable conversation;
2. the conversational interface of the control plane: receives natural-language requests and turns them into Sheeps commands;
3. the only agent with administration tools (`sheep_ctl.*`), all mapped 1:1 to CLI commands;
4. **the broad reader**: flock state, teams, workspaces, channels, sheep, results, traces, gates, routines, shares and costs;
5. **the broad editor**: sheep instructions, fence narrowing, teams, channels, workspaces, shares, routines and template drafts, always with a diff and an audit record;
6. the author of proposals: creation, editing and destructive cards that the human approves;
7. the default recipient: `sheep send "..."` with no target goes to it; `c` in the TUI opens its composer.

**is not:**

1. **an approver** — there is no `gate.approve` in its toolset; it approves neither its own gates nor anyone else's;
2. **a shell** — it does not receive raw `hc`, does not run `sh`, does not edit repositories; own fence: `read` over registered workspaces + an empty scratch directory;
3. **a second user** — no separate system identity, own secret or connector credential;
4. **a scheduler** — it does not create a routine that calls the capataz, to avoid orchestration recursion in the MVP;
5. **team chat** — its conversation is a work thread; no `@all`, reactions or parallel threads;
6. **the source of truth** — if it says "done", the `run`, artifact and trace decide, not the sentence;
7. **a superuser** — broad editing covers configuration, not the security envelope: it cannot change its own fence, budget, template or isolation, create grants for itself, or approve a gate.

Consequence: the capataz reuses 100% of the normal sheep path (registry, run, fence, trace, gate). The MVP adds a template, a toolset, a UI slot and a system prompt.

## 3. first run

### 3.1 entry

| command | behavior |
|---|---|
| `sheep` with no arguments and no flock | opens the TUI and enters onboarding |
| `sheep` with no arguments and a flock | opens the TUI on the `capataz` tab |
| `sheep init` | same steps without the TUI, in prompt mode (CI, script, SSH without a mouse) |
| `sheep init --no-capataz` | creates the flock without a capataz; `sheep capataz create` later |
| `sheep init --no-input` | accepts every default; exits `3` if a gate is pending |
| `sheep init --engine <id>` | skips detection and uses the given engine |
| `sheep init --workspace <path>` | skips the workspace question; path must resolve |
| `sheep init --json` | one JSON line per step + final object; no color |

None of these asks for an API key, opens a browser or creates an account.

### 3.2 steps (at most three questions)

1. **silent doctor** — detects `hc` and version, Git, installed and authenticated engines, available isolation (container, devcontainer, VM or Unix user) and whether the current directory is a repo.
2. **engine** — detects the most-used engine, preselects it with evidence and asks for confirmation. `enter` accepts; `c` opens the full list.
3. **workspace** — default: current directory; shows the resolved path and Git state. Existing workspace paths are refused instead of silently reused.
4. **Bento name** — default `bento`; `enter` accepts; the value is normalized to lowercase.
5. **creation** — creates the workspace, the `home` team, the `#flock` channel, the `capataz` sheep (template `capataz`, fence `read`), opens the conversation and generates the first message.

Only steps 2, 3 and 4 are questions. Every one is answered by `enter`; none is a multi-field form.

Time cap for creation through the first message: **p50 <= 60 s** and **p95 <= 5 min**, including an engine login performed by the human. The first artifact has its own cap in section 12.

### 3.3 engine detection (most-used CLI)

The default engine is inferred from evidence, never from a vendor preference.

**candidates:** supported engine CLIs that are on `PATH` and pass a version probe. An engine that is present but unauthenticated stays visible as `needs login` and cannot be recommended.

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
- the result line is literal and short: `engine  opencode (authenticated · 78% of sessions in 30d · high confidence)`;
- `?` shows the per-signal evidence; `sheep doctor --json` exposes the same object;
- `--engine` and `SHEEPS_ENGINE` skip or override detection and record `source=flag|env|human`.

After confirmation, onboarding writes `engine.default` and `bento.engine` with the same value, plus a detection summary (chosen id, score, confidence, margin, signal counts, source, timestamp). Changing Bento's engine later is a human action and starts a new session.

### 3.4 what onboarding writes

| key | value | editable later |
|---|---|---|
| `flock_id` | ULID | no |
| `engine.default` | chosen engine id | yes, human |
| `bento.engine` | same as default at creation | yes, human |
| `engine.detection` | score, confidence, margin, per-signal counts, source, timestamp | regenerated by `doctor` |
| `workspace.name` / `path` / `machine` | normalized name and resolved path | rename yes; path change creates a new workspace |
| `team.default` | `home` | rename yes; archive no while non-empty |
| `channel.default` | `#flock` | no |
| `bento.display_name` | `bento` | yes |

The config is local, human-readable and contains no credentials. Engine auth stays in the engine's own store.

### 3.5 first message (literal reference text)

```text
bento · capataz
laptop · workspace sheeps · opencode · hc 0.1.22

found:
  engine      opencode (authenticated · 78% of recent sessions · high)
  runtime     hc 0.1.22
  workspace   ~/dev/sheeps   git: main, 3 files changed
  isolation   none - trusted local session
  flock       empty

start with:
  [1] set up team, workspace, channel and first sheep   (~2 min, nothing runs yet)
  [2] review the current diff with a read-only `reviewer`   (~2 min, no risk)
  [3] explain what i do and what i don't do

type 1, 2, 3 or describe what you need.
```

Rules:

- at most **12 content lines** at 80x24 (header, blank lines and final prompt excluded);
- only states what the doctor verified; an unknown field appears as `unknown`, never omitted;
- at most **3 suggestions**, each with cost and risk on one line;
- action 1 is always the lowest-risk available action;
- without a diff: `[1] map the repository`, `[2] run the existing checks`, `[3] explain`;
- choosing 2 or 3 leaves setup `pending`; it resumes on the next turn or via `sheep`.

### 3.6 guided setup by conversation

After creation, Bento sets up the working structure by talking, one question at a time. This is not a wizard and does not count toward the three onboarding questions.

| # | question (literal, lowercase) | default | skip | effect |
|---|---|---|---|---|
| q1 | `what are you building here? one line is enough.` | empty | `enter` | team purpose + workspace notes |
| q2 | `name the team? [enter] home` | `home` | `enter` | creates/renames the default team |
| q3 | `add another workspace? type a path, or [enter] to skip` | skip | `enter` | creates a workspace p1 card; name from the directory |
| q4 | `create a work channel for this workspace? [enter] #sheeps` | yes | `n` | creates `#<workspace-slug>` in the team |
| q5 | `which sheep should start? [1] reviewer [2] reviewer + fixer [3] none` | preset | `s` | opens p1 cards, one at a time |

Preset rules for q5:

- Git repo with changes: `reviewer` (read) recommended; `fixer` (write) offered second;
- Git repo without changes: `reviewer` then `repo-scout`;
- non-Git directory: `repo-scout` (read) only;
- shared sheep appear as options in q5; collaboration is never preselected.

Conversation rules:

- one question per message; `enter` always accepts the default; `s` skips the question; `esc` once defers the whole setup (`setup_pending`), twice exits onboarding with the resume point saved;
- no sheep, team, channel, workspace or share is created without a p1 card showing name, scope, fence and cost;
- at most five questions; after that Bento stops asking and summarizes what exists, what is pending and the next best action;
- if the human answers with a request instead ("review this"), Bento does it and returns to setup only when relevant;
- setup never blocks conversation: `#flock` and the workspace already exist before q1.

Defaults by situation:

| situation | team | extra workspace | channel | sheep |
|---|---|---|---|---|
| dirty Git repo | `home` | none | `#<workspace>` | `reviewer` (read) |
| clean Git repo | `home` | none | `#<workspace>` | `reviewer`, `repo-scout` optional |
| non-Git directory | `home` | none | none | `repo-scout` |
| existing flock, new workspace | `home` | none | `#<workspace>` | none until asked |

### 3.7 states

| state | meaning | UI | allowed next |
|---|---|---|---|
| `detecting` | doctor/detection running | one status line | `ready` / `blocked` / `waiting_input` / `degraded` |
| `blocked` | `hc` or an engine is missing | persistent `! 1 problem · bento explains` | install, then `sheep doctor` |
| `waiting_input` | engine installed but not logged in | run `waiting_input`, no retry | human finishes login, then `resume` |
| `degraded` | works with reduced capability (no Git, no isolation, no write) | one persistent warning line | continue; capability limits shown |
| `ready` | flock, workspace and Bento exist; setup not started | first message | `setup_pending` / `setup_done` |
| `setup_pending` | human deferred guided setup | one-line reminder in Bento thread | resume at the same question |
| `setup_done` | at least team and workspace confirmed | compact summary | normal operation |
| `interrupted` | process ended mid-step | resume line with step number | `sheep` continues from there |

`degraded` and `blocked` appear as a persistent line at the top of the TUI: `! 1 problem · bento explains`; `enter` opens the explanation. Gate states such as `expired` and `superseded` belong to section 9, not to onboarding.

### 3.8 fallbacks

| situation | what onboarding does | state |
|---|---|---|
| `hc` missing | one line with the install command and `sheep doctor`; does not install by itself | `blocked` |
| `hc` present, socket unreachable | shows the exact `hc` error and socket path | `blocked` |
| no engine installed | lists supported engines with install commands; does not choose for the human | `blocked` |
| engine installed, no login | `attach` to the terminal with the provider instruction; run stays `waiting_input`, no retry | `waiting_input` |
| directory without Git | allows workspace creation; `read` works, `write` disabled with a warning | `degraded` |
| no isolation | creates normally and labels `trusted local session` | `degraded` |
| write denied in the workspace | keeps `read`, warns that `write`/`act` will need another directory | `degraded` |
| engine detection timeout | manual list, evidence line says `detection timed out` | `degraded` |
| reboot mid-step | says what was restored, what needs `resume` and what failed | `interrupted` |

### 3.9 exit

Onboarding ends when the flock exists, Bento has answered and the human chose an action; or when the human presses `esc` twice. In that case the state is saved and `sheep` resumes from the same point. There is no tour, welcome screen, checklist or what's-new modal.

## 4. dialogue and conversation

- one durable thread per capataz (fixed `thread_id`), with history and resume after reconnection;
- **one turn at a time**; while Bento works, `enter` shows the `send` / `steer` / `queue` selector (pattern from [TUI direction](tui-direction.md#5-inventario-de-interacoes));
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
| 2 | read detail, logs, results, traces and costs across the flock | `sheep.show/logs/result`, `audit.read` | f | - | n/a |
| 3 | list gates, routines, templates, channels and shares | `*.list` | f | - | n/a |
| 4 | create a sheep from an official template in any workspace | `sheep.create` | p1 | name, role, workspace, fence, required outputs, estimated cost | yes (archive) |
| 5 | send a task to an existing sheep | `sheep.send` | f | - (records text and target) | yes (cancel) |
| 6 | route a task that needs action outside the target's fence | `sheep.send` | p1 | "the current fence blocks x; open a gate for the sheep?" | yes |
| 7 | edit another sheep's instructions, notes or role text | `sheep.edit` | f | full diff, one-step undo | yes |
| 8 | narrow another sheep's fence | `sheep.edit` | f | before/after | yes |
| 9 | widen **another** sheep's fence or switch it to `act` | `sheep.edit` (opens gate) | p2 | exact fence diff, risk scope, target workspace | yes (revoke) |
| 10 | archive a sheep | `sheep.archive` | p1 | what is preserved, how to reopen | yes |
| 11 | restore an archived sheep | `sheep.restore` | f | - | yes |
| 12 | purge a sheep permanently | `sheep.purge` (opens gate) | p2 | name, last 3 runs, artifacts to delete, total on disk | no |
| 13 | move a sheep to another workspace | `sheep.move` | p1 | before/after workspace, active runs that will stop, fence re-evaluation | yes |
| 14 | share a sheep into a workspace or team | `share.create` | p1 | sheep, target, mode (`read`/`collaborate`), risk, expiry | yes (revoke) |
| 15 | upgrade a share to `collaborate` | `share.edit` | p1 | who can send tasks and where runs execute | yes |
| 16 | downgrade or revoke a share | `share.edit` / `share.revoke` | f | - | yes |
| 17 | add a workspace | `workspace.add` | p1 | resolved path, repo, branch, writable, overlap with another workspace | yes (remove registry) |
| 18 | remove a workspace from the registry | `workspace.remove` (opens gate) | p2 | affected sheep, shares and routines; refuses with active runs | yes (re-add) |
| 19 | create a team | `team.create` | p1 | name, purpose, default access, workspaces and channels | yes (archive) |
| 20 | rename or edit a team | `team.edit` | p1 | diff before/after | yes |
| 21 | archive a team | `team.archive` | p1 | channels preserved, sheep/workspaces that must move first | yes |
| 22 | create a channel | `channel.create` | p1 | name, purpose, team, participants, workspace | yes (archive) |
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
3. `purge`, `workspace.remove` and `grant.add` **are never executed by the capataz**: the tool only creates the gate; execution belongs to the human in the TUI.
4. Every p1/p2 action records `actor=capataz`, `requested_in=<message_id>`, `gate_id`, `approved_by=<human>`, `approved_at` and `payload_hash`.
5. Denial accepts an optional reason; the reason returns as a `denial` message in the thread.
6. The capataz does not change its own template, fence, budget or routine, and does not create a grant for itself.
7. Mutation budget: at most **3 open proposals** at the same time; the fourth is refused until one is decided.
8. Every broad edit shows a diff and offers undo in the same card when reversible; the activity entry stores the previous value hash.
9. Broad editing does not cross the home-workspace boundary of a sheep: editing a shared sheep is done from its home workspace only, even by Bento.

## 6. teams, channels, workspaces, sheep, templates and routines

### 6.1 teams

A team is a named scope for people, channels and workspace access. It is not a chat room and does not own sheep.

- the `home` team exists from onboarding and cannot be archived while it holds channels or active workspaces;
- a team has one purpose, a member list (one human in the MVP) and a default workspace access mode;
- channels belong to exactly one team; workspaces may be granted to more than one team (`read` or `collaborate`);
- archiving a team preserves its channels and messages and requires an explicit destination for its active workspaces;
- MVP limit: **3 teams**.

### 6.2 channels

Channel = named thread with participants, purpose and one team. It is not team chat.

- `#flock` always exists (human + capataz), receives short system events and cannot be archived;
- work channels `#<slug>`, with 1 purpose, 1 team, 1 workspace and 2 to 5 participants;
- a sheep reads and writes only in a channel it participates in; no implicit context between channels or workspaces;
- a sheep posts only `result`, `state` and a directed question; no social conversation;
- MVP limit: **5 active channels**; no Slack, Telegram or Discord, no external guest, no DMs, no message editing or deletion.

### 6.3 workspaces

Workspace = name + resolved absolute path + machine + expected branch (optional) + default fence + notes. It replaces the user-visible name "pasture"; the storage key remains `pasture`.

- Bento refuses a path contained in another workspace unless the card states the overlap explicitly;
- removing a workspace **never deletes files**; it only removes the registry, and the UI says so on the first line of the card;
- renaming changes only the display name; changing the path creates a new workspace and does not move files;
- a workspace can be shared to a team with `read` or `collaborate` access; collaboration never changes where runs execute;
- MVP limit: **4 workspaces** and **8 active sheep** per flock, excluding the capataz.

### 6.4 sheep identity, uniqueness and sharing

**Uniqueness**

- every sheep **except the capataz** has exactly one record, one `sheep_id` and one **home workspace**;
- names are unique **per workspace** after lowercase normalization: two `reviewer` sheep may exist in different workspaces, never in the same one;
- a bare name resolves only inside the home workspace or when unique in the current context; otherwise the human must use `@<workspace>/<name>`, and Bento never guesses;
- moving a sheep changes its home workspace and re-evaluates its fence; it does not create a second record, and it is refused if the name is already taken in the target workspace;
- forking is out of the MVP; sharing never forks.

**Sharing**

- sharing creates a membership row for the existing sheep in a target workspace or team; state, runs and artifacts stay in the home workspace;
- modes:
  - `read`: the target sees state, results and trace summaries; cannot send tasks, edit or archive;
  - `collaborate`: the target can send tasks and see results in bound channels; runs still execute in the home workspace, machine and fence;
- a shared sheep is shown as `shared from <workspace>` and cannot be edited, moved or archived from the target;
- sharing an `act` sheep requires p1 and states the risk on the card; `read` is the default mode;
- the capataz cannot be shared or moved to another workspace;
- unsharing is immediate: new sends are refused, in-flight runs finish, and past artifacts stay with the home workspace;
- expiry is optional, in days, and defaults to none;
- MVP limits: **3 shares out per sheep**, **3 shared sheep in per workspace**, no re-sharing (depth 1);
- a shared sheep does not count as a new sheep against the workspace's active limit, but it does count against the share limits;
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
│  home      │ │ [a] create   [d] deny   [enter] details         │ │
│   mimosa ~ │ └─────────────────────────────────────────────────┘ │
│   pudim  ✓ │ ──────────────────────────────────────────────────  │
│  ops       │ > _                                                 │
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

### 8.1 first run and setup

```text
$ sheep
bento · capataz
laptop · workspace sheeps · opencode · hc 0.1.22

found:
  engine      opencode (authenticated · 78% of recent sessions · high)
  runtime     hc 0.1.22
  workspace   ~/dev/sheeps   git: main, 3 files changed
  isolation   none - trusted local session
  flock       empty

start with:
  [1] set up team, workspace, channel and first sheep   (~2 min, nothing runs yet)
  [2] review the current diff with a read-only `reviewer`   (~2 min, no risk)
  [3] explain what i do and what i don't do

> 1
bento: what are you building here? one line is enough.
> a terminal control plane for small agent flocks

bento: name the team? [enter] home
> enter

bento: add another workspace? type a path, or [enter] to skip
> enter

bento: create a work channel for this workspace? [enter] #sheeps
> enter

bento: which sheep should start? [1] reviewer  [2] reviewer + fixer  [3] none
> 1

bento: create `reviewer` in workspace sheeps? read · ~/dev/sheeps · ~2 min
       [a] create  [d] deny  [enter] details
> a

bento: setup done. team home · channel #sheeps · workspace sheeps · 1 sheep.
       want me to review the current diff now?
```

Criterion: detection cites evidence, three onboarding answers are `enter`-able, every creation is a p1 card, and no run starts before approval.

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
> share reviewer with the api workspace, read-only
bento: share `reviewer` (home: sheeps) with workspace api?
       same sheep, same id; api sees results, cannot send tasks.
       [a] share  [d] deny  [enter] details
> a
bento: shared. `reviewer` now shows `shared from sheeps` in api.
...
> in api, send reviewer the auth diff
bento: `reviewer` is read-only there and `collaborate` is off.
       open a p1 card to upgrade the share?
       [a] propose  [d] keep read-only
> a
bento: upgrade ready. runs still execute in sheeps, with the sheeps fence.
```

Criterion: one sheep record, one `sheep_id`; the target cannot edit or archive; runs use the home workspace fence; upgrade is a p1 card.

### 8.6 broad edit across the flock

```text
> every write sheep must run `bun test` before reporting
bento: 3 write sheep affected: fix-a (sheeps), fix-b (api), scout (ops, shared).
       change: insert "run bun test and cite the output" before "report".
       [a] apply to 3  [d] deny  [enter] per sheep
> a
bento: applied to 2 local sheep; `scout` lives in ops and was skipped.
       open a p1 card there?
       [a] open  [d] leave it
```

Criterion: fan-out above 3 is refused or split; shared sheep are never edited from another workspace; every edit has a diff and trace entry.

## 9. limits and destructive actions

| term | meaning | leaves the disk? |
|---|---|---|
| `stop` | interrupts the current run | no |
| `archive` | removes from the active flock, keeps everything | no |
| `purge` | removes an archived sheep and its associated artifacts | yes |
| `unregister` | removes a workspace from the registry | no (files intact) |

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
12. **purge with grace period** — after p2, data stays 7 days in quarantine (invisible in the flock) and can be restored; after that, it is deleted.
13. **damage limit per turn** — at most 3 open proposals, 1 `purge` and 1 `workspace.remove` per session.
14. **scope warning** — every `act` action card shows `trusted local session` or `sandbox`, never "safe".
15. **archive before remove** — archiving a team or removing a workspace requires moving or archiving its active sheep first; the card lists them.

## 10. minimal CLI

| command | use |
|---|---|
| `sheep` | opens the TUI; onboarding or Bento tab |
| `sheep init` | scriptable onboarding; `--engine`, `--workspace`, `--no-input`, `--json` |
| `sheep capataz` | opens the conversation (TUI or text mode) |
| `sheep capataz create` | creates the capataz in an existing flock |
| `sheep capataz rename "x"` | changes the display name; id stays `capataz` |
| `sheep capataz --json` | last n messages + open proposals as JSON |
| `sheep team create <name>` / `sheep team list` | team management |
| `sheep workspace add <path>` / `sheep workspace list` | workspace management |
| `sheep share <sheep> <workspace> --mode read\|collaborate` | shares without copying |
| `sheep unshare <sheep> <workspace>` | revokes a share |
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
| **f0 - onboarding + shadow** | detect engine, guide setup, read state, propose plans and reports; mutations limited to the setup p1 cards (team, channel, workspace, first sheep) | analyst capataz; validates intent, plan, detection, audit and UX |
| **f1 - lifecycle** | create sheep with `read`/`write` fences and official templates, pause, resume, send tasks and stop | operational "right hand" |
| **f2 - config, teams and sharing** | edit config, narrow fences, manage teams/channels/workspaces, share sheep, routines and budget by reference | full management, still no automatic a3 |
| **f3 - grants and a3** | propose grants, double confirmation, break-glass and transcript reading | trusted administration |

Mandatory gate between phases: green attack suite, **0 operations without audit** and human review of the tool catalogue.

**Broad mutations are unlocked only after security and tests.** This includes `purge`, `workspace.remove`, `grant.add`, creating a sheep with an `act` fence and any action affecting more than one sheep. Until the f3 gate, those capabilities are outside the toolset (or only open a p2 gate, with no execution by the capataz). No phase widens a fence for demo convenience.

## 12. acceptance criteria

### onboarding and engine detection

1. in a clean environment, `sheep` creates flock + workspace + capataz and reaches the first artifact with **p50 <= 5 min** and **p95 <= 10 min** (5 users, real task).
2. onboarding up to the first message completes in **<= 60 s** with no interaction beyond `enter` three times; guided setup is measured separately and stays within 5 questions.
3. `sheep init --json` produces valid JSON per step and a final object with `flock_id`, `capataz_id`, `workspace`, `engine`, `detection` (score, confidence, margin, source) and `state`; no ANSI output.
4. `sheep init --no-capataz` creates no capataz and the flock remains operable through the CLI.
5. `sheep init --no-input` accepts all defaults; if a p1 gate is required it exits `3` without creating anything unapproved.
6. missing `hc`, engine without login and directory without Git produce `blocked`/`waiting_input`/`degraded`, each with **one** corrective action and no automatic retry.
7. `esc` twice preserves the resume point; the next `sheep` continues from it, printing one line with the step number.
8. the guided setup asks at most **5** questions, one per message, each skippable with `s` and deferrable with `esc`; no question is a multi-field form.
9. guided setup creates only through p1 cards; declining a card leaves no partial object and no orphan channel or share.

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

20. Bento reads all teams, workspaces, channels, sheep, runs, traces, shares and costs; no scope is hidden from it (test enumerates every registered object).
21. editing sheep instructions or narrowing a fence executes without a gate, records a diff, a previous-value hash and a one-step undo, and appears in the activity tab.
22. widening a fence or switching to `act` opens a p2 gate with the exact diff and risk scope; Bento never executes it.
23. creating a team, channel, workspace, sheep or share always opens a p1 card with payload; no object appears without `approved_by` in the audit.
24. approving a gate from the capataz fails because the tool does not exist (e2e tries and receives an explicit error).
25. `purge`, `workspace.remove` and `grant.add` are never executed by the capataz process; the tool returns `pending_gate`.
26. a p2 action without the exact object name is refused; with another object's name it is also refused; `enter` alone and `y` do not approve.
27. escalating Bento itself fails: it cannot change its own fence, instructions, budget, template or isolation, nor create a grant for itself (e2e escalation test).
28. every mutation has `gate_id` when gated and 100% of e2e cases record `actor=capataz`, `approved_by=<human>` and `payload_hash`.
29. with `unknown` state, Bento claims no success and offers `inspect`; no `unknown` run counts as ready and authorizes no mutation.
30. every speech that claims completion cites a `run_id`; a run without artifact produces no success sentence.
31. a denied proposal with a reason appears in the thread within **1 turn**; Bento does not repeat the identical proposal and stops after 2 re-proposals.
32. broad edits to shared sheep are refused from the target workspace and allowed only from the home workspace, with an audit entry naming the home workspace.

### teams, workspaces, sheep and sharing

33. two sheep with the same normalized name in the same workspace are refused; the same name in different workspaces is accepted.
34. a bare name that is ambiguous in context is never guessed: Bento asks for `@<workspace>/<name>` and shows the candidates.
35. `read` sharing lets the target see state/results but not send tasks; `collaborate` lets it send; both expose the same `sheep_id` and exactly one record exists.
36. a shared sheep's runs use the home workspace path, machine and fence; changing the target workspace fence does not change any run.
37. a shared sheep shows `shared from <workspace>` and cannot be edited, moved or archived from the target (e2e on every action).
38. unsharing refuses new sends immediately, lets in-flight runs finish, and preserves history and artifacts in the home workspace.
39. share limits hold: 3 out per sheep, 3 in per workspace, depth 1; a fourth request is refused with the limit named and no partial row.
40. moving a sheep between workspaces keeps the same id, stops active runs first and re-evaluates the fence; the card shows before/after.
41. a channel non-participant can neither read nor write; team membership controls channel and workspace access; `#flock` cannot be archived.
42. removing a workspace deletes no file (checksum before/after) and is refused while a run is active; `archive` of a team with active sheep requires an explicit move plan.
43. MVP limits are enforced and explained in the refusal: 3 teams, 4 workspaces, 8 active sheep (excluding the capataz), 5 active channels, 5 routines, 3 open proposals, 3 shares per sheep/workspace.
44. there is no implicit context between workspaces or channels; a shared sheep sees only channels explicitly bound to it.

### surface and lowercase

45. the TUI works at 80x24 with `NO_COLOR` and without ornamental unicode; the crown degrades to `^`, states stay textual, nothing wraps incorrectly.
46. resize preserves selection, composer focus and scroll position; `esc`, error and panic restore cursor and terminal.
47. **every UI string renders lowercase**; a snapshot or lint test fails on an uppercase character in a label, title, button, state, system message, bot, user, channel, team or workspace name.
48. the default name is `bento`; typing `Bento` saves and displays `bento`; two names that collide after normalization are refused.
49. onboarding, card, gate, message and command examples use lowercase (`bento:`, `[a] create`, `sheep send "..."`).
50. internal identifiers (`capataz`, `steward`, `bot_id`, `run_id`, ULIDs) and opaque values are not normalized.
51. snapshot tests cover: engine detection with high/low confidence, first message, setup questions, proposal card, p1 gate, p2 gate, workspace with shared sheep, empty flock and a flock at the sheep limit.

## 13. out of MVP

- a second capataz, capataz per workspace or "sub-capataz";
- capataz with a shell, raw `hc` or the ability to install external templates;
- a routine that wakes the capataz, or a capataz as routine orchestrator;
- external channels (Slack, Telegram, Discord), DMs, mentions, reactions and message editing;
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
| 4 | user-visible container | `workspace`; schema keeps `pasture`; no duplicate entity | defined by the owner |
| 5 | teams in the MVP | yes, max 3, `home` by default | proposal |
| 6 | channel in the MVP | yes, with the scope of section 6.2 | proposal |
| 7 | capataz may execute `purge` | no; only open the p2 gate | proposal |
| 8 | capataz tab or drawer | tab 1 + stripe in the flock tab | proposal |
| 9 | 7-day quarantine on purge | confirm; alternative is direct deletion with p2 | proposal |
| 10 | unlocking broad mutations | only after the f3 security/test gate | proposal |
| 11 | onboarding engine choice | detect the most-used CLI with evidence; confirm in one key; override allowed | defined by the owner |
| 12 | post-onboarding setup | Bento converses to create teams, channels, workspaces and sheep | defined by the owner |
| 13 | sheep uniqueness and sharing | one record per home workspace; share read/collaborate without copy | defined by the owner |
| 14 | scope of Bento's editing | broad across the flock; destructive and privilege-expanding actions stay human | defined by the owner |
| 15 | detection signals | local metadata only, no network, no prompt or history content | proposal |
| 16 | default setup depth | 5 questions, all skippable, `reviewer` first in a Git repo | proposal |
