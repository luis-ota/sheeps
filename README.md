<p align="center">
  <img src="docs/assets/sheeps-banner.svg" width="100%" alt="sheeps — terminal control plane for autonomous agent flocks">
</p>

<p align="center">
  <strong>A terminal control plane for teams of autonomous agents.</strong>
</p>

<p align="center">
  <img src="https://img.shields.io/badge/release-v0.2.0-8BDDB5?style=for-the-badge" alt="Release: v0.2.0">
  <img src="https://img.shields.io/badge/core-herdr--core-FFF6D6?style=for-the-badge" alt="Core: herdr-core">
  <img src="https://img.shields.io/badge/stack-Rust-BEAAEB?style=for-the-badge" alt="Stack: Rust">
  <img src="https://img.shields.io/badge/license-Apache--2.0-92A491?style=for-the-badge" alt="License: Apache-2.0">
</p>

> **Project page (English and Portuguese):** https://luis-ota.github.io/sheeps/ (`/pt-br/` for Portuguese). It goes live only after the repository is made public and GitHub Pages is enabled.
>
> **Current phase:** `v0.2.0` local control plane. The `sheeps` binary ships the TUI, onboarding, durable memory, chat M0–M3, `agy` engine support, and the Codex/OpenAI account registry, deterministic admission and durable capacity-wait scheduler (all on `main`). **The browser, web-tools and server crates (`sheeps-browser`, `sheeps-web-tools`, `sheeps-server`) are not wired to the binary**: no `browser.*`, `web.*`, `search.*` or HTTP edge is reachable from `sheeps` today. The remaining product milestones are still proposals.

---

## 🐑 What is sheeps?

sheeps is a **terminal-first, local-first and policy-first** project for herding small flocks of autonomous agents.

