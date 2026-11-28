# Sheeps target architecture

**Status:** research proposal, not approved.  
**Date:** 24/11/2026  
**Premise:** Sheeps is a local-first control plane on top of `herdr-core`; Herdr runs the terminals, Sheeps decides and records.

Start with the [herdr-core study](../research/herdr-core.md) for verified capabilities and limits.

## 1. Overview

```text
┌──────────────────────────────────────────────────────────────┐
│ Experience                                                   │
│ Sheeps TUI · CLI · optional web/desktop · Chat · MCP         │
└─────────────────────────────┬────────────────────────────────┘
                              │
┌─────────────────────────────▼────────────────────────────────┐
│ API and identity                                             │
│ Authentication · RBAC · membership · rate limits · audit     │
└─────────────────────────────┬────────────────────────────────┘
                              │
┌─────────────────────────────▼────────────────────────────────┐
│ Sheeps control plane                                         │
│ Bot Registry · Run Coordinator · Mailbox · Policy Engine     │
│ Approval Service · Memory · Scheduler · Connector Broker     │
└───────────┬───────────────────────────────┬──────────────────┘
            │                               │
┌───────────▼──────────────┐    ┌───────────▼──────────────────┐
│ Durable queue and state  │    │ Observability                │
│ SQLite/Postgres          │    │ Logs · traces · metrics      │
│ Outbox/inbox · runs      │    │ Timeline · cost · audit      │
└───────────┬──────────────┘    └───────────────────────────────┘
            │
┌───────────▼──────────────────────────────────────────────────┐
│ Runtime Adapter                                              │
│ Herdr Client · Provider Adapters · event reconciliation      │
└───────────┬──────────────────────────────────────────────────┘
            │ local socket / hc connect / SSH
┌───────────▼──────────────────────────────────────────────────┐
│ Execution hosts                                              │
│ Sandbox/VM or dedicated user                                 │
│  └─ herdr-core → holder → PTY → agent + child processes       │
└──────────────────────────────────────────────────────────────┘
```

## 2. Layers and components

### 2.1 Experience

- **Sheeps TUI:** primary, terminal-native interface.
- **CLI:** automation and debugging.
- **Inbox:** states “working”, “needs you”, “ready for review”, “failed”.
- **Attach:** observe or take over the real terminal.
- **Web/mobile/chat:** later adapters over the same API.

### 2.2 Control plane

- **Bot Registry:** identity, role, instructions, provider, workspace, tools, budget, owner and policy version.
- **Run Coordinator:** state machine and lifecycle of each run.
- **Mailbox:** messages between people, bots and runs.
- **Policy Engine:** decides what can run without approval.
- **Approval Service:** requests with the exact payload, expiry and approver identity.
- **Scheduler:** cron, events and manual runs.
- **Memory Service:** knowledge retrieval and consolidation.
- **Connector Broker:** runs external actions without handing secrets to the model.

### 2.3 Runtime Adapter

- Wraps the `hc` JSON-RPC.
- Keeps one event connection per Core.
- Reconciles snapshots after reconnection.
- Translates Core status into Sheeps states.
- Manages labels such as `sheeps=true`, `bot_id`, `run_id`, `attempt`.
- Implements cancellation across the child terminal tree.
- Hides Herdr's volatile details from the domain.

### 2.4 Provider Adapters

Each adapter must declare:

- Start command and arguments.
- Supported permission mode.
- How to detect start and completion.
- How to capture the session ID, when available.
- How to extract usage/cost, when available.
- How to resume after a failure or reboot.
- Which actions require human approval.

The terminal is the universal adapter; SDKs, ACP or native protocols are complementary when they provide structured data.

### 2.5 Data plane

- **MVP:** SQLite in WAL mode, one writer, synchronous transactions.
- **Scale/team:** PostgreSQL and a durable queue, for example `pg-boss`.
- Artifacts in a versioned filesystem or object storage.
- Transcripts may be persisted, but should not be sent to telemetry by default.

