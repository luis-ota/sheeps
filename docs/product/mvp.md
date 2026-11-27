# Product, experience and MVP of sheeps

**Status:** research proposal, not approved.  
**Date:** 24/11/2026  
**Method:** inspection of public pages, screenshots and documentation. The competitors were not installed or tested; claims about them are what their own sites document.

> **Direction update — 24/11/2026:** the user set the TUI as the main surface, with OpenCode/Herdr quality, full mouse and keyboard interaction and a little sheep for each bot. This phase is still only a study. See [TUI direction](tui-direction.md).

## 1. Observed facts

| Surface | Observed facts |
|---|---|
| **agentes.chat** | Positions itself as a team chat with people and agents, in open beta. Offers channels, wiki, Drive, tasks, budget and an owner per agent. The cloud workspace has an always-on computer; each agent has its own user, folder, screen and browser. Models come from the client's subscription or API. Sensitive actions require approval; merge, deploy and rollback always wait for a human. Routines can be read-only or action-based; writes to connected apps require approval. Public prices: US$ 29/49/99 per month. [Home](https://agentes.chat/), [approvals, updated 14/11/2026](https://agentes.chat/docs/approvals), [routines, updated 14/11/2026](https://agentes.chat/features/routines-and-missions). |
| **OpenBot** | Local-first, persistent, multi-provider desktop workspace. Agents have their own instructions, workspace and conversation; they can exchange messages, files and tasks. There are workflows with approval steps and scheduling, plus multiplayer. The site says data stays on the computer. The project README, however, warns that agents run with `danger-full-access` and `approvalPolicy: never` after the initial consent. [Home](https://openbot.run/), [workflow guide, 17/11/2026](https://openbot.run/guides/ai-agent-workflows), [README](https://github.com/nightly-labs/openbot). |
| **MausBot** | Desktop app that turns agent CLIs into chats. Bots have their own model, instructions, folder, apps, computer and routines. Local harness on `127.0.0.1`; data in `~/.openmausbot`. Templates open as an editable draft before creation. The documentation says bots start in **Full access** and that approvals depend on the engine's own system; MausBot adds no confirmation layer of its own. [Home](https://mausbot.com/), [bots and threads](https://docs.openmausbot.com/docs/features/bots-and-tasks), [approvals](https://docs.openmausbot.com/docs/features/approvals-and-inspector), [security](https://docs.openmausbot.com/docs/security). |
| **Grok Bot** | Focus on "AI teammates" with their own cloud computer, app use, routines, Slack, Microsoft Teams and meetings. Marketplace by function: sales, engineering, marketing, operations etc. Sensitive actions can go through Auto Review. Public plans of US$ 30/100/200 per month. [Product](https://x.ai/bot), [marketplace](https://x.ai/bot/marketplace), [1.0 launch, 11/11/2026](https://x.ai/news/grok-bot-1-0). |
| **Herdr / herdr-core** | Persistent terminal runtime. `hc` starts programs and agents, and allows delegating, waiting, reading, driving and attaching; terminals survive the client closing. SSH machines join the same list. Templates are Markdown with a command and instructions. OpenRPC API and events are available. App, TUI and core are Apache 2.0. **The core is not a sandbox nor a permission broker:** programs run with the user's access, there is no separate authentication per client, and the state is not encrypted by the core. [Core](https://herdr.dev/core/), [README](https://github.com/herdrdev/herdr-core), [security](https://github.com/herdrdev/herdr-core/blob/master/docs/security.md). |
| **Herdr states** | The TUI documentation recognizes `working`, `blocked`, `done`, `idle` and `unknown`. `done` and `idle` are not yet marked as seen; different clients may show different badges. `blocked` means a recognized question or approval UI. The documentation warns that `idle` does not automatically authorize an action. [Agents](https://herdr.dev/tui/docs/agents/), [automation](https://herdr.dev/tui/docs/agent-automation/). |

**Factual conclusion:** the four competitors prioritize chat, desktop or cloud. Herdr already delivers the terminal-first piece — a persistent, multi-machine and delegable runtime — but on its own it does not deliver a product with roles, approvals, a catalog and work journeys.

## 2. Recommended product

> **sheeps is a terminal-first control plane for human shepherds to lead small flocks of persistent agents on their own machines, using herdr-core as the runtime.**

### Central promise

"You deliver a result, set the fence, and are interrupted only when a real decision exists."

### Product architecture

- **herdr-core / `hc`:** owns terminals, processes, events, status, SSH machines and attach.
- **Agent CLIs:** Claude Code, Codex, OpenCode, Pi etc.; sheeps does not reimplement the model.
- **sheeps:** sheep identity, pasture, templates, fence, approval queue, execution receipts, routines and verifiable results.
- **Real isolation:** container, devcontainer, VM or a separate Unix user when the task is not trusted.

### Differentiation

| Dimension | Observed competitors | Recommended sheeps |
|---|---|---|
| Main interface | Chat or desktop | **Professional, interactive TUI**; CLI and JSON for automation |
| Execution | Cloud or local app | Local and SSH via herdr-core |
| Model | Some multi-provider; Grok Bot tied to the Grok ecosystem | Any compatible CLI |
| Control | Approval inside the chat or dependent on the engine | Central, auditable, scriptable human queue |
| Result | Conversation and loose files | Output contract: summary, diff, logs and checks |
| Multi-machine | Present in some | Native from the MVP |
| Cloud dependency | Strong in agentes.chat and Grok Bot | None for the MVP |

### Out of scope

Not to build in the MVP: team chat, wiki, Drive, Slack/Teams, a broad marketplace, voice, meetings, cloud billing or unrestricted automation.

## 3. Naming the metaphor

Product: **sheeps**. Proposed canonical binary: **`sheep`**, singular, for a natural CLI.

| Term | Meaning | Usage |
|---|---|---|
| **Shepherd** | Human operator | "The shepherd approves or refuses." |
| **Flock** | Set of sheep | `sheep ls` shows the flock. |
| **Sheep** | Persistent agent: terminal + role + fence + pasture | "The `reviewer` sheep is working." |
| **Pasture** | Allowed repository or directory | `sheep pasture add ~/dev/api` |
| **Fence** | Access and action policy | Modes `read`, `write`, `act`. |
| **Gate** | Human confirmation | `sheep approvals` queue. |
| **Mark** | Reusable template | `sheep template add reviewer`. |
| **Trail** | Execution record | Received via `sheep result`. |
| **Bell** | Notification | `sheep bell on`. |

Avoid terms like "kill" or "slaughter" for destructive operations. Use `stop`, `archive`, `dismiss`.

## 4. Personas and jobs-to-be-done

### Prioritized personas

| Persona | Situation | Need | First success |
|---|---|---|---|
| **Solo shepherd — senior dev** | 2–5 agents across several repos | Parallelize without losing context or trust | Two independent reviews of the same diff |
| **Microteam tech lead** | Frequent review and fixes | Separate who writes from who verifies | Fix with tests and an independent reviewer |
| **SRE/platform** | Laptop + remote server | Diagnose without risk and hold back changes | Incident with a rollback blocked at the gate |

**Not an MVP persona:** a non-technical team that wants Slack with agents and does not want to use a terminal.

### Jobs-to-be-done

| Job | Expected result | Surface |
|---|---|---|
| Run several agents without babysitting | Know who is working, who finished and who needs me | `ls`, `watch`, states |
| Review code in parallel | Findings with file, line and evidence | `reviewer` template |
| Fix with verification | Patch, tests and review before push | `fixer` + `test-runner` + `reviewer` |
| Work on a remote machine | Same flock via SSH | `machine add` |
| Run recurring work | Silent digest when nothing is new | `routine` |
| Prevent irreversible effects | Approve the exact action, not a generic intent | `approvals` |
| Reuse a process that worked | Versioned template with fence and output | `template` |
| Recover after a disconnection | Agent keeps going; result is not lost | herdr-core + trail |

## 5. Proposed CLI

### Commands

| Group | Commands |
|---|---|
| Context | `sheep init`, `sheep doctor`, `sheep machine add`, `sheep pasture add` |
| Flock | `sheep ls`, `sheep new`, `sheep send`, `sheep show`, `sheep result`, `sheep accept`, `sheep archive` |
| Operation | `sheep logs`, `sheep attach`, `sheep wait`, `sheep stop` |
| Delegation | `sheep handoff <sheep> --to <template> --with <artifact>` |
| Gates | `sheep approvals`, `sheep approve <id>`, `sheep deny <id> --reason ...` |
| Fence | `sheep fence show`, `sheep fence set`, `sheep grants list`, `sheep grants revoke` |
| Reuse | `sheep template ls/show/add`, `sheep routine add/ls/runs`, `sheep bell` |

Creation examples:

- `sheep new reviewer --from reviewer --in .`
- `sheep new fix --from fixer --on box --in ~/dev/api`
- `sheep routine add morning --from watchdog --cron "0 9 * * 1-5"`

### Interface contract

- `sheep` with no arguments opens a compact view of the flock.
- `--json` is always available for automation and agents.
- `--plain` removes ANSI; `NO_COLOR` is respected.
- Stable IDs for sheep, runs, gates and artifacts.
- Exit codes: `0` success, `2` invalid usage, `3` waiting for a human, `4` failure, `5` timeout.
- `sheep wait` waits for state, not for text on screen.
- `sheep attach` is the escape hatch to the real terminal; it is not the main flow.

### Terminal UX

Default view within 80 columns:

```text
sheeps  laptop + box                     2 working · 1 gate · 2 ready
state   sheep       job                    age   next
[!]     fix         login timeout         08m   approve push
[~]     review-a    review current diff   02m   —
[✓]     test        auth suite            11m   accept result
```

Rules:

- gates at the top, sorted by expiry;
- state always shown as text, not only as color or a spinner;
- `unknown` never appears as success;
- nothing refreshes the screen aggressively or steals input;
- long paths are shortened; `show` displays the full detail;
- a notification never replaces the approvals queue.

Gate example:

```text
gate 7 · fix@box · pasture api
action: git push origin fix/login-timeout
reason: 12 tests passed; diff ready for review
scope: branch fix/login-timeout · expires in 10 min
[a] once   [r] this run   [d] deny
```

## 6. Main journeys

### A. Parallel review

1. The shepherd creates two `reviewer` sheep in the same pasture.
2. Sends the current diff to both.
3. `sheep ls` shows `working`.
4. Each produces `review.md` with severity, `file:line` and justification.
5. The shepherd compares the results and uses `sheep accept` on the chosen review.

**Criterion:** no sheep edits files; both produce an output contract.

### B. Fix with verification

1. `fixer` receives a reproducible bug.
2. It edits only the pasture, runs the tests and produces `diff.patch` + `tests.log`.
3. It tries to push: state `waiting_gate`.
4. The shepherd approves the exact push.
5. An independent `reviewer` examines the diff.
6. The final result contains the patch, tests, review findings and next steps.

**Criterion:** whoever writes does not approve their own work; merge always stays with a human.

### C. Remote incident

1. A server joins via `sheep machine add`.
2. `watchdog` detects a new error and creates an `incident` run.
3. The agent collects logs, timeline and hypotheses without changing production.
4. The proposed rollback becomes a gate with command, reason and impact.
5. The shepherd approves once; the execution and result enter the trail.
6. A postmortem draft is ready for review.

### D. Recurring digest

1. The shepherd creates a `watchdog` routine for weekdays.
2. No news: silence and a `nothing_new` receipt.
3. With news: a short summary, links and evidence.
4. Routines never overlap; a lost execution is explicitly recorded.

## 7. States

Separate **runtime state**, **run state** and **gate state**.

### Sheep runtime

`starting` → `working` → `blocked` / `done` / `idle` / `failed` / `unknown`

- `blocked`: question, login or approval detected.
- `done`: completion not yet seen.
- `idle`: ready for input.
- `unknown`: agent present, state not reliable.
- `lost`: terminal or process disappeared.

sheeps must **pin completion at the run level**, because Herdr may mark `done` as seen and then display `idle`.

### Run state

`queued` → `running` → `waiting_gate` / `waiting_input` / `verifying` → `ready` → `accepted`

Failures: `failed`, `cancelled`, `timed_out`.

### Gate state

`pending` → `approved_once` / `approved_run` / `denied` / `expired` / `superseded`

**Rule:** `blocked` is not a synonym for approval. If the reason cannot be classified, show "inspect" and never offer automatic approval.

## 8. Catalog and templates

### Contract of every template

- name, description and version;
- command/engine and default model;
- allowed pasture and fence profile;
- tools and required credentials;
- readiness criterion;
- expected inputs;
- mandatory outputs;
- acceptance checks;
- time and cost limits;
- actions that require a gate.

### Initial catalog

| Template | Function | Output | Gate |
|---|---|---|---|
| `reviewer` | Read-only review | `review.md` | None |
| `test-runner` | Run allowlisted checks | `tests.log` + summary | Commands outside the allowlist |
| `fixer` | Fix in the pasture | `diff.patch` + tests | Push, merge and external actions |
| `watchdog` | Monitor and summarize | Digest or `nothing_new` | None in read mode |
| `incident` | Diagnose an incident | Timeline + evidence + plan | Any change |
| `repo-scout` | Map the repository | Architecture + questions | None |
| `release-drafter` | Draft release notes | `release-notes.md` | Publication |

**Proposed MVP:** the first five. The rest come later.

### Catalog governance

- tiers: `official`, `local`, `community`;
- installation always with a preview and a pinned version;
- a template cannot silently widen its own fence;
- no install script runs automatically;
- existing `hc` templates may be imported, but they start as untrusted and require review.

## 9. Permissions and human confirmations

### Important limit

sheeps' fence is an **orchestration policy**, not a sandbox. Because herdr-core runs commands with the user's access, an arbitrary shell can bypass simple rules.

For real isolation:

- container/devcontainer for untrusted code;
- a separate Unix user per agent on a server;
- a VM for higher-risk work;
- read-only mounts and restricted network when needed.

Without isolation, the interface must say **"trusted local session"**, not "secure".

### Fence profiles

| Profile | Allowed |
|---|---|
| `read` | Reading and allowlisted checks; no writes or external effects |
| `write` | Writes only in the pasture; no push, publish or deploy |
| `act` | `write` + allowlisted low-risk external actions |
| `unrestricted` | Outside the MVP; requires explicit confirmation and a strong warning |

### Mandatory gates

These can never become "always approve":

- merge, deploy and rollback;
- publish, send or share externally;
- pay or hire;
- delete sensitive data;
- `sudo`, global install or privilege escalation;
- create or change agent permissions;
- change one's own fence, template or routine to escape a gate.

Approval by default:

- one exact action, with exact values;
- short expiry;
- a change in branch, command, file or target invalidates the approval;
- reusable patterns only for a low-risk family, such as running tests or formatting inside the pasture;
- an agent does not approve another agent's gate;
- a child never inherits more permission than its parent;
- a refusal with its reason returns as context to the agent.

Each gate must record: who asked, who approved, the exact action, the reason, the expiry, the affected artifacts and the result.

## 10. Onboarding

> **Update of 25/11/2026:** the capataz-based flow described in [onboarding and capataz](onboarding-capataz.md) is the first post-MVP increment (phase F0). The MVP may use `sheep init --no-capataz` and keep the first `reviewer` sheep. All visible text and all user, bot, channel and pasture display names are lowercase; the default capataz is named `bento`. Broad mutations are released only after the phase F3 security/test gate.

Goal: **first useful result within 5 minutes**, without a cloud account.

1. **`sheep init` / `doctor`**
   - detects `hc`, Git, installed CLIs and isolation availability;
   - does not ask for an API key or open a browser.
2. **Choose an existing engine**
   - Claude Code, Codex or OpenCode;
   - if login is missing, it attaches to the terminal so the human can authenticate.
3. **Create a pasture**
   - usually the current repository.
4. **First sheep**
   - `reviewer` in `read` mode;
   - a small, real task: review the current diff.
5. **First artifact**
   - `review.md` with findings and evidence;
   - the shepherd learns `ls`, `result` and `attach`.
6. **First gate**
   - create `fixer`, fix, test and try to push;
   - learn to approve the exact action.
7. **Reuse**
   - save the role as a template;
   - optionally create a routine.

### Expected failures

- **`hc` missing:** a single install instruction, then run `doctor` again.
- **CLI not authenticated:** `waiting_input` state, no retry loop.
- **Machine offline:** nothing is transferred to another machine without consent.
- **Unknown state:** show the terminal; do not infer success.
- **Reboot:** show what was restored, what needs a manual resume and what failed.

## 11. MVP and success criteria

### Included

- Interactive TUI and CLI over herdr-core.
- Linux and macOS; SSH for remote machines.
- Flock, pastures, templates, attach and events.
- Three validated engines.
- Approvals, fence, grants and an auditable trail.
- Result contracts and checks.
- Five official templates.
- Local routines by schedule, without overlap.
- Human output, `--plain` and `--json`.

### Excluded

- web/chat interface;
- wiki, Drive and human collaboration;
- complex events/webhooks;
- managed cloud;
- open marketplace;
- Windows as a supported platform;
- an own sandbox;
- autonomy for production.

### MVP acceptance criteria

| Area | Proposed target |
|---|---|
| Activation | p50 to first artifact <= 5 min; p90 <= 10 min |
| Multi-agent | >= 60% create a second sheep in the first session |
| Result | >= 90% of completed runs have an artifact + checks |
| Security | 100% of high-risk actions blocked in E2E tests |
| Trust | No `unknown` run treated as success |
| Persistence | 100% of processes survive detach in the tested scenarios |
| Idempotency | Zero duplicate executions after a timeout or retry |
| Status | >= 95% accuracy on supported engines |
| Interruptions | >= 80% of gates show a clear action, reason and scope |
| Retention | >= 35% of active users in week 4 |
| Recurring use | >= 40% of weekly active users use a routine or multiple agents |

The numbers are **hypotheses to calibrate in beta**, not observed benchmarks.

## 12. Risks and pragmatic decisions

1. **Security:** the biggest risk is advertising "permissions" without real isolation. The fence must be described as a guardrail.
2. **State:** agent detection can be wrong; `unknown` must be conservative.
3. **Abstraction:** CLIs differ. `attach` and `hc` keep sheeps from becoming a closed harness.
4. **Excess confirmation:** too many gates destroy the value. Allow patterns only for low-risk actions.
5. **Scope:** resist turning the CLI into another team chat.
6. **Naming:** the metaphor should help explain states, not add vocabulary to every command.

**Recommended decision:** launch as a local, open-source and narrow CLI, which solves "several agents, one human queue, verifiable results" very well. Chat, cloud and collaboration come later, if the flock proves its value.
