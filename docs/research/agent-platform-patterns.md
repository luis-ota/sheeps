# Agent platform patterns: Anomaly and Nous Research

**Status:** research note, not a decision.
**Date:** 2026-11-25.
**Scope:** public repositories of [`anomalyco`](https://github.com/anomalyco) (91 repos) and [`NousResearch`](https://github.com/NousResearch) (117 repos), read against the Sheeps control-plane model.
**Method:** documentary review of repository listings, READMEs, and published documentation. No repository was cloned, no code was executed, and no product was tested or security-audited.
**Basis:** [target architecture](../architecture/target.md), [automation server](../architecture/automation-server.md), [memory](../architecture/memory.md), [browser](../architecture/browser.md), [capataz](../architecture/capataz.md).
**Snapshot:** stars, forks, and archive state are from 2026-11-25 and are not a quality signal.

> Convention: **pastor** = human operator; **sheep** = persistent bot; **run** = one task with a start, end, and acceptance criteria; **workspace** = isolation and audit boundary; **pasture** = a path on a machine; **gate** = human approval.

---

## 1. Executive summary

1. **There is no direct Sheeps competitor to copy.** The useful material is split across projects: OpenCode owns agent, session, permissions, policies, and events; Hermes owns profiles, cron, delegation, memory, kanban, and hooks; Browse owns real browser control with human handoff; OpenShell owns declarative isolation; Harbor and NeMo Gym own evaluation.
2. **The combination worth building is layered policy + durable queue + approval bound to an exact payload + correlated audit.** Neither organization ships that together, local-first and terminal-first. That is the space Sheeps already targets.
3. **The most mature approval model is in Hermes:** `smart/manual/off` modes, a timeout that fails closed, a hardline blocklist that even YOLO cannot bypass, user `deny` rules above YOLO, context-specific modes for cron/one-shot/API, and observer hooks for the approval lifecycle. OpenCode complements it with ordered `allow/ask/deny` permissions and tightening-only policies.
4. **The most mature queue model is the Hermes kanban:** durable SQLite queue, explicit states, parent-to-child dependencies, atomic claim, reclaim/reap keyed by PID plus spawn fingerprint, heartbeat, idempotency key, comments as an inter-agent protocol, `scratch`/`worktree`/`dir` workspaces, failure limit, and a single dispatcher.
5. **The most mature scheduler is also Hermes:** an execution ledger with `claimed/running/completed/failed/unknown`, fire identity, admission recovery, catch-up, tick lock, workers in systemd scopes, deduplicated incidents with cooldown and ack, and a read-only `cron doctor`.
6. **Memory: Hermes got the mechanisms right, not the model.** A frozen snapshot in the system prompt to preserve prompt cache, a hard character budget, an error instead of silent compaction, batched writes, injection scanning, FTS5 over raw sessions, write approval, and pluggable providers. The Sheeps model (SQLite WAL + FTS5 as source of truth, Markdown as projection) is better suited to versioning and portability.
7. **Evaluation is the weakest axis in both organizations for flock-style work.** Harbor, OpenCode Bench, NeMo Gym, compression eval, and toolperf eval measure one agent on one task. There is no public benchmark for coordination, handoff, queueing, approval, budget, or team recovery.
8. **Security: every serious project repeats the same warning.** Prompt policy is not a boundary, tool permission is not a sandbox, and browser `readOnly`/`allowedOrigins` are guardrails. Sheeps should keep policy, approval, isolation, and execution as separate layers.

**Inference.** The differentiator is not a new agent loop. It is the **control plane around existing agents**: durable work, explicit identity, exact approvals, verifiable evidence, and cost that can be attributed.

---

## 2. Organization snapshot

| Metric | Anomaly | Nous Research |
|---|---:|---:|
| Public repos | 91 | 117 |
| Archived | 29 | 13 |
| Forks | 11 | 50 |
| Dominant language | TypeScript (45), Rust (15) | Python (54), TypeScript (7), Rust (7) |
| Center of gravity | OpenCode, TUI, browser/terminal control, agent-native apps, SST infrastructure | Hermes Agent, plugins, evaluation/RL, sandboxing, identity |
| Dominant license | MIT | MIT, with several Apache-2.0 forks |

**Observed.**

- **Anomaly is a product organization.** Its pattern is "small tool, CLI or MCP surface, agent-native, very detailed operational documentation." The READMEs explain limits and threats, not only features. That writing discipline is more useful to Sheeps than most of the code.
- **Nous Research is a research organization** with one large product monorepo (`hermes-agent`) and a plugin ecosystem. Its pattern is "one big core, everything else becomes a plugin." There is a lot of disposable experimentation and many forks; the durable value is in core contracts and in plugins that prove extensibility.

**Inference.** Read Anomaly for **interfaces and documented failure modes**; read Nous for **state machines and operational semantics**.

---

## 3. Relevant repositories

### 3.1 Anomaly — first-party

| Repo | Stars | License | State | Why it matters for Sheeps |
|---|---:|---|---|---|
| [`opencode`](https://github.com/anomalyco/opencode) | 229,129 | MIT | active | Agent, sessions, permissions, policies, events, API, subagents, skills, plugins. Primary agent-runtime reference. |
| [`browse`](https://github.com/anomalyco/browse) | 1,091 | MIT | active | Real browser through MCP plus a Chromium extension, local relay, human handoff, pairing, CDP guardrails. |
| [`terminal-control`](https://github.com/anomalyco/terminal-control) | 445 | MIT | active | Observe and control real TUIs, screenshots, recording, MCP. Basis for visual proof and TUI regression. |
| [`opencode-console-cli`](https://github.com/anomalyco/opencode-console-cli) | 7 | MIT | active | Connects Claude Code, Codex, Pi, DeepSeek Harness, Hermes, and OpenClaw to one workspace with policies, MCP, skills, and usage. Pattern for policy over heterogeneous agents. |
| [`psychoscript`](https://github.com/anomalyco/psychoscript) | 12 | MIT | active | Confined JavaScript with no FS, network, process, or timers; host functions, suspend/resume, abort. Model for executing model-generated code. |
| [`opencode-pty`](https://github.com/anomalyco/opencode-pty) | 10 | MIT | moved into monorepo | PTY daemon with a single owner, 120 s handoff ticket, local auth, observers. Terminal lease pattern. |
| [`opencode-plugin-lane`](https://github.com/anomalyco/opencode-plugin-lane) | 16 | MIT | active | Copy-on-write worktree strategy as a plugin; lifecycle, list, remove, cancel, `forceRequired`. |
| [`effect-http-recorder`](https://github.com/anomalyco/effect-http-recorder) | 72 | MIT | archived | Deterministic HTTP/WebSocket cassettes; record once, replay in CI, fail when a cassette is missing. |
| [`opencode-drive`](https://github.com/anomalyco/opencode-drive) | 46 | MIT | active | Isolated OpenCode instances, simulated LLMs, deterministic catalogue of UI flows. |
| [`opencode-bench`](https://github.com/anomalyco/opencode-bench) | 90 | none | archived | 3 judges, 5 weighted dimensions, variance penalty, 3 isolated episodes. |
| [`harbor`](https://github.com/anomalyco/harbor) | 2 | Apache-2.0 | fork | Fork of the Terminal-Bench harness. Docker/cloud evaluation. |
| [`strobe`](https://github.com/anomalyco/strobe) | 174 | MIT | active | Performance verdict from alternating pairs and confidence intervals; refuses indefensible numbers. |
| [`models.dev`](https://github.com/anomalyco/models.dev) | 7,753 | MIT | active | Open model, price, and capability database with an API. Input for normalized cost. |
| [`deadbolt`](https://github.com/anomalyco/deadbolt) | 404 | none | alpha | P2P vault with `deadbolt://` capability references, per-command secret injection, output masking, activity log. |
| [`grim`](https://github.com/anomalyco/grim) | 130 | none | active | Collaborative Markdown notes in Git, agent over HTTP/MCP, per-version history. |
| [`phonecall`](https://github.com/anomalyco/phonecall) | 13 | MIT | active | Voice call with a pause for human decision (`input_request`/`running`/`done`) and final transcript. |
| [`jobmail`](https://github.com/anomalyco/jobmail) | 17 | none | active | Email to Git as immutable records; the commit is the audit unit. |
| [`nightmail`](https://github.com/anomalyco/nightmail) | 56 | MIT | active | Self-hosted email with one API for dashboard/SDK/MCP; CI/deploy with OIDC and environments. |
| [`isocast`](https://github.com/anomalyco/isocast) | 213 | Apache-2.0 | active | Recorder with CLI and MCP; shows native app control through MCP. |

Forks and archived repos that should not be treated as first-party patterns: `computer-use` (fork of `iFurySt/open-codex-computer-use`), `ghostty-web` (fork), `haunt`, `opencode-sdk-go`, `opencode-beta`.

### 3.2 Nous Research — first-party

| Repo | Stars | License | State | Why it matters for Sheeps |
|---|---:|---|---|---|
| [`hermes-agent`](https://github.com/NousResearch/hermes-agent) | 266,046 | MIT | active | Full agent: profiles, gateway, cron, delegation, kanban, memory, skills, MCP, approvals, hooks, sandboxes. Primary product reference. |
| [`hermes-agent-self-evolution`](https://github.com/NousResearch/hermes-agent-self-evolution) | 5,777 | none | active | DSPy + GEPA to evolve skills, prompts, and code behind gates and a human PR. |
| [`hermes-paperclip-adapter`](https://github.com/NousResearch/hermes-paperclip-adapter) | 2,073 | MIT | active | Hermes as a managed employee: heartbeat, comment-driven wake, session codec, checkpoints. |
| [`autonovel`](https://github.com/NousResearch/autonovel) | 1,703 | none | active | Long autonomous pipeline with phases, score, retry, plateau, reviewer panel. |
| [`autoreason`](https://github.com/NousResearch/autoreason) | 612 | none | active | Incumbent A, adversarial revision B, AB synthesis, fresh judges, Borda; "do not change" is an option. |
| [`hermes-official-plugins`](https://github.com/NousResearch/hermes-official-plugins) | 813 | MIT | active | First-party plugin catalogue pinned to a reviewed commit, with official/community tiers. |
| [`hermes-example-plugins`](https://github.com/NousResearch/hermes-example-plugins) | 49 | MIT | active | Minimal examples of each plugin surface (tool, LLM, hook, dashboard). |
| [`hermes-compression-eval`](https://github.com/NousResearch/hermes-compression-eval) | 26 | none | active | Probe-based context-compression evaluation, 6 dimensions, baseline comparison. |
| [`hermes-toolperf-evals`](https://github.com/NousResearch/hermes-toolperf-evals) | 12 | none | active | A/B of tool ergonomics with error cases, 2 models x 3 reps, ATOF traces. |
| [`hermes-plugin-sprites`](https://github.com/NousResearch/hermes-plugin-sprites) | 20 | none | active | Persistent cloud sandbox backend; fail-closed profile isolation, marker-based kill, token stripping. |
| [`hermes-foundry`](https://github.com/NousResearch/hermes-foundry) | 6 | MIT | active | Own Entra identity, fail-closed write/outbound policy, HMAC-signed approval audit. |
| [`hermes-collective-wisdom`](https://github.com/NousResearch/hermes-collective-wisdom) | 14 | MIT | active | Skill sharing with exact review, pinned version, no automatic setup execution. |
| [`Hermes-Bot-Mode`](https://github.com/NousResearch/Hermes-Bot-Mode) | 674 | MIT | archived (absorbed) | Named bot roster, groups, capped group chats, routines, bot-to-bot. Closest existing pattern to a flock. |
| [`nomos`](https://github.com/NousResearch/nomos) | 204 | MIT | active | Reasoning harness with priority plus round-robin, multiple submissions, consolidation, pairwise tournament. |
| [`nousflash-agents`](https://github.com/NousResearch/nousflash-agents) | 107 | none | stopped | Continuous pipeline with DB, engines, and simulated activity; low reuse. |
| [`Hermes-Function-Calling`](https://github.com/NousResearch/Hermes-Function-Calling) | 1,506 | MIT | stopped | Hermes function-calling and JSON-mode format; historical schema reference. |
| [`pokemon-agent`](https://github.com/NousResearch/pokemon-agent) | 199 | MIT | active | Headless emulator plus REST/WebSocket and dashboard; good example of an environment with ground truth. |
| [`hermes-plugin-honcho`](https://github.com/NousResearch/hermes-plugin-honcho) | 10 | MIT | handoff | Cross-session memory injected in the user message to preserve cache; two layers and cadences. |
| [`hermes-plugin-mem0`](https://github.com/NousResearch/hermes-plugin-mem0) | 3 | MIT | handoff | Server-side fact extraction, hybrid search, deduplication, optional rerank. |
| [`hermes-plugin-supermemory`](https://github.com/NousResearch/hermes-plugin-supermemory) | 9 | MIT | handoff | Semantic memory with profile, auto-recall/auto-capture, 4 h capture window. |
| [`hermes-plugin-openviking`](https://github.com/NousResearch/hermes-plugin-openviking) | 7 | MIT | handoff | Memory with automatic extraction, tiered retrieval, filesystem. |

Also relevant, though archived: [`atropos`](https://github.com/NousResearch/atropos), an RL environment framework with a trajectory API. It is history, not a dependency.

### 3.3 Forks and external references

| Repo | Origin | Use in this note |
|---|---|---|
| [`OpenShell`](https://github.com/NousResearch/OpenShell) | NVIDIA | Declarative sandbox policy over filesystem, network, process, and inference. Isolation reference. |
| [`agent-governance-toolkit`](https://github.com/NousResearch/agent-governance-toolkit) | Microsoft | Deterministic action governance, OWASP Agentic Top 10, red team. Policy-runtime reference. |
| [`Gym`](https://github.com/NousResearch/Gym) | NVIDIA NeMo | Evaluation/training environments with dataset, harness, verifier, and state. |
| [`harbor-fork`](https://github.com/NousResearch/harbor-fork) | Harbor | Same Terminal-Bench harness. |
| [`local_generative_agents`](https://github.com/NousResearch/local_generative_agents) | Stanford Generative Agents | Agent simulation with local LLMs; historical. |

---

## 4. Repeated patterns

### 4.1 Identity and teams

**Observed.**

- In Hermes, **a bot is a profile**: config, memory, skills, credentials, and history live under `~/.hermes/profiles/<name>/`. Bot Mode is only a UI over that primitive; it does not create a second domain model.
- The Bot Mode roster has avatar, title, description, group, "active now", duplication with memory/skills, and per-bot routines.
- Group chats hold **2-6 bots**, up to **3 serial rounds per message**, **10 messages per turn**, `@name` to pull another bot in, and `@user` to escalate. Each bot keeps a persistent `Group: <name>` session.
- OpenCode agents are Markdown files with `mode: primary|subagent|all`, model, permissions, steps, and hidden. A subagent runs in a child session with fresh context; the parent receives a report when the child goes idle and after each round.
- The Hermes kanban uses **one named profile per task**: the worker is a persistent identity with its own memory, and a task may pass through several agents over its life (retry, review, follow-up).
- The Paperclip adapter treats the agent as an employee: heartbeat, wake on issue comment, session codec, optional checkpoints.

**Repeated pattern.** Agent identity is an **isolated profile** (config + memory + skills + credentials + history), not a row in a shared table. A team is a **roster plus conversations with caps plus durable task work**, not one chat with N bots.

**For Sheeps.** The sheep is already an identity. The missing explicit statement is that each sheep has its own **memory, credential, and history namespace**, and that sharing is an explicit action (guest binding, shared skill, message), never a consequence of sharing a pasture. The capataz should remain a normal sheep with a template and grants; Bot Mode validates that "UI over profile" is sufficient.

### 4.2 Delegation

**Observed.**

- A Hermes subagent starts with a **completely new conversation**. The parent must pass `goal` and `context`; the child does not see history, tool calls, or prior discussion. Project context (`.hermes.md` > `AGENTS.md` > `CLAUDE.md` > `.cursorrules`) is the exception, embedded in the system prompt.
- The child **inherits the parent's toolsets** but cannot gain capability the parent lacks. Blocked for subagents: `delegate_task` (leaf), `clarify`, `memory` write, `send_message`, `cronjob`.
- Limits: `max_iterations` default **250**; `max_spawn_depth` default **1** (flat); configurable concurrency; `oneshot_max_children` default **2**. Tree cost grows multiplicatively (3x3x3 = 27 leaves at depth 3).
- **There is no wall-clock timeout by default.** Stagnation is detected by progress: **450 s** idle between turns and **1200 s** inside one tool. A child that makes progress is never killed for being slow.
- Background child approvals still surface in the parent's origin chat; without a human channel (API/webhook), the command is **refused with "no approval channel"**, never left pending forever.
- Every delegation task has an **append-only transcript** at `cache/delegation/live/<id>/task-<n>.log`, with a manifest and 7-day retention.
- In OpenCode, `subagent` is a permission: the parent can deny all and allow only `reviewer`. The child uses its own permissions, not a subset of the parent's.

**Repeated pattern.** Good delegation is an **RPC with an explicit contract**. The parent passes everything; the child gains no power; depth, concurrency, iterations, and stagnation are bounded; the result is structured; the transcript is auditable.

**For Sheeps.** `delegate_task` should be first-party, with scoped recipient, mandatory `goal` + `context`, budget, allowed workspace, depth, deadline, inherited or stricter policy, and a return containing `status`, `summary`, artifacts, cost, and stop reason. Never hand unrestricted `hc` to the model.

### 4.3 Memory

**Observed.**

- Hermes uses two files: `MEMORY.md` (agent notes, **2,200 characters**) and `USER.md` (user profile, **1,375 characters**), injected into the system prompt as a **frozen snapshot at session start**. Changes during the session persist to disk but appear only on the next start, an explicit decision to preserve prefix cache.
- When memory fills, the tool **returns an error** with the number of characters to free and the current entries; the agent must resend a single batch that removes/shortens and adds. There is no silent compaction.
- Exact duplicates are rejected. Content is scanned for injection/exfiltration patterns and invisible Unicode before entering the system prompt.
- Sessions live in SQLite (`~/.hermes/state.db`) with **FTS5**; `session_search` returns real messages, no summarization, and supports forward/backward scroll.
- `memory.write_approval: true` turns every write into an approval: inline prompt in the CLI; staging with `/memory pending`, `/memory approve`, `/memory reject` in messaging/background. The gate covers the `memory` tool, not `write_file` or the terminal.
- Memory is **pluggable**: Honcho, Mem0, Supermemory, OpenViking, and Memory Wiki implement the same contract. Honcho injects context into the **user message** at call time, not the system prompt, to preserve caching; only a static header goes in the system prompt.
- Honcho uses two layers with independent cadences (base context and multi-pass dialectic supplement), both truncated by token budget.
- Compression evaluation measures **6 dimensions** — accuracy, context awareness, artifact trail, completeness, continuity, instruction following — with recall/artifact/continuation/decision probes. About 30 probe pairs per run; explicitly **not for CI**.

**Repeated pattern.** Good memory has a **hard budget**, a **stable snapshot for caching**, **lexical search over raw history**, **reviewable writes**, and a **pluggable provider**. Memory is not "everything the agent saw"; it is a curated slice with origin and lifecycle.

**For Sheeps.** [`../architecture/memory.md`](../architecture/memory.md) is already more advanced in model (SQLite as source of truth, Markdown as projection, per-run episode, no LLM deletion, tombstone/quarantine). The Hermes deltas worth adopting:

1. **Frozen core** with a usage header and an explicit error on overflow, instead of truncation.
2. **Volatile context outside the system prompt** (in the user message) to preserve cache; separate stable identity/policy from volatile memory.
3. **Injection and invisible-Unicode scanning** on write.
4. **Write approval** with staging and batch approval, especially for automatic post-run debriefs.
5. **FTS5 with explicit filters** as the default retrieval; vectors only after measured recall gains.
6. **Probe-based compression evaluation**, with a baseline and a comparable report.

### 4.4 Tools, MCP, and plugins

**Observed.**

- OpenCode treats tools as first-class policy subjects: `read`, `edit`, `glob`, `grep`, `shell`, `subagent`, `skill`, `question`, `webfetch`, `websearch`, `generate_image`, `external_directory`, `<server>_<tool>` for MCP, MCP resource tools, and `execute` (Code Mode).
- Rules are ordered; **the last match wins**; with no rule, the default is `ask`; operations touching multiple resources use **deny > ask > allow**.
- Approvals can be `once`, `always`, or `reject`. `always` saves a **project-scoped** pattern — shell saves a command prefix, webfetch saves the site, skill/subagent saves the ID.
- **Policies are separate from permissions**: binary (`allow`/`deny`), never prompt, only tighten, and take precedence (managed > system > Console > global > project). A policy can deny `shell:*`, `mcp.use`, `skill.use`, `plugin.use`, `provider.use`, `websearch.use`, `integration.connect/use`.
- The policy plugin and Console plugin cannot be disabled by configuration, so a repository cannot switch off organizational policy.
- Hermes has a **toolset system**, 40+ tools (the Paperclip adapter mentions 30+; counts vary by version), `tool_search`, a Tool Gateway, MCP with `trust: untrusted`, per-server `spend_limit`, elicitation, and reload that invalidates the schema cache.
- The Hermes plugin catalogue is **pinned to a reviewed commit**; updating moves the pin only after review; tiers are official/community. Install/update asks for approval of new capabilities.
- `hermes-plugin-sprites` shows a pluggable terminal backend without touching the core: it registers `terminal.backend: sprites` across dispatch, wizard, status/doctor, dashboard, approval policy, path handling, and secret stripping.

**Repeated pattern.** The tool contract must cover **server name + tool name + skill ID + plugin ID + provider ID**, not only shell commands. Permission and policy are different things. A policy plugin must not be disableable by the project. A pinned catalogue is supply chain, not convenience.

**For Sheeps.** The Connector Broker should expose a normalized capability table (`connector`, `tool`, `action`, `resource`) and the Policy Engine should evaluate before any call. The model should never see credentials or freely choose an MCP server. Sheeps needs a trust level per connector, a spend limit per connector, and explicit cache invalidation when the tool set changes.

### 4.5 Browser and terminal: handoff is a state

**Observed.**

- Browse is an MCP server plus a Chromium extension. The agent opens background tabs, reads snapshots with refs (`e12`), clicks, types, screenshots, captures network/console, and records video. Tabs are grouped and out of the way.
- **Tabs are the handle.** `navigate` without `tab` opens a new tab and returns its id; every other call receives that `tab`. The agent only uses tabs it opened or the user lent.
- Handoff: when it is the human's turn (login, 2FA, payment), the agent hands over the tab; the user clicks **Continue** or the toolbar button and the agent resumes. "Only a real click on the card or the toolbar button finishes a handoff, so a page can't fake it."
- Security: relay token at `~/.local/share/browse/relay-token` (0600), relay on `127.0.0.1`, cross-site requests and odd `Host` headers refused; one-time pairing code valid for 10 min, ECDH, per-browser key, 5 wrong codes void pending ones; only extensions with published IDs.
- CDP guardrails: clearing cookies/cache/site data, closing the browser, and changing site permissions are refused; closing a lent tab releases it rather than closing it; cookies/storage limited to the tab's own hosts; no internal pages, other extensions, or local files; no bringing a window forward by default.
- The README is honest: QuickJS `execute` is **sandbox, not a boundary**; `allowedOrigins` and `readOnly` are **guardrails, not a data boundary**; WebMCP comes from the page and is unverified.
- Terminal Control reads the visible screen of a PTY, waits for text, sends input/mouse, saves PNG/TXT/JSON/SVG/ANSI, records a timeline, and exports MP4. MCP exposes `list_sessions`, `get_screen`, `save_screen`, `send_input`, `send_mouse`, `interact`, `resize_session`, `stop_session`; `settleMs`/`deadlineMs` are opt-in.
- The OpenCode PTY daemon has **one owner connection**; losing the owner to the daemon requires a `prepare_handoff` ticket valid for **120 s**; only one successor consumes the ticket; observer connections do not take ownership; transport is locally authenticated by a token in a registry file.
- `opencode-drive` provides isolated instances, simulated LLMs, and a deterministic catalogue of UI flows; `effect-http-recorder` records/replays HTTP/WebSocket and **fails when a cassette is missing in CI**.

**Repeated pattern.** Browser and terminal control are a **lease with an explicit owner**. Handoff is a first-class state with real human confirmation. "Read-only" reduces harm; it does not contain. Visual evidence (screenshot, frame, video) is part of the output contract.

**For Sheeps.** Do not build a browser for the MVP. Integrate Browse and Terminal Control through MCP, and treat the Herdr terminal as a lease with owner, handoff, and observers. Distinguish `observe`, `attach` (input), `handoff` (human takes over), and `take back`. For TUIs, use Terminal Control for deterministic snapshots and visual regression. See [`../architecture/browser.md`](../architecture/browser.md).

### 4.6 Queues and schedulers

**Observed — Hermes cron.**

- The gateway runs the scheduler every **60 s**; each due job starts a **new agent session**, may receive skills, runs to completion, and delivers the result. A file lock at `~/.hermes/cron/.tick.lock` prevents overlapping ticks.
- **Cron cannot create cron.** Cron-management tools are disabled inside cron runs to prevent scheduling loops.
- Every attempt is recorded in `executions.db` **before** dispatch, with states `claimed`, `running`, and an immutable terminal `completed`/`failed`/`unknown`. After restart, an abandoned attempt becomes `unknown` only when PID plus start fingerprint prove the owner died, or when a live owner is silent beyond a derived bound (`max(3 x timeout, script timeout, 2 h)`). `unknown` is an audit record and is **never re-executed automatically**.
- The **fire identity** is retained until output and durable delivery handoff. If an old `jobs.json` re-arms an occurrence the ledger records as done, the replay is ignored. This is **not an exactly-once guarantee** for external effects.
- If the cron store is not writable (disk full, read-only, permission), the scheduler **does not run** a job whose run cannot be recorded; it exposes `hermes.cron.store.writable` and `hermes.cron.store.skipped_runs`, warns, and recovers with **one** fire per missed occurrence.
- Repeated failures with the same signature produce **one durable incident**, alert once, remind after a cooldown (`failure_repeat_alert_hours`, default 6 h), resolve on success, and support `ack`. `hermes cron doctor` is read-only and exits `1` while findings remain.
- Under systemd, each job is delivered to an external worker in a **transient user scope** (`systemd-run --user --scope`) so it survives a gateway restart; without a session bus it degrades, or fails closed with `require_restart_safe_scope: true`.

**Observed — Hermes kanban.**

- Kanban is described as a **durable message queue plus state machine**, in contrast to `delegate_task` (RPC fork/join). States: `triage | todo | ready | running | blocked | review | done | archived`.
- Parent-to-child links promote `todo -> ready` when all parents are `done`; linking a running child is refused; dependency deadlock is visible via `gated: true` and a `dependency_wait` event.
- A task has an optional **idempotency key** for automation/webhooks, **tenant** as a soft namespace, and **board** as hard isolation.
- The dispatcher runs inside the gateway every **60 s**: reclaim stale claims, reclaim workers with dead PIDs, reap workers that outlived their own `complete`/`block`, promote ready, atomic claim, and spawn the profile. **Reap** uses **PID plus spawn-time fingerprint** so it never signals a recycled PID.
- `kanban.failure_limit` default **2**: after two consecutive spawn failures on the same task, it is auto-blocked with the last error. Infrastructure failure (`spawn_failed` for a missing session bus) **does not** count as a task failure and enters cooldown.
- Workspaces: `scratch` (tmp, deleted on complete except declared artifacts), `dir:<absolute>` (preserved, absolute path required), and `worktree` (preserved git worktree). `scratch` is ephemeral by design.
- Workers do **not** call `hermes kanban` through a shell; they receive a `kanban_*` toolset and `HERMES_KANBAN_TASK` in the environment, and talk to the same `kanban_db`. This works with a remote terminal backend where the CLI does not exist.
- Review has its own lifecycle (`kanban_request_review`, `kanban_request_changes`); the PR completion contract verifies required GitHub checks and refuses to complete a card without evidence; auth/infra failures are classified separately.

**Observed — OpenCode.**

- The API has **automations** with `At`, `Every`, `Cron`, and `Event` triggers, `Prompt`, `Code`, and `Shell` actions, `active|paused|done` status, `fired|late|skipped|disabled|failed|expired` outcomes, and pause/resume.
- Sessions have an **inbox** with `steer | queue` delivery, item cancellation, interrupt, blocking tools in the background, forms, and pending permissions.
- There are background **jobs** (`shell`, `subagent`, `image`, `video`, `codemode`) with `running|completed|error|cancelled` status and cancellation.

**Repeated pattern.** A serious queue has durable state, fire identity, atomic claim with fingerprint, heartbeat, reclaim, idempotency key, explicit dependencies, a failure limit, admission recovery, one dispatcher per store, and observability of delay. Cron is a ledger, not `setInterval`.

**For Sheeps.** The proposed `Run`/`Attempt` model (see [`../architecture/automation-server.md`](../architecture/automation-server.md)) should carry:

- `fire_id`/`occurrence_id` separate from `run_id`;
- `claimed -> running -> immutable terminal`, with `unknown` that never re-executes alone;
- claim with `pid` + `started_at` fingerprint;
- heartbeat and a stale bound derived from the work type;
- `idempotency_key` on every ingress (TUI, CLI, webhook, routine);
- parent-to-child dependencies and a distinction between "dependency blocked" and "needs a human";
- `scratch`/`worktree`/`dir` workspace modes;
- a failure limit, deduplicated incidents, and a read-only doctor;
- a single writer/dispatcher per database.

### 4.7 Approvals and policy: four layers, not one

**Observed — Hermes.**

- Approval modes: `smart` (auxiliary LLM assesses risk; low risk auto-approves only that command; dangerous auto-denies; uncertain asks), `manual` (always ask), and `off` (YOLO). Default is `smart`.
- Timeout default **300 s**, **failing closed**: no answer denies the command. An expired prompt does not reopen; the agent cannot repeat it alone in the same turn.
- A **hardline blocklist** is always on: `rm -rf /`, fork bomb, `mkfs` on a mounted root, `dd` to a block device, `format C:`, `Restart-Computer`, piping a URL to `sh` on the rootfs, and similar. It cannot be bypassed by `--yolo`, `mode: off`, cron approval, or "allow always". Commands whose quoting cannot be parsed also fail closed.
- `approvals.deny` is the user-editable counterpart: case-insensitive globs that block **before** YOLO/mode off. Examples: `git push --force*`, `*curl*|*sh*`, `dd if=* of=/dev/*`.
- Per-context modes: `cron_mode: deny`, `single_query_mode: deny`, `unattended_mode: deny`. Sessions without a human fail fast instead of waiting 300 s. Exception: an API server whose client can answer the card.
- `approvers` controls who can answer approvals in a shared chat. YOLO and mode off **do not** skip MCP spend limits, elicitation, card filling, or MCP event signing.
- File writes have their own denylist: `~/.ssh/`, `~/.aws/`, `~/.kube/`, `/etc/sudoers`, `.env`, `.netrc`, secret vaults, `browser-profile/`, `mcp-tokens/`, `pairing/`, and similar. `HERMES_WRITE_SAFE_ROOT` is an optional write sandbox; violations are hard-blocked without a prompt.
- In a container backend (`docker`, `modal`, `daytona`, `vercel_sandbox`, `singularity`, `sprites`), dangerous-command checks are **skipped** because the container is the boundary.
- The gateway has an authorization order (platform allow-all, allowlist, DM pairing) and a **DM pairing** system with pending/approved/revoked codes.
- Approval hooks are **observer-only**: plugins cannot pre-answer or veto; to stop a tool, use a `pre_tool_call` block.

**Observed — OpenCode.**

- Permissions: `allow/ask/deny`, ordered, last match wins, default `ask`; multiple resources use deny > ask > allow.
- Policies: `allow/deny`, never prompt, only tighten; precedence above permissions and saved approvals; a `deny` policy beats "Allow always".
- Non-interactive clients must decide how to handle approvals; a configured `deny` always wins.
- Shell scanner: if any shell `deny` applies and the command cannot be parsed safely (malformed syntax, `eval`), the command **fails** instead of passing.

**Observed — identity and audit.**

- `hermes-foundry` uses its own Entra identity for the agent, an `internal|owner-only|disabled` write/outbound policy that **fails closed** on an invalid value, state separate from memory, expiring grants/proposals, and a **100-entry HMAC-signed approval audit** keyed by the identity.
- `deadbolt` uses capability references `deadbolt://[vault/]item/field`, injects the secret into the command environment, masks output, and logs each resolve in `deadbolt activity`, never the value.
- `fiend` uses a 256-bit edit secret, stores only SHA-256 in a separate table, excludes the secret from documents/history/snapshots/WebSocket/results, and puts it in the URL fragment (not sent in requests or referrers).

**Repeated pattern.** Mature projects separate four things:

| Layer | Question | Can grant? | Can ask? | Is a boundary? |
|---|---|---|---|---|
| **Policy** | "Is this allowed by the organization?" | No; only denies or removes | No | No |
| **Permission** | "May this tool/agent do it?" | Yes, `allow` | Yes, `ask` | No |
| **Approval** | "Does a human authorize this payload now?" | Yes, bound to a hash and expiry | — | No |
| **Sandbox** | "What can the process reach?" | — | — | **Yes** |

**For Sheeps.** The Policy Engine and Approval Service are already planned. The contract to fix:

- policy is **monotonic to tighten** and never grants; approval never changes policy; sandbox depends on neither;
- every approval references **payload hash + policy version + approver identity + expiry**;
- `once | session | always` with explicit scope; `always` is a durable, reviewable rule, never "global trust";
- **fail closed** on timeout, ambiguous parse, missing human channel, and policy read error;
- a **hardline floor** that neither capataz, grant, nor "trust mode" can bypass;
- **no agent approves itself**, and the capataz does not approve a gate;
- a background child's approval routes to the parent's channel; with no channel, refuse;
- log the full cycle (`requested`, `displayed`, `answered`, `timeout`, `cancelled`) for audit and metrics.

### 4.8 Observability

**Observed — Hermes.**

- Observer hooks carry `telemetry_schema_version = "hermes.observer.v1"`; callbacks are **fail-open** (an exception is logged and the loop continues) and their return value is ignored, except legacy hooks that may block or modify (`pre_llm_call`, `pre_tool_call`, `transform_tool_result`, `transform_llm_output`).
- Correlation IDs: `session_id`, `task_id`, `turn_id`, `api_request_id` (opaque, do not parse), `api_call_count`, `tool_call_id`, parent/child session and subagent IDs, `parent_turn_id`.
- Event families: session lifecycle, per-turn LLM, per-request API, tool lifecycle, human input, session prompt, approval lifecycle (`pre_approval_request`, `post_approval_response` with `choice = once|session|always|deny|timeout|cancelled`), and subagent lifecycle.
- `subagent_stop` carries `child_summary`, `duration_ms`, and a **metadata-only** `tool_call_history`: name, argument names, limited side-effect targets, input/output bytes, and outcome; URLs without query/fragment; arguments, prompts, commands, content, headers, and results excluded.
- The **gateway monitoring** plan is "content-free by construction": gateway metrics, platform health, cron lifecycle, constant-body diagnostics with limited attributes. It **never** exports prompts, messages, tool arguments/results, job names, destinations, schedules, raw errors, history, analytics, or audit logs. Rich trajectory is a separate plan through NeMo Relay.
- Metrics include `hermes.gateway.up/state/busy/drainable/active_agents/background_work/background_delegations`, `platform.up/degraded` with `error_code`, cron heartbeat/last-success/overdue/catch-up count, `previous_exit` (unclean, suspected OOM, oom_kill_cgroup, watchdog), and `memory_pressure`.
- `background_work` is **task-granular** (fan-out of N subagents counts N); `background_delegations` is **unit-granular** (one dispatch = 1), which measures pool saturation against `max_concurrent_children`.

**Observed — OpenCode.**

- Versioned, durable event stream: `session.execution.started/succeeded/failed/interrupted`, `session.step.*`, `session.tool.called/success/failed`, `permission.asked/replied`, `session.compaction.*`, `session.usage.recorded`, `pty.*`, `shell.*`, `worktree.*`, `mcp.status.changed`, `experimental.job.updated`, among others.
- The session API exposes stats, export/import, log, context, diff, inbox, and usage.
- Console records per-request usage (tokens/model) when the agent keeps its own provider, without sending prompts or code; Codex reports through a hook after each response.

**Observed — performance evidence.**

- `strobe` runs base and head in **alternating pairs** on dedicated CPUs and answers "which won, by how much, with a confidence interval" or "cannot say". It refuses comparisons it cannot defend.

**Repeated pattern.** Agent observability has **two planes**: content-free operational telemetry by default, and opt-in rich trajectory for debugging/evaluation. Correlation uses stable, opaque IDs; composite IDs are not parsed. Approval and subagent events are first-class.

**For Sheeps.** The metrics listed in [`../architecture/target.md`](../architecture/target.md) are a good start. The delta:

- adopt a **versioned** event schema (`sheeps.observer.v1`) with `run_id`, `attempt_id`, `sheep_id`, `terminal_id`, `turn_id`, `tool_call_id`, `parent_run_id`;
- separate **operational telemetry** (no content, default) from **trajectory** (opt-in, with redaction);
- record `approval.requested/answered/timeout/cancelled` and `subagent.start/stop` with metadata only;
- measure the **queue**: depth, age, time to claim, time blocked on a human, approval latency, retries, `events_lost`, consumer lag;
- include `previous_exit`/`unclean`/OOM and scheduler health, not only CPU/RAM;
- use `strobe`-like paired verification for any Sheeps performance claim.

### 4.9 Evaluation

**Observed.**

- **Harbor** is the official Terminal-Bench 2.0 harness: runs agents such as Claude Code, OpenHands, and Codex CLI in local Docker or cloud providers (Daytona, Modal, LangSmith, Blaxel, Novita), with `--n-concurrent`, versioned datasets (`terminal-bench@2.0`), and rollout generation for RL.
- **OpenCode Bench** (archived) used **3 independent judges**, 5 weighted dimensions (API 20%, logic 30%, integration 20%, tests 20%, checks 10%), a **variance penalty** `lambda = 0.5`, **3 isolated episodes** with fresh clones, and a **30 min** timeout per run.
- **NeMo Gym** defines an environment as **dataset + agent harness + verifier + state**; it scales to thousands of concurrent environments, integrates Harbor/OpenHands/LangGraph, and allows transitions between evaluation, optimization, and training.
- **Compression eval** uses probes and a rubric judge with 6 dimensions; about 30 pairs per run; not for CI; produces a `report.md` ready for a PR and a `--compare-to` baseline.
- **Toolperf evals** mine ~1.5M production session messages, define 9 error-inducing cases, compare two trees differing only by `PYTHONPATH`, 2 models x 3 reps, with ATOF traces. On the weak model: **-21% turns, -29% tool calls, -33% result bytes, -23% wall clock**, with parity on the strong model.
- **Self-evolution** uses DSPy + GEPA to evolve skills/prompts/code; declared cost **~US$2-10 per run**; gates: full suite, size limit (skill <= 15 KB, tool description <= 500 chars), cache compatibility, semantic preservation, and a **PR with human review, never a direct commit**.
- **Autoreason** keeps incumbent A, generates adversarial revision B and synthesis AB, and uses **3 fresh judges with Borda**; "do not change" is a first-class option; it converges when A wins `k=2` times.
- **Nomos** prioritizes problems with fewer perfect scores, round-robins ties, generates submissions, self-scores 0-7, and finishes with consolidation plus a pairwise tournament. It reports 87/120 on Putnam 2025 with Nomos-1.
- **Autonovel** uses a phased pipeline with a minimum score, retry, plateau detection, a 4-persona panel, dual-persona review, and a stopping condition.

**Repeated pattern.** Serious evaluation has multiple episodes, multiple judges, a disagreement penalty, a frozen baseline, an explicit rubric, declared cost, and a human gate for change. Agent evaluation is non-deterministic; one execution is not evidence.

**For Sheeps.** Sheeps needs its own **golden-mission harness**, not a generic benchmark:

- mission fixtures with repository/workspace, deterministic checks, and expected artifacts;
- 3 isolated episodes per mission with a fresh clone/worktree;
- multiple judges only for what is not deterministic; deterministic checks whenever possible;
- variance penalty and a report with an interval;
- a baseline per sheep template and per provider;
- specific **coordination** cases: delegation, queueing, approval, timeout, recovery, cost;
- context-compression and tool-ergonomics metrics tracked separately;
- never run an LLM judge in blocking CI; run deterministic checks in CI and LLM evaluation nightly or in research PRs.

### 4.10 Security and isolation

**Observed.**

- **OpenShell** (NVIDIA, forked by Nous) applies declarative policy over four domains: **filesystem**, **network**, **process**, and **inference**. Filesystem and process are locked at creation; network and inference hot-reload. Each outbound connection is allowed, routed to inference (strip the caller credential, inject the backend credential), or denied and logged. Credentials are runtime-injected "providers" and **never** enter the sandbox filesystem.
- The official example shows L7 allowlisting: `GET /zen` allowed, `POST /repos/.../issues` denied with `policy_denied`.
- **Agent Governance Toolkit** (Microsoft, forked by Nous) enforces deterministically before the action, in **< 0.1 ms** per decision, covers **10/10 OWASP Agentic risks**, and cites **26.67%** policy violation in red team when security is prompt-only versus **0.00%** with application enforcement.
- **Psychoscript** runs JS in a VM with no FS, network, process, or timers; the only world access is host functions; it supports byte-level suspend/resume, abort by signal, and a structured `{ok, value}`/`{ok:false, error}` result.
- **Sprites** (Hermes plugin) isolates by profile in a **fail-closed** way: profile resolution failure refuses fallback to the default profile; each command carries a `HERMES_SPRITES_EXEC` marker so processes and children are killed on timeout; the token is stripped from every subprocess.
- **Browse** assumes a page or email may try to steer the agent and that other programs may try to use the relay; hence token, ECDH pairing, extension IDs, and CDP guardrails. But its README says `execute` is a sandbox, not a boundary.
- **Hermes** has defense in depth: approvals, hardline, deny, write safe root, protected paths, SSRF protection, content-level command checks, context-file injection protection, MCP credential redaction, and an environment passthrough allowlist. Its own doc says write guards are "defense-in-depth, not a hard boundary".
- **OpenCode** warns that `shell` runs with the user's filesystem/process/network authority and that directory inference from command text is best effort; it recommends a narrow allowlist rather than trying to recognize every dangerous command.

**Repeated pattern.** Every serious project has a **deterministic floor** (blocklist/policy) and a **real sandbox** (container/VM/browser VM). None confuses the two. None promises total shell containment on the user's host.

**For Sheeps.** Keep the proposed decision: sandbox by default for untrusted work; trusted local as a conscious opt-in; policy and approval are **not** isolation. Add:

- egress policy by destination + method + path, not only host;
- inference routing with credential strip/inject, as in OpenShell;
- model-generated code executed in a confined, resumable runtime (psychoscript-like), not a free shell;
- per-run, short-lived credentials outside the filesystem and subprocess environment;
- capability tokens for external apps (deadbolt/fiend) instead of secrets in the prompt;
- signed policy/approval audit for multi-user deployments (foundry).

### 4.11 Cost

**Observed.**

- `models.dev` is an open database of specifications, prices, and capabilities, used internally by OpenCode; it exposes `api.json`, `models.json`, `catalog.json`, and provider-agnostic metadata.
- Hermes allows a model pin per cron job, a fleet default (`cron.model`), and the agent model at fire time; the agent **cannot** point a job at another model — "inference pins are user-owned".
- Hermes has a `spend_limit` per MCP server; a call over the limit asks and, without a human, is refused.
- OpenCode Console counts tokens/model per request when the agent keeps its own provider; it does not send prompts or code.
- `hermes-toolperf-evals` shows that tool ergonomics changes turns, tool calls, bytes, and wall clock; cost is not just price per token.

**Repeated pattern.** Cost is first-class, but each project measures a fragment: model, tokens, time, calls, tools. Controlling cost requires **normalizing** (model + price + tokens + tools + retries + time) and **attributing** per run/bot/team.

**For Sheeps.** Use `models.dev` as a price/capability source, but keep a local versioned table of the price actually contracted. Budget per **run** and per **mission**, with a hard stop before the call, not only an after-the-fact report. Measure cost per tool call and per retry. The capataz must not change a sheep's model without human approval.

### 4.12 Reproducibility and proof of work

**Observed.**

- OpenCode exports/imports sessions, has per-turn diff, staged/commit revert, log, and a deterministic UI catalogue (`opencode-drive`).
- `effect-http-recorder` records once and replays; in CI a missing cassette **fails** instead of recording.
- Terminal Control saves frame, PNG, TXT, JSON, SVG, ANSI (explicit because of secret risk), and video; it waits for visible text before interacting.
- Kanban requires `summary` + `metadata` on complete, allows declared artifacts, and has a PR completion contract with required checks.
- Hermes records live delegation transcripts and keeps a cron `execution.db`; OpenCode keeps an event log and usage.

**Repeated pattern.** Proof of work is a **verifiable artifact**: diff, checks, screenshot, transcript, report, cost. Exit code and "idle" are not proof.

**For Sheeps.** The planned output contract (summary, diff, logs, checks) should be mandatory and verifiable. For TUIs, attach a Terminal Control snapshot. For browsers, attach a screenshot/handoff. For web/API, attach a cassette or trace. For PRs, require checks. The sheep does not declare success; Sheeps verifies it.

---

## 5. Synthesis: the patterns that repeat

1. **Identity is isolated.** A profile is the isolation unit (config, memory, skills, credentials, history). Teams are roster + tasks, not a global chat.
2. **Layers stay separate.** Policy denies; permission allows/asks; approval authorizes; sandbox contains. None substitutes for another.
3. **Fail closed by default.** Timeout denies; ambiguous parse denies; no human channel denies; unreadable policy denies; invalid provider denies.
4. **There is a hard floor.** A hardline/deny list exists below YOLO and grants. Even a privileged agent cannot bypass it.
5. **Durable state plus reconciliation.** Events are signals; snapshots and ledgers are authority. `unknown` does not re-execute alone.
6. **Atomic claim plus owner fingerprint.** PID alone is not enough; reap uses PID + start time. Heartbeat and derived stale bound.
7. **Explicit idempotency.** `idempotency_key` on ingress; fire identity separate from run; retry only for transient failures; external effects are never "exactly-once" by decree.
8. **Human handoff is a state.** Browser, phone, approval, blocking question: `input_request`/`waiting_human` with expiry and resume.
9. **Autonomy limits.** Iterations, depth, concurrency, time, group rounds, budget, memory size, skill size.
10. **Evidence over narrative.** Diff + checks + screenshot + transcript + cost. Evaluation with multiple episodes/judges; performance with pairs and intervals.
11. **Content-free telemetry plus opt-in trace.** Default does not leak prompts, files, or terminals; rich debug is an explicit choice.
12. **Pinned supply chain.** Plugin/skill/connector at a reviewed commit or version; policy not disableable by the project.
13. **Plugins at the edges.** Small core; vendor/community integration outside; versioned contract.
14. **Cost is multidimensional.** Tokens + model + tools + retries + time + storage; normalize and attribute.

---

## 6. Gaps none of them solve for Sheeps

### 6.1 Product gaps

1. **No complete local-first control plane.** OpenCode is agent/session; Hermes is agent/gateway; neither is a terminal flock console with queue, approval, memory, and audit.
2. **No common approval/grant format.** Each project invents one. There is no interoperable schema for "approval request with payload, scope, expiry, and approver".
3. **No coordination evaluation.** Harbor/Gym/OpenCode Bench evaluate one agent. There is no benchmark for handoff, queueing, approval, recovery, budget, or conflict between agents.
4. **No hard budget per run/team.** There is price per token, spend limit per MCP server, and model pin per cron job; there is no "this mission costs at most X and stops before exceeding it".
5. **Versionable, portable memory is not a pattern.** Hermes uses bounded files plus local FTS5; external plugins store in the cloud. None treats memory as a Git-like artifact with diff, merge, and provenance.
6. **No end-to-end reproducible mission template.** The closest is skill + cron + exported session; there is no mission package with environment, checks, policy, initial memory, and expected cost.
7. **Human priority in the queue is not explicit.** Schedulers are mostly FIFO/tick. The Sheeps requirement ("human interaction above routine") has no strong public precedent.

### 6.2 Security gaps

8. **The browser is the weakest link.** Browse is excellent at UX and handoff, but declares that `execute` is not a boundary and that `readOnly`/`allowedOrigins` are not a data boundary. Giving a logged-in browser to an agent accepts risk.
9. **MCP is borrowed trust.** MCP servers can claim `readOnly` without verification (WebMCP), and tool policy does not sandbox the server. Sheeps must treat MCP as third-party code.
10. **Credentials still leak through env/files in many flows.** OpenShell and Deadbolt show the path (provider injection, capability URI), but there is no cross-agent standard.
11. **Approval audit is rarely signed.** Foundry is the exception; most projects write a local log without integrity.
12. **Plugin supply chain is weak outside Hermes.** OpenCode has automatic updates plus non-disableable policy; Hermes has a pinned catalogue. Most ecosystems have neither.

### 6.3 Engineering gaps

13. **No generalized outbox.** Hermes has cron delivery and a kanban idempotency key; OpenCode has inbox/event log. Neither has a transactional outbox for **every** external action (publish, pay, message).
14. **No single event schema.** OpenCode has a union of events; Hermes has hooks; they do not interoperate. Integrating both requires translation.
15. **No scheduler chaos suite.** There is recovery and a doctor, but no public restart/crash/OOM/clock-jump test suite for agent queues.
16. **Per-tool-call cost is rare.** Almost everyone measures model tokens; few attribute cost to tools, retries, and blocked time.
17. **Native Windows/macOS is secondary.** Hermes supports Windows; Browse supports it; the rest of the ecosystem is Linux/macOS. The Sheeps decision (Linux + macOS preview) is consistent.

### 6.4 Research gaps

18. **No public evidence that small flocks beat a single agent.** Autoreason and Nomos show gains on specific tasks; there is no cost/benefit study of 3-10 coordinated agents on real work.
19. **No consolidated "handoff quality" metric.** Approval latency, rework after handoff, context loss, and waiting cost are not measured comparably by anyone.
20. **No team-memory benchmark.** Compression and recall are measured per agent; shared memory, conflict, and provenance are not.

---

## 7. Recommendations P0-P3

These recommendations are inputs to ADRs and to the existing architecture documents. They do not approve any design by themselves.

### P0 — decisions that should become ADRs before code

| # | Recommendation | Pattern source | Acceptance criteria |
|---|---|---|---|
| P0.1 | **Four-layer contract:** policy (denies only), permission (`allow/ask/deny`), approval (human, exact payload), sandbox (real boundary). None grants what another denies. | OpenCode permissions/policies; Hermes security; OpenShell | ADR approved; decision matrix; test that approval cannot change policy and that sandbox does not depend on policy. |
| P0.2 | **Approval as a durable object:** `id`, `run_id`, `attempt_id`, `payload_hash`, `policy_version`, `scope`, `requested_by`, `approver`, `expires_at`, `choice`, `reason`, `created_at`. `once/session/always`, with `always` scoped and reviewable. | Hermes approval lifecycle; OpenCode saved approvals | Schema + migration; approval bound to hash; expired approval does not reopen; append-only audit. |
| P0.3 | **Fail closed on every path:** timeout, ambiguous parse, unreadable policy, missing channel, provider error, child approval without a channel. | Hermes; OpenCode scanner | Chaos tests per path; no eternal `pending`; explicit error returned to the agent. |
| P0.4 | **Hardline floor plus user deny** below grants/YOLO/capataz. Minimum list: root wipe, fork bomb, block device, format, shutdown, remote pipe to shell, coordinator self-destruction. | Hermes hardline/deny | Test that neither `--yolo`, nor a grant, nor the capataz can execute it; instructive error and no retry. |
| P0.5 | **Run ledger with fire identity:** `queued -> provisioning -> starting -> running -> (waiting_approval / blocked_human / needs_review) -> succeeded / failed / cancelled / unknown`; immutable terminal; `unknown` never re-executes alone. | Hermes cron ledger; kanban | SQLite migration; restart test mid-run; reconciliation with Core; `events_lost` counted. |
| P0.6 | **Atomic claim + owner fingerprint + heartbeat + reclaim:** `pid`, `started_at`, `claimed_at`, `heartbeat_at`, `stale_after`; reclaim only with proof of death or silence beyond the bound. | Hermes kanban/cron | Recycled-PID test; dead worker; live-but-slow worker is not stolen; claim/reclaim metrics. |
| P0.7 | **Idempotency and outbox:** `idempotency_key` on every ingress; transactional outbox for external actions; retry only for transient failures; dedup by key. | Hermes kanban/cron; Sheeps target | Double-submission test; repeated external action does not duplicate; visible dead letter. |
| P0.8 | **Identity is an isolated profile:** memory, skills, credentials, and history per sheep; sharing is explicit, never implicit. | Hermes profiles/Bot Mode | Cross-sheep leak test; guest binding; explicit clone. |
| P0.9 | **`sheeps.observer.v1` schema** with correlation IDs and two planes (content-free operational, opt-in trajectory). | Hermes observer hooks/gateway monitoring; OpenCode events | Schema published; exporters fail open; redaction tested; no prompt in the default plane. |
| P0.10 | **Sandbox by default** for untrusted work; trusted local opt-in; egress policy by destination/method/path; per-run credentials outside FS/env. | OpenShell; Hermes; Sprites | Escape test; egress blocked; credential absent from `ps`/env/FS; hot reload only where safe. |

### P1 — MVP foundation

| # | Recommendation | Source | Acceptance criteria |
|---|---|---|---|
| P1.1 | **Durable kanban-style queue** with states, parent-to-child dependencies, comments as a protocol, review lifecycle, `scratch`/`worktree`/`dir`, failure limit, single dispatcher. | Hermes kanban | Dependency, visible deadlock, review, retry, preserved/cleaned workspace tests. |
| P1.2 | **Scheduler with a ledger** (cron/event/manual): tick lock, catch-up, explicit timezone, no overlap, no recursive scheduling, store-writable check, deduplicated incidents, read-only doctor. | Hermes cron; OpenCode automations | Clock, restart, disk-full, missed-occurrence tests; doctor exits `1` with findings. |
| P1.3 | **Approval UX in the terminal:** card with the exact command/action, reason, destination, payload, expiry; `once/session/always/deny`; feedback on reject; standing grant with TTL and counter. | Hermes; OpenCode; Sheeps capataz | Fatigue test; grant expires; counter visible; batch approval for debriefs. |
| P1.4 | **Memory with frozen core + FTS5 + debrief staging + write approval + injection scan.** Markdown as projection. | Sheeps memory doc + Hermes mechanisms | Budget test; cache preserved; injection blocked; staging approvable; restore. |
| P1.5 | **Connector Broker with trust level + spend limit + policy per tool/skill/plugin.** Never hand a credential to the model. | Hermes MCP; OpenCode policies; OpenShell providers | Untrusted-MCP test; spend limit; policy deny; reload invalidates cache. |
| P1.6 | **Browser through Browse (MCP)** and **terminal through Terminal Control**, with explicit ownership/handoff; do not build a browser in the MVP. | Browse; Terminal Control; OpenCode PTY | Lent-tab, handoff, screenshot, observer tests; no action on someone else's tab. |
| P1.7 | **Verifiable output contract:** summary, diff, logs, checks, artifacts, cost, transcript; completion only with evidence. | Kanban completion contract; Sheeps target | "Exit 0 without proof" does not complete; PR without a required check does not complete. |
| P1.8 | **Delegation with limits:** `goal`+`context`, inherited but blocked tools (`delegate`, `memory` write, `send_message`, `cron`), depth, concurrency, iterations, progress-based stall detection, live transcript. | Hermes delegation | Child without context fails clearly; depth enforced; child cannot schedule; transcript present. |

### P2 — differentiation

| # | Recommendation | Source | Acceptance criteria |
|---|---|---|---|
| P2.1 | **Roster + capped groups** in the Bot Mode style: 2-6 sheep, up to 3 rounds, 10 messages/turn, `@user` to escalate, persistent per-group session. | Hermes Bot Mode | Loop test; cap effective; "needs you" visible; group context preserved. |
| P2.2 | **Per-sheep routines** with namespace and history in the sheep's own conversation; pause, canary, edit, in-flight cancellation. | Hermes Bot Mode/cron | No-overlap test; pause; cancellation; history. |
| P2.3 | **Borda/Autoreason review panel** for subjective capataz decisions: incumbent, adversarial, synthesis, 3 fresh judges, "do not change" always an option. | Autoreason | Convergence test; cost; tie handling; decision recorded. |
| P2.4 | **Proposal tournament** for hard missions: priority + round-robin, multiple submissions, self-score, consolidation, pairwise. | Nomos | Quality vs single-shot; cost; time; stopping criterion. |
| P2.5 | **Self-improvement of templates/skills** with DSPy/GEPA or equivalent, plus test/size/cache/semantic gates and a human PR. | Self-evolution | No direct change; suite green; size limit; declared cost. |
| P2.6 | **Sheeps golden-mission harness:** 3 episodes, deterministic checks, multiple judges with variance penalty, baseline, report. | Harbor; OpenCode Bench; Gym | Nightly run; baseline comparison; coordination cases. |
| P2.7 | **Performance verification with alternating pairs** and a confidence interval for any Sheeps gain claim. | strobe | Claim only with a verdict; refuse when indefensible. |
| P2.8 | **Normalized cost + hard budget per run/team**, using models.dev plus a local table. | models.dev; Hermes spend limit | Hard stop before the call; report per sheep/run/tool; alert. |

### P3 — after the MVP

| # | Recommendation | Source | Note |
|---|---|---|---|
| P3.1 | **Postgres + durable queue** for teams, keeping SQLite local. | Sheeps target; pg-boss | Migrate only with a scale metric. |
| P3.2 | **Web/mobile/chat** as adapters over the same API. | OpenCode server; Hermes gateway | Do not create a second domain model. |
| P3.3 | **Voice/computer use** as MCP extensions. | phonecall; computer-use (fork) | Outside the MVP, as already decided. |
| P3.4 | **Multi-host/remote** with machine pairing and a remote Core. | OpenCode machine API; Herdr | Test reconnection and reconciliation. |
| P3.5 | **Policy/approval signing** for multi-user deployments. | Foundry HMAC | Requires key management and migration. |

---

## 8. Adoption matrix by Sheeps component

| Sheeps component | Pattern to adopt | Source | What **not** to copy |
|---|---|---|---|
| **Bot Registry** | Isolated profile; versioned template; explicit grants; clone with memory | Hermes profiles/Bot Mode | A second domain model for the capataz |
| **Run Coordinator** | State ledger + fire identity + reconciliation | Hermes cron/kanban | Trusting `idle`/exit 0 |
| **Mailbox** | Comments as a durable protocol; inbox `steer or queue` | Kanban; OpenCode inbox | Chat as the only source of truth |
| **Policy Engine** | Ordered rules + binary policy + hardline + user deny | OpenCode; Hermes | Prompt as policy |
| **Approval Service** | Payload hash + expiry + approver + once/session/always | Hermes; OpenCode | Self-approval; approval without a channel |
| **Scheduler** | Tick lock + catch-up + ledger + doctor + incidents | Hermes cron | `setInterval` without a ledger |
| **Queue** | Atomic claim + owner fingerprint + heartbeat + reclaim + idempotency | Hermes kanban | PID alone; exactly-once |
| **Memory Service** | Frozen core + FTS5 + staging + injection scan + Markdown projection | Sheeps memory + Hermes | Silent compaction; memory as authority |
| **Connector Broker** | Trust level + spend limit + credential outside the sandbox | OpenShell; Hermes MCP | Handing a token to the model |
| **Observability** | `observer.v1` + IDs + content-free default + opt-in trace | Hermes; OpenCode | Prompts/terminal in default telemetry |
| **Evaluation** | 3 episodes + multiple judges + variance penalty + checks | Harbor; OpenCode Bench; Gym | Single judge; single execution |
| **Security** | Sandbox default + L7 egress + capability token + hardline | OpenShell; psychoscript; Deadbolt | "readOnly" as a boundary |
| **Browser** | Tab handle + handoff + relay token + ECDH pairing | Browse | A home-grown browser in the MVP |
| **Terminal** | Lease + owner + handoff + screen evidence | OpenCode PTY; Terminal Control | Screen parsing as approval |
| **TUI** | Roster, progressive detail, single palette, mouse | OpenCode/OpenTUI; Sheeps docs | A second chat surface |

---

## 9. Anti-patterns observed

1. **Parsing the terminal screen as approval authority.** The Core/Herdr is not a permission broker; `force` bypasses `blocked`. Approvals must be about structured actions.
2. **Trusting `idle`, `done`, or exit 0 as success.** Hermes/kanban treats `done` as "ready for inspection", not "accepted"; the completion contract requires checks.
3. **Auto-approving in a context without a human.** Hermes denies cron/one-shot/unattended; with no channel, it refuses. The Sheeps default should match.
4. **Prompt-based security.** The Governance Toolkit's 26.67% red-team violation rate is the strongest argument against "instructions in the system prompt" as a control.
5. **Treating `readOnly`/`allowedOrigins` as a data boundary.** Browse explicitly says they are not.
6. **Letting the agent write memory without review.** Memory is a persistent injection vector; Hermes scans and supports `write_approval`. Sheeps should allow staging and batch approval.
7. **Recursive delegation without a ceiling.** `max_spawn_depth`/`max_concurrent_children`/`oneshot_max_children` exist because cost grows multiplicatively.
8. **Cron that creates cron.** Hermes disables cron tools inside cron; without that, a scheduling loop is trivial.
9. **Two dispatchers on the same database.** Kanban declares claim races and does not support them; Sheeps needs single-writer-per-store.
10. **Automatic retry of an external effect.** Neither cron nor a queue promises exactly-once; the answer is idempotency key + dedup + dead letter.
11. **A policy plugin the project can disable.** OpenCode prevents it; a repository must not be able to loosen the organization.
12. **Automatic updates without a pin or review.** Browse updates with hash verification; Hermes pins a reviewed commit. The opposite is an open supply chain.
13. **Evaluating with one judge and one run.** OpenCode Bench uses 3 judges, 3 episodes, and a penalty; everything else is noise.
14. **Measuring performance from one run.** Strobe exists because "it got faster" without pairs and an interval is an indefensible claim.

---

## 10. Validation spikes

1. **Approval/policy spike:** implement the approval schema and the four-layer policy in a Rust prototype, with tests for timeout, ambiguous parse, self-approval, and hardline. Compare behavior with documented Hermes/OpenCode cases.
2. **Queue/ledger spike:** simulate 100 runs with a mid-run restart, dead worker, recycled PID, double submission, and a full disk. Measure `unknown`, reclaim, and duplicate effects.
3. **Memory spike:** frozen core + FTS5 + debrief staging + injection scan; run adapted `hermes-compression-eval` probes against a baseline.
4. **Browser spike:** Browse through MCP with a lent tab, handoff, `readOnly`, `allowedOrigins`, and screenshot; attempt actions the README says are blocked and confirm.
5. **Terminal spike:** Terminal Control + Herdr; deterministic TUI snapshot, input, "ready" detection, cancellation, and restore.
6. **Evaluation spike:** 10 golden missions x 3 episodes x 2 templates; deterministic checks + 3 judges; measure variance and cost.
7. **Cost spike:** normalize prices through models.dev + a local table; per-run budget; hard stop; per-tool-call report.
8. **Security spike:** OpenShell or an equivalent container with L7 egress, per-run credentials, an exfiltration attempt, and a metadata-endpoint read attempt.

---

## 11. Sources

### Anomaly

- https://github.com/anomalyco/opencode
- https://opencode.ai/docs/permissions
- https://opencode.ai/docs/policies
- https://opencode.ai/docs/agents
- https://opencode.ai/docs/skills
- https://opencode.ai/docs/plugins
- https://opencode.ai/docs/server
- https://github.com/anomalyco/browse
- https://github.com/anomalyco/terminal-control
- https://github.com/anomalyco/opencode-pty
- https://github.com/anomalyco/psychoscript
- https://github.com/anomalyco/strobe
- https://github.com/anomalyco/opencode-bench
- https://github.com/anomalyco/harbor
- https://github.com/anomalyco/models.dev
- https://github.com/anomalyco/deadbolt
- https://github.com/anomalyco/opencode-console-cli
- https://github.com/anomalyco/opencode-plugin-lane
- https://github.com/anomalyco/effect-http-recorder
- https://github.com/anomalyco/opencode-drive
- https://github.com/anomalyco/phonecall
- https://github.com/anomalyco/fiend
- https://github.com/anomalyco/grim
- https://github.com/anomalyco/jobmail
- https://github.com/anomalyco/nightmail

### Nous Research

- https://github.com/NousResearch/hermes-agent
- https://hermes-agent.nousresearch.com/docs/user-guide/security
- https://hermes-agent.nousresearch.com/docs/user-guide/features/cron
- https://hermes-agent.nousresearch.com/docs/user-guide/features/delegation
- https://hermes-agent.nousresearch.com/docs/user-guide/features/kanban
- https://hermes-agent.nousresearch.com/docs/user-guide/features/memory
- https://hermes-agent.nousresearch.com/docs/user-guide/features/mcp
- https://hermes-agent.nousresearch.com/docs/developer-guide/observer-hooks
- https://hermes-agent.nousresearch.com/docs/developer-guide/gateway-monitoring
- https://github.com/NousResearch/Hermes-Bot-Mode
- https://github.com/NousResearch/hermes-agent-self-evolution
- https://github.com/NousResearch/hermes-compression-eval
- https://github.com/NousResearch/hermes-toolperf-evals
- https://github.com/NousResearch/hermes-official-plugins
- https://github.com/NousResearch/hermes-example-plugins
- https://github.com/NousResearch/hermes-plugin-honcho
- https://github.com/NousResearch/hermes-plugin-mem0
- https://github.com/NousResearch/hermes-plugin-supermemory
- https://github.com/NousResearch/hermes-plugin-openviking
- https://github.com/NousResearch/hermes-plugin-sprites
- https://github.com/NousResearch/hermes-foundry
- https://github.com/NousResearch/hermes-collective-wisdom
- https://github.com/NousResearch/hermes-paperclip-adapter
- https://github.com/NousResearch/autoreason
- https://github.com/NousResearch/autonovel
- https://github.com/NousResearch/nomos
- https://github.com/NousResearch/atropos
- https://github.com/NousResearch/Gym
- https://github.com/NousResearch/OpenShell
- https://github.com/NousResearch/agent-governance-toolkit
- https://github.com/NousResearch/pokemon-agent
- https://github.com/NousResearch/Hermes-Function-Calling

### External references cited through forks

- https://github.com/NVIDIA/OpenShell
- https://github.com/microsoft/agent-governance-toolkit
- https://github.com/NVIDIA-NeMo/Gym
- https://harborframework.com/docs
- https://www.tbench.ai

---

## Appendix A — quick citable facts

| Fact | Number | Source |
|---|---:|---|
| Public repos Anomaly / Nous | 91 / 117 | GitHub API, 2026-11-25 |
| Archived Anomaly / Nous | 29 / 13 | GitHub API |
| Forks Anomaly / Nous | 11 / 50 | GitHub API |
| OpenCode / Hermes stars | 229,129 / 266,046 | GitHub API |
| Hermes `MEMORY.md` / `USER.md` | 2,200 / 1,375 chars | Hermes docs — Memory |
| Hermes approval timeout | 300 s, fail-closed | Hermes docs — Security |
| Hermes subagent stall | 450 s idle / 1,200 s in tool | Hermes docs — Delegation |
| `max_spawn_depth` default | 1 (flat) | Hermes docs — Delegation |
| `max_iterations` default | 250 | Hermes docs — Delegation |
| Cron / kanban tick | 60 s | Hermes docs |
| OpenCode PTY handoff ticket | 120 s | opencode-pty README |
| Browse pairing | 10 min, one-time, 5 errors void | Browse README |
| Kanban failure limit | 2 consecutive failures | Hermes docs — Kanban |
| Cron failure reminder | 6 h default | Hermes docs — Cron |
| OpenCode Bench | 3 judges, 3 episodes, 30 min, lambda = 0.5 | opencode-bench README |
| Toolperf (weak model) | -21% turns, -29% tools, -33% bytes, -23% wall | Toolperf README |
| Self-evolution | ~US$2-10 per run | Self-evolution README |
| Governance Toolkit | < 0.1 ms; 26.67% -> 0.00% | Governance README |
| Nomos on Putnam 2025 | 87/120 | Nomos README |

---

## Appendix B — what this note does not conclude

- It does not conclude that Sheeps should copy Hermes or OpenCode. Both are large, opinionated, and coupled to their own product model.
- It does not conclude that Hermes is secure because it has many features. Its own documentation calls write guards defense in depth, not a boundary.
- It does not conclude that Browse solves the browser for untrusted work. It solves UX and handoff; the logged-in session risk remains.
- It does not conclude that kanban is the right queue for Sheeps. It is the best **semantic reference**; the implementation can be smaller and better suited to Herdr.
- It does not conclude that multi-judge evaluation belongs in CI. Cost and non-determinism make it unsuitable; its place is nightly/research, with deterministic checks in CI.