Bun documents WAL as suitable for concurrent readers and one writer; asynchronous transactions must not `await` inside the transactional callback. [18]  
`pg-boss` provides schedules, retries, backoff, heartbeat, singleton and deduplication keys. [19]

## 3. Domain model

| Entity | Responsibility |
|---|---|
| **Bot** | Persistent identity, instructions, provider and policies |
| **Thread** | Durable conversation/context associated with a bot |
| **Run** | One task with a start, an end and acceptance criteria |
| **Attempt** | One execution attempt of a run |
| **Terminal binding** | Link between an attempt and an `hc` terminal |
| **Approval** | Sensitive action awaiting a human decision |
| **Artifact** | File, report, diff or produced output |
| **Memory** | Fact, decision, preference, lesson or procedure |
| **Schedule** | Recurring or one-off trigger |
| **Connector grant** | Scoped authorization for an external service |

### Run state machine

```text
queued
  → provisioning
  → starting
  → running
      → waiting_approval → running
      → blocked_human    → running
      → needs_review
      → succeeded
      → failed
      → cancelled
      → unknown
```

Rules:

- `idle` from the Core does not mean success.
- `done` means “result ready for inspection”, not “accepted”.
- `blocked` must be classified as permission, question or authentication.
- A missing status or a classification failure becomes `unknown`.
- Exit must be combined with acceptance criteria and artifacts.
- Every significant transition records `policy_version`, `attempt` and correlation IDs.

## 4. Execution flow

1. **Ingress**  
   TUI, CLI, chat or webhook sends the task. The API authenticates and normalizes the request.

2. **Run creation**  
   Sheeps creates the run with an idempotency key and freezes a snapshot of the bot configuration and policy.

3. **Pre-flight**  
   Checks budget, allowed connectors, task risk, executor availability and acceptance criteria.

4. **Scheduling**  
   The queue picks an executor, acquires the workspace lock and reserves resources.

5. **Provisioning**  
   Creates the branch/worktree, artifact directory and environment. Injects only the secrets needed for that run.

6. **Start in Herdr**  
   Creates a terminal with traceability labels, starts the provider adapter and sends the task. The wrapper reports `working` via OSC 7501 when the provider does not do so itself.

7. **Monitoring**  
   Consumes Core events, updates the run, detects timeouts, abnormal silence and connection loss. On `missed`, it rebuilds state from authoritative reads.

8. **Approval or blocking**  
   The run pauses. The interface shows the exact action, reason, destination, payload and expiry. No agent may approve itself.

9. **Completion**  
   Reads the result and artifacts, runs checks, classifies success/failure and extracts candidate memory.

10. **Cleanup**  
    Releases the lock, ends child processes, removes temporary secrets and preserves audit. Retries are automatic only for transient infrastructure failures.

### Delegation between agents

Use Herdr's parent-child relationship for lifecycle, but **structured Sheeps messages** for results.

The model must not receive unrestricted `hc` by default. It should receive a tool such as `delegate_task`, which enforces:

- recipient scope;
- budget;
- permitted workspace;
- depth limit;
- deadline;
- approval policy inherited or stricter.

A special case is the [capataz](capataz.md): a sheep with management grants, which proposes plans and never approves. It does not create a second domain model; it reuses bot, run, fence, approval and trail, adding intent, a frozen plan and chained audit as post-MVP evolution. Release happens in phases F0–F3, with broad mutations only after the security/testing gate.

## 5. Isolation and security

### 5.1 Execution profiles

| Profile | Isolation | Use |
|---|---|---|
| **Trusted local** | Dedicated user, restricted workspace | Internal tasks explicitly trusted |
| **Sandbox** | Disposable container/VM per bot or run | Default for untrusted code or content |
| **Remote** | Separate host, SSH/Tailscale, remote Core | Always-on execution or data that must stay on another machine |