[herdr-core](https://herdr.dev/core/) keeps the terminals and processes alive. sheeps adds the control layer:

- the identity and role of each sheep;
- pastures and permission fences;
- reproducible missions;
- human approvals;
- versionable memory;
- cost, audit and proof of work.

In the project's metaphor, bots are **sheep** and whoever runs the work is the **shepherd**.

## ✨ Differentiators

| Dimension | sheeps |
|---|---|
| Interface | Professional, interactive TUI; CLI/JSON for automation |
| Execution | Local and SSH via `herdr-core` |
| Models | Model-agnostic; uses the CLIs, ACP and tools the user chooses |
| Control | Explicit policy, auditable approvals and real isolation |
| Result | Output contract with summary, diff, logs and checks |
| Memory | Versionable, portable files |
| Cost | Observable per bot, mission and run |
| Cloud | Optional; not a requirement for the MVP |

## 🧱 Architecture at a glance

```text
TUI / CLI / JSON
        │
        ▼
sheeps control plane
bots · runs · queues · policies · approvals · memory · cost
        │
        ▼
HerdrPort
JSON-RPC · events · reconciliation · capabilities
        │
        ▼
herdr-core → holder → PTY → agent + child processes
        │
        ▼
Sandbox / VM / dedicated user / remote host
```

> **Herdr runs. sheeps decides, approves and records.**

## 🎯 MVP status

- [x] Interactive TUI with mouse and keyboard
- [x] Colored little sheep with identity and state
- [x] One validated provider adapter (`codex`, `opencode`, plus partial `agy`)
- [x] One Herdr terminal per run
- [x] SQLite WAL with durable queue and outbox
- [x] Allow/deny policy and human approval (opt-in chat action mediation)
- [ ] Artifacts, checks and audit trail (audit log shipped; chat `/diff` and `/checks` planned)
- [x] Basic memory and sheep templates (`bento` onboarding and durable memory)
- [ ] Local routines without overlap (`sheeps-server` not wired to binary)
- [x] JSON output for CI and automation

### First increment after the MVP: `capataz`

`capataz` is not a new kind of entity. It is a normal sheep, created from the official `capataz` template, with a fixed slot in the TUI, administration tools and its own conversation. It runs low-risk actions and **proposes** the rest: it never approves a gate, never widens its own fence and never deletes data on its own. The default name is `bento`, and all visible system text and all user, bot or channel names are lowercase.

The recommended delivery is incremental: **F0** shadow (read-only and plans), **F1** lifecycle, **F2** configuration and channels, **F3** grants and double confirmation. Broad mutations (`purge`, removing a pasture, issuing a grant, creating a sheep with an `act` fence) are released only after the security gate and tests.

- [Onboarding and capataz](docs/product/onboarding-capataz.md)
- [capataz architecture](docs/architecture/capataz.md)

## 🗺️ Research direction

| Stage | Focus |
|---|---|
| **1. Runtime** | Prove `hc`, status, events, reconciliation and recovery |
| **2. Product** | Settle personas, journeys, commands and MVP scope |
| **3. TUI** | Refine sidebar, composer, details, mouse and animation |
| **4. Security** | Validate isolation, approvals and secrets |
| **5. Engineering** | Confirm stack, repository, releases and compatibility |

## 📚 Documentation

| Document | Content | Status |
|---|---|---|
| [Research synthesis](docs/research/summary.md) | Conclusions and next steps | Consolidated |
| [Competitors](docs/research/competitors.md) | Market, gaps and positioning | Consolidated |
| [herdr-core](docs/research/herdr-core.md) | Capabilities and limits of the runtime | Consolidated |
| [TUI interaction](docs/research/tui-interaction.md) | Mouse, keyboard, resize and restore | Consolidated |
| [UX patterns](docs/research/tui-ux-patterns.md) | OpenCode and Herdr TUI | Consolidated |
| [Target architecture](docs/architecture/target.md) | Control plane, domain and security | Proposal |
| [Account routing architecture](docs/architecture/account-routing.md) | Same-CLI rotation and recovery architecture | Proposal |
| [Account routing implementation](docs/architecture/account-routing-implementation.md) | Registry, admission and capacity-wait contract | Implemented slice |
| [Product and MVP](docs/product/mvp.md) | Journeys, commands and criteria | Proposal |
| [Account routing product](docs/product/account-routing.md) | User guarantees, UX and milestones | Proposal |
| [TUI direction](docs/product/tui-direction.md) | Visuals, sheep, colors and animation | Requirement + study |
| [Canvas](docs/product/canvas.md) | Pasture view, sheep sprites and message pulses | Implemented |
| [Integrations](docs/product/integrations.md) | Detection, install/login checks and activation | Partial |
| [Onboarding and capataz](docs/product/onboarding-capataz.md) | First run, `bento`, permissions and phases | Proposal |
| [capataz architecture](docs/architecture/capataz.md) | Grants, intent, plans, audit and isolation | Proposal |
| [Engineering foundation](docs/engineering/foundation.md) | Stack, repository and quality | Proposal |
| [Bot chat plan](docs/engineering/bot-chat-plan.md) | M0–M3 merged; M4–M6 planned | Partial |
| [TUI performance](docs/engineering/tui-performance.md) | p99 targets and benchmarks | Measured |
| [Instabox workflow](docs/engineering/instabox.md) | Shared CI and local queue validation | Operational |
| [Engine `agy`](docs/engines/agy.md) | Detection, `sheeps chat --adapter agy` and scope | Partial |
| [Project page](docs/site.md) | Static site in `site/` and verification | Implemented |
| [Open questions](docs/open-questions.md) | Resolved choices and remaining open items | Living |
| [ADRs](docs/decisions/README.md) | Process and proposed decisions | Proposal |

## Account routing slice

The `codex` / `openai` account registry and durable capacity scheduler are
available on `main`:

```sh
sheeps accounts add --label primary --device-code --json
sheeps accounts add --label secondary --device-code --json
sheeps accounts check --all --json
sheeps pools inspect --json
```

See [the implementation contract](docs/architecture/account-routing-implementation.md)
for commands, persistence, security boundaries, and qualification gates. This
slice does not claim cross-account native session portability.

## Engines

`sheeps` runs a sheep on a local engine CLI. `agy` (Google Antigravity CLI) is
supported as an engine, with a partial scope: onboarding finds it and you choose
it explicitly, and `sheeps chat --adapter agy` starts it. sheeps never signs in to
it, never checks its login and never passes permission flags. Use the official
`agy` CLI to sign in. See [the agy engine note](docs/engines/agy.md) for what is
and is not supported, and for its provenance.

```sh
sheeps init --engine agy --json
sheeps bots add mimosa
sheeps chat --bot mimosa --adapter agy
```

## Sheep registry

A chat tile and its canvas pulses need a registered sheep. Register one from the
CLI; `sheeps chat` never registers a sheep itself:

```sh
sheeps bots add mimosa
sheeps chat --bot mimosa
sheeps bots list --all --json
sheeps bots archive mimosa
```

See [bot chat, §7.1](docs/product/bot-chat.md) and
[canvas, §5 and §9](docs/product/canvas.md) for the rules and what still emits no pulse.

## 🔐 Principles

1. **Local-first:** state and execution stay close to the user.
2. **Model-agnostic:** don't lock the user into one provider.
3. **Permission before autonomy:** deny by default.
4. **Reproducible missions:** inputs, steps, checkpoints and artifacts.
5. **Observable cost:** tokens, tools, duration and outcome.
6. **Human accountability:** critical decisions stay with people.
7. **Lowercase surface:** all visible text and all user, bot or channel names are lowercase; internal identifiers and opaque values do not change.

## 🚧 Out of scope for this phase

- public server, model hosting or managed cloud (`sheeps-server` exists as a crate but is not wired to the binary);
- model training or hosting;
- cloning a chat workspace;
- a generic bot marketplace;
- a graphical UI or mobile app;
- promises of a complete sandbox or absolute security.

## 📥 Clone

```bash
gh repo clone luis-ota/sheeps
cd sheeps
```

## Installation (`v0.2.0`)

### Binary installation (Linux x86_64)

Quick install for the latest published release (`v0.2.0`):

```sh
curl -fsSL https://raw.githubusercontent.com/luis-ota/sheeps/main/install.sh | sh
```

The installer fetches a **published, non-draft, stable** GitHub release (requiring the repository to be public for anonymous downloads; otherwise it exits with `no published release found`).
Current target: Linux x86_64.
Requirements: `curl`, `jq`, `tar`, `sha256sum`. The default destination is
`~/.local/bin` (no sudo); set `SHEEPS_INSTALL_DIR` to choose another directory.

Or inspect the installer before running it:

```sh
curl -fsSLo install.sh https://raw.githubusercontent.com/luis-ota/sheeps/main/install.sh
less install.sh
sh install.sh             # latest stable release
sh install.sh v0.2.0      # an explicit published version
sh install.sh --quiet     # no animation and no step lines
```

### Build from source

```sh
cargo build --release --locked -p sheeps
./target/release/sheeps --help
```

On an interactive terminal the installer shows a small animation while the
download and checksum run: the sheep, a few feature cards and a progress bar
with bytes, speed and ETA. Each card status describes the release being
installed: `in this release`, `experimental`, `planned` or `not wired yet`.
The ETA appears only when the archive size is known from the release metadata
(accepted only as a plain decimal with no leading zero and at most 15 digits)
and a speed has been measured; otherwise the bar shows progress with no number.
The animation draws only to stderr and reads no network data: its inputs are
the phase text, that validated size and the size of the local download file.
Speed uses `date +%s` (GNU, BSD and busybox); without it no speed or ETA is
shown. The animation stops before the install step and before any error
message is printed, and it restores the cursor on success, on error and on
Ctrl-C, SIGHUP or SIGTERM.

The animation is off when output is redirected or piped, when `TERM` is unset
or `dumb`, when the terminal is narrower than 70 columns, and when `NO_COLOR`,
`CI` or `SHEEPS_NO_ANIMATION` is set to any value. In a non-UTF-8 locale the
sheep and bars use ASCII. `--quiet` (alias `--no-animation`) turns it off
explicitly and also hides the step lines; errors and the result are still
printed.

The installer downloads the archive and `SHA256SUMS`, verifies the archive's
checksum, and only then extracts and installs the binary atomically. A checksum
detects corruption and mismatched files; it does not independently authenticate
the publisher. For manual verification, download the versioned archive and
`SHA256SUMS` from the release page and run `sha256sum -c SHA256SUMS` where they
are.

## 🔎 Evidence and uncertainty

The research uses official pages, documentation and public repositories consulted on **24/11/2026**. Claims about competitors are self-reported by their makers unless stated otherwise. Inferences and recommendations are labeled. Prices, beta features and usage limits must be revalidated before commercial or security decisions.