Recommendation: **sandbox as the default**, trusted local as a conscious opt-in.

### 5.2 Mandatory controls

- Never run the Core or agents as root.
- One Core per trust domain; do not share a session between untrusted bots.
- Workspace mounted read-write; the rest of the filesystem read-only.
- No Docker socket, host SSH keys, cloud credentials or the Sheeps administrative token inside the sandbox.
- Egress by allowlist; block metadata endpoints and internal networks.
- Secrets injected per run, short-lived.
- Connector broker outside the sandbox.
- Prompts, web pages and tool outputs treated as untrusted data.
- Approvals bound to the payload hash, policy version and expiry.
- Signed webhooks, with replay protection.
- Logs and telemetry redacted; terminal content does not leave the machine by default.
- Supply chain: pin the `hc` version, verify hashes and follow the changelog. The Core does not offer an independent manifest signature in all scenarios. [3]

### 5.3 The terminal approval problem

The Core is not a permission broker. `blocked` can block a normal `send`, but `force` bypasses it. [3][5]

Therefore:

- do not use screen parsing as authority to approve commands;
- do not use `send --force` automatically;
- provider and sandbox permissions are the first barrier;
- Sheeps approvals must happen on structured external actions: sending a message, publishing, merging, deploying, paying, deleting;
- provider permission prompts must go to humans in the MVP.

## 6. Memory

Adopt five layers:

1. **Working context:** current state of the run.
2. **Episodic:** summaries of runs, decisions and artifacts.
3. **Semantic:** facts, preferences and relationships.
4. **Procedural:** versioned skills and playbooks.
5. **Team knowledge:** shared, reviewable knowledge.

Rules:

- every memory has scope, origin, date, confidence and verification status;
- external content enters as “untrusted”;
- memory never grants permission;
- secrets and credentials are rejected;
- consolidation happens after the run, not during every step;
- the user can edit, archive and forget;
- MVP: SQLite FTS and Markdown files per bot; vector search is optional later.

This model follows the public memory, approval and routine patterns of agentes.chat. [13][14]

## 7. Queues and scheduler

### Recommended semantics

- Durable queue with states `created`, `active`, `retry`, `completed`, `failed`, `cancelled`;
- one active run per bot in the MVP;
- exclusive workspace lock for writes;
- priority for human interaction over routines;
- exponential backoff with jitter;
- retry only for transient errors;
- never re-execute an external action automatically without an idempotency key;
- transactional outbox for messages and external actions;
- inbox for received events;
- cron with an explicit timezone and a policy for missed occurrences;
- a routine never overlaps itself;
- pause after repeated failures;
- budget verified before each provider call.

In the PostgreSQL target, `pg-boss` covers schedule, singleton, retry, heartbeat and dead-letter. [19]

## 8. Observability

### Events and timeline

Each run must have a timeline with:

- creation and trigger;
- provisioning;
- terminal start;
- status changes;
- approvals and decisions;
- delegations;
- artifacts;
- completion and reason;
- costs and retries.

### Metrics

- queue depth and age;
- active runs per bot/host;
- time to first output;
- time blocked waiting for a human;
- approval latency;
- success, failure and retry rate;
- cost per bot/run;
- CPU, RAM and disk per executor;
- event consumer lag;
- reconciliation frequency and `events_lost`.

### Logs, traces and audit

- OpenTelemetry for traces and metrics.
- Structured logs with `run_id`, `attempt_id`, `bot_id`, `terminal`.
- Append-only audit for policy and approval decisions.
- Telemetry without prompts, files, client names or terminal content.
- `sheeps attach --observe` for debugging without taking over input.

## 9. Integrations

### Native

- Herdr Core for terminals, events and files.
- Providers via CLI, SDK or ACP when available.
- Git for branches, worktrees and artifacts.

### Connector layer

- MCP for external tools.
- GitHub/GitLab, Sentry, Linear, Notion, Drive, Slack.
- Read actions released by scope.
- Sensitive writes go through the Approval Service.

### Interaction channels

- TUI and CLI first.
- Slack/Telegram/Discord/WhatsApp later.
- Web and mobile over the same API.
- Voice and computer use are extensions, not Core requirements.

The product patterns from OpenBot, MausBot and Grok Bot are useful: persistent bots, independent threads, handoff, routines, inbox and live attach. [15–17]

## 10. Test strategy

### Unit

- run state machine;
- Policy Engine and approval matrix;
- idempotency and queue transitions;
- secret redaction;
- memory scope and resolution;
- webhook validation.

### Contract

- test against the OpenRPC of the pinned `hc` version;
- validate responses, errors and optional fields;
- ensure compatibility with minimum supported versions;
- never trust predicted IDs or names; use those returned by the Core.

### Integration with a real Core

Use `HC_SESSION` and disposable XDG directories. [3]

- deterministic fake agent that emits OSC 7501;
- `idle → working → blocked → done/error` flows;
- large prompt and bracketed paste;
- exit with and without a code;
- children, delegation and tree cancellation;
- `server restart`, update and loss of the holder;
- `keep`, loss of the program and recovery with a new shell;
- reconnection of a remote machine;
- delayed events, `missed` and a restarted sequence;
- full disk, `spawn_pending` and duplicate names.

### E2E

- create bot;
- send task;
- work in a worktree;
- request approval;
- approve/refuse;
- deliver artifact;
- review and complete;
- take over the terminal and interrupt.

### Security and chaos

- prompt injection trying to access another workspace;
- exfiltration attempt through a connector;
- replayed or expired approval;
- forged webhook;
- SSRF and access to cloud metadata;
- kill the Core, holder, container and network;
- verify the absence of duplicate external effects.

CI must run on `instabox-medium`, with `hc` pinned and isolated state, following the infrastructure standard adopted by the project.

## 11. Recommended MVP

### Goal

Deliver **local autonomous bots, terminal-first, with isolation, approval and persistence**, without trying to reproduce every platform at once.

### Included

- Linux first; macOS later.
- Sheeps TUI and CLI.
- One initial provider, preferably OpenCode or Codex, plus a generic terminal adapter.
- Persistent bots and independent runs/threads.
- One Herdr terminal per run.
- SQLite WAL with a durable queue and outbox.
- Manual scheduling and simple cron.
- Limit of one active run per bot.
- Worktree/branch per run.
- Disposable sandbox as the default.
- Approval for merge, deploy, external sending and deletion.
- Basic FTS memory and run summaries.
- Inbox, timeline, logs and attach.
- One safe integration, for example GitHub read-only + opening a PR upon approval.
- Limited delegation via a Sheeps tool.

### Out of scope for the MVP

- multi-tenancy;
- bot marketplace;
- voice;
- computer use;
- unrestricted self-improvement;
- LLM judge for each command;
- guaranteed resumption of the provider's internal conversation after a reboot;
- multiple providers with full parity;
- complex visual workflows;
- managed cloud.

### Suggested evolution

1. **Spike:** prove Core, status, isolation and recovery.
2. **Local MVP:** one bot, one run, one queue, one approval.
3. **Product:** multiple bots, routines, memory and connectors.
4. **Team:** Postgres, RBAC, multi-host and shared channels.
5. **Platform:** templates, workflows, advanced telemetry and optional cloud.

## 12. Uncertainties and required experiments

| Hypothesis | Experiment | Acceptance criterion |
|---|---|---|
| Can the provider conversation be resumed after a cold restart | Run a task, capture the session ID, stop the Core and restart the host | Same context recovered, or an explicit fallback without rerun |
| Is OSC 7501 status reliable in the chosen providers | Test success, blocking, cancellation and error in each CLI | No false `idle` treated as authorization to send input |
| Does `terminal.wait` distinguish turns correctly | Send several prompts and observe `turn`, `started` and status | Each prompt matches the expected turn |
| Can approvals be exact enough | Compare provider screens with the available SDK/ACP | Action identifiable without scraping; otherwise approval is always human |
| Does the sandbox really contain the agent | Try to escape via filesystem, network, child processes and the Core socket | Access only to the workspace and allowed egress |
| Does cancellation end the whole tree | Create children and detached processes and cancel the run | No process survives sandbox destruction |
| Does reconciliation cover event loss | Drop the subscriber, delay reading and reconnect | Final state equals the authoritative snapshot |
| Are simultaneous workspaces safe | Two runs editing the same repo | Lock prevents conflict or worktrees isolate completely |
| Can usage/cost be accounted for | Compare provider logs with available telemetry | Cost observable or estimate clearly marked |
| Does the Core work well in a container | Start `hc` and connect via `hc connect`/stdio | Attach, events, upload and cancellation work |
| Are resources predictable | Benchmark with 1, 4 and 8 bots | CPU/RAM within the defined budget |
| Do updates not break the adapter | Test minimum, current and preview versions | Contract passes or degrades with an explicit error |

## 13. Final recommendation

Build Sheeps as a **local-first orchestrator on top of `herdr-core`**, with these limits:

1. **Herdr runs; Sheeps decides.**
2. **Terminal and transport are universal, not the source of truth about success.**
3. **Sandbox is the default; a Herdr session is not isolation.**
4. **Human approval protects sensitive external actions.**
5. **Sheeps' durable database is the source of truth; Core events are signals.**
6. **Memory informs, but never expands permissions.**
7. **A small, verifiable MVP comes before teams, cloud or marketplace.**

## 14. Sources

Accessed on **24/11/2026**, unless otherwise noted:

1. [Herdr Core — overview](https://herdr.dev/core/)
2. [herdr-core README](https://github.com/herdrdev/herdr-core)
3. [herdr-core security and trust](https://github.com/herdrdev/herdr-core/blob/master/docs/security.md)
4. [herdr-core API](https://github.com/herdrdev/herdr-core/blob/master/schema/README.md)
5. [herdr-core OpenRPC schema](https://github.com/herdrdev/herdr-core/blob/master/schema/hc.openrpc.json)
6. [Command reference](https://github.com/herdrdev/herdr-core/blob/master/docs/commands.md)
7. [Agent templates](https://github.com/herdrdev/herdr-core/blob/master/docs/templates.md)
8. [Machines and SSH](https://github.com/herdrdev/herdr-core/blob/master/docs/machines.md)
9. [Core changelog — 0.1.22, 22/11/2026](https://github.com/herdrdev/herdr-core/blob/master/CHANGELOG.md)
10. [Herdr — distinction between App, Core and TUI](https://herdr.dev/)
11. [Herdr TUI documentation](https://herdr.dev/tui/docs/)
12. [Program Status Protocol — OSC 7501](https://www.superlogical.com/rex/docs/build/program-status)
13. [agentes.chat](https://agentes.chat/)
14. [Memory](https://agentes.chat/pt/docs/memory), [approvals](https://agentes.chat/pt/docs/approvals) and [routines](https://agentes.chat/pt/recursos/rotinas-e-missoes) — pages updated on 14/11/2026
15. [OpenBot](https://openbot.run/pt) and [README/architecture](https://github.com/nightly-labs/openbot)
16. [MausBot](https://mausbot.com/), [security](https://docs.openmausbot.com/docs/security) and [routines](https://docs.openmausbot.com/docs/features/automation)
17. [Grok Bot](https://x.ai/bot) and [Grok Bot 101](https://x.ai/bot/guides/grok-bot-101)
18. [Bun SQLite — WAL and transactions](https://github.com/oven-sh/bun/blob/main/docs/runtime/sqlite.mdx), consulted via Context7
19. [pg-boss — queues, schedules and retries](https://github.com/timgit/pg-boss), consulted via Context7
