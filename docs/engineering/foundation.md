# Sheeps engineering foundation

**Status:** research recommendation, not approved.
**Date:** 2026-11-24
**Scope:** stack, process architecture, persistence, distribution, quality, and repository structure. No code was created.

## 1. Executive recommendation

**Recommended stack:** Rust for the CLI and the coordinator; `herdr-core`/`hc` as the external runtime; local SQLite for state; plugins executed out of process; Bun/TypeScript only for plugins and auxiliary tooling.

- **Do not fork or embed `herdr-core`.** Build a specialized wrapper with an isolated `HerdrPort` layer.
- **Rust + Clap + Tokio + rusqlite**, in a small Cargo workspace.
- **Hybrid transport:** local JSON-RPC for control and events; the `hc` CLI for interactive attach, diagnostics, and interactive machine operations.
- **One single-writer coordinator per flock**, with SQLite WAL, outbox, and reconciliation.
- **TOML configuration**, strict and versioned.
- **Secrets by reference**, resolved in the system keyring; never in SQLite, the repository, or logs.
- **Extensibility through subprocesses**, with a versioned JSONL protocol.
- **Distribution with cargo-dist**, plus a **signed** update manifest; do not rely on SHA-256 alone.

Rust is the best choice if the goal is a native, durable, cross-platform product. **Go is the second strongest option**, especially if the team is Go-first. TypeScript/Bun is excellent for development speed and plugins, but less convincing as this product's main runtime.

## 2. What Herdr's public documentation allows

The working premise is that "herdr.dev as the core" means **`herdr-core` (`hc`)**, not the `herdr` TUI. They are related products with different APIs:

| Layer | Public evidence | Consequence for Sheeps |
|---|---|---|
| `herdr-core` / `hc` | Apache-2.0 open runtime; persistent terminals; OpenRPC API; SSH; events; documents | Natural base for a headless manager |
| `herdr` TUI | Rich client with workspaces, tabs, panes, agents, and plugins | Use only if the requirement is to integrate Herdr layouts/UI |
| Fork of the core | Legally possible, but requires maintaining PTY, holders, updates, and compatibility | Not recommended |

At the time of this analysis, the core release service publishes **`hc 0.1.22`, protocol generation 1**. The current schema has 36 methods and is explicitly marked as **preview, version 0.x**. [1][2][4]

Important facts:

- `hc schema` generates OpenRPC/JSON Schema from the installed binary.
- The protocol has JSON-RPC 2.0 in line mode and a framed mode for terminal streams.
- Events have a sequence, heartbeat, and snapshot recovery when there is a `missed`.
- `doc.get`/`doc.set` offers persistent JSON with optimistic versioning, a 1 MiB limit, and detectable conflicts.
- Remote machines use SSH; the local core aggregates terminals and events.
- Semantic status comes from the program via **OSC 7501**; the core does not guess state by reading the screen.
- Core updates preserve holders, but the release manifest is verified by SHA-256, **with no independent signature**. [3]

### Direct implications

1. Do not use the TUI schema as if it were the core schema.
2. Do not scrape the screen to determine success.
3. Do not use `hc` internal state as the Sheeps database.
4. Do not promise a sandbox: whoever accesses the core API has the access of the user running the core.
5. Negotiate capabilities at runtime, because the API is a preview and evolves quickly.
6. Prefer structured `argv` over `sh -c`: `hc` templates use a shell and, on Windows, require `sh` on `PATH`. [5]

## 3. Stack comparison

| Option | Strengths | Costs and risks | Verdict |
|---|---|---|---|
| **Rust** | Small binary; good performance; typed errors; mature Unix/named-pipe IPC; strong CLI ecosystem; same language as the core | Slower compilation; learning curve; bundled SQLite requires a C build; Apple/Windows distribution requires signing | **Recommended** |
| **Go** | Simple cross-compilation; static binary; concurrency; mature Cobra/Viper | SQLite requires `modernc.org/sqlite` or CGO; larger binaries; less expressiveness for complex state machines | Best alternative |
| **TypeScript + Bun** | Fast iteration; natural JSON; `Bun.sqlite`; standalone executable; plugin ecosystem | Larger binary; dependency on the Bun model; specific APIs; more attention to named pipes, signals, and update | Good for plugins; not the main runtime |
| **Fork/embed the core** | Full control; removes the external dependency | Maintains PTY, holders, SSH, updater, compatibility, and Herdr security | Not recommended |

Bun documents standalone compilation for Linux, macOS, and Windows, including cross-compilation. [8] That makes the option viable, but it does not remove the need for native tests or solve signing, permissions, and terminal integration.

Go is also technically sound: `GOOS`/`GOARCH` allow cross-compilation and Cobra provides a command tree, validation, and completions. [9] The choice between Rust and Go should depend more on the team than on a decisive performance advantage.

### Concrete Rust stack

Baseline observed on 2026-11-24:

- `clap 4.6.9` + `clap_complete 4.6.12`
- `tokio 1.54.1`
- `rusqlite 0.43.0` with `bundled`
- `rusqlite_migration 2.9.0`
- `directories 6.0.0`
- `schemars 1.2.3`
- `secrecy 0.10.3`
- `keyring 4.2.0`, using `keyring-core` and specific backends

These versions must be pinned after a spike; do not treat "latest" as a contract. [7][10][12]

### Concrete TUI stack

For the interactive surface defined by the user:

- `ratatui = "=0.30.2"` with the `crossterm` feature;
- `crossterm = "=0.29.0"` with the `events` feature;
- explicit mouse capture with an RAII guard;
- hit areas recalculated on every draw;
- gesture normalizer separated from the domain;
- double click implemented by the application, because Crossterm provides no native event;
- truecolor -> 256 -> ANSI -> `NO_COLOR` fallback.

Details, pitfalls, and sources: [TUI interaction study](../research/tui-interaction.md).

Avoid OpenSSL as a runtime dependency. The updater's HTTPS client must use **rustls**.

## 4. Recommended process architecture

```text
sheeps CLI
   │
   ├── state reads ─────────────────────► local SQLite
   │
   └── commands/events ──► local coordinator API
                                  │
                                  ├── Reconciler
                                  ├── Scheduler
                                  ├── Outbox
                                  ├── Policy/approvals
                                  ├── Plugin host
                                  │
                                  └── HerdrPort
                                         │
                                         ├── local hc JSON-RPC
                                         └── hc attach / machine login
```

### Responsibilities

**CLI**

- parsing, help, completions, JSON, and human rendering;
- never contains reconciliation rules;
- read commands may open SQLite read-only;
- mutations go through the coordinator to preserve the single-writer model.

**Coordinator (`sheeps serve`)**

- single owner of mutable state;
- subscribes to Herdr events, keeps an observed cache, and reconciles the desired state;
- runs schedules, retries, limits, and approvals;
- writes the transactional outbox;
- acquires an exclusive lock on the state directory; a second instance fails clearly.

**HerdrPort**

- hides JSON-RPC, sockets, machine names, and version differences;
- exposes domain operations: `spawn`, `send`, `read`, `wait`, `stop`, `subscribe`;
- keeps a CLI fallback for compatibility and debugging.

**SQLite**

- source of truth for wishes, specifications, runs, history, artifacts, and audit.

**Herdr**

- source of truth for live processes and terminals.

### Why a separate coordinator

`hc` manages terminals well, but it is not a job queue, bot scheduler, or policy engine. Sheeps needs:

- desired versus observed state;
- idempotent retries;
- concurrency limits;
- approvals;
- execution history;
- concurrent configuration updates.

A small coordinator is simpler than turning `hc` documents into a database.

For v1, the lifecycle can be:

- `sheeps serve --foreground` manually or inside an `hc` terminal;
- `sheeps up` starts the coordinator when needed;
- a native launchd/systemd/Windows Service only after platform tests.

If the coordinator dies, the bots keep running in `hc`; autonomy pauses and is reconciled when it returns.

## 5. CLI: recommended contract

> This contract uses `sheeps` as the binary. The product proposal uses `sheep` in the singular. The choice is still open; see [open questions](../open-questions.md).

### Main commands

```bash
sheeps init
sheeps doctor --json

sheeps template list
sheeps spawn reviewer --name api-review --task "Review the current diff"
sheeps run worker --task "Generate report" --wait

sheeps list --json
sheeps inspect api-review --json
sheeps logs api-review --follow
sheeps attach api-review
sheeps tell api-review "Consider the tests as well"
sheeps stop api-review

sheeps events --follow --json
sheeps watch

sheeps config validate
sheeps config show --origin
sheeps secret set OPENAI_API_KEY

sheeps serve --foreground
sheeps completion bash|zsh|fish|powershell|elvish
sheeps update check
sheeps update apply
```

### Mapping to Herdr

| Sheeps command | Main operation |
|---|---|
| `spawn` | `terminal.run` with `argv`, labels, and `run_id` |
| `tell` | `terminal.send` |
| `logs` | `terminal.read` |
| `attach` | `hc attach`, inheriting stdio |
| `stop` | interrupt followed by a staged kill |
| `events` | `events.subscribe` |
| `inspect` | `terminal.get` + persisted state |

### Interface rules

- TTY: human table. Pipe: JSON.
- `--json` always forces JSON.
- Errors include `code`, `message`, `hint`, `retryable`, and `request_id`.
- Suggested codes: `0` success, `2` usage, `3` dependency/incompatibility, `4` not found, `5` policy denied, `6` conflict, `130` interrupted.
- No prompt when there is no TTY.
- `--yes` required for destructive actions in automation.
- Respect `NO_COLOR`.
- Do not print terminal content by default in `list`/`status`.
- `done` or `idle` **do not mean success**. Success requires an exit code, a validated artifact, or an explicit policy.

## 6. Persistence and autonomy

### Initial data model

```text
bots
runs
run_events
tasks
outbox
leases
artifacts
secret_refs
plugin_installs
settings
```

Important fields in `runs`:

- `run_id` ULID;
- `bot_id`;
- spec hash;
- `core_id`, `machine_id`, terminal address;
- desired and observed state;
- attempt, timestamps, exit code, and error;
- idempotency key.

### SQLite

- WAL, `foreign_keys=ON`, `busy_timeout`.
- `synchronous=FULL` to simplify outbox durability.
- Atomic migrations with `user_version`.
- One writer per flock.
- Back up through the SQLite backup API; never copy only the main file separately from the WAL.
- WAL does not work on network filesystems. [11]

Current SQLite documentation records a WAL-reset bug fixed in version **3.51.3**. Require bundled SQLite at or above that version and check the version in CI. [11]

### Source of truth

| Data | Authority |
|---|---|
| Live process/terminal | `hc` |
| Desired specification | TOML files + SQLite |
| History and policies | SQLite |
| Secrets | OS keyring |
| Small coordination between agents | `hc doc.*`, optional |

### Reconciliation

1. Subscribe to events before reading a snapshot.
2. Recognize `core_id` and reset the cursor when the core restarts.
3. On `missed`, drop the cache and reconcile from the snapshot.
4. Never automatically repeat an action after a timeout without inspecting the terminal.
5. Use `sheeps.herd`, `sheeps.bot`, `sheeps.run` labels; do not infer ownership by name.
6. Persist permanent core and machine IDs, not just local aliases.
7. The outbox is **at-least-once**; external effects require idempotency.

`hc run --keep` recovers a lost program with a new shell and **never repeats the original command**. Do not use it as a retry mechanism. [5]

### Multi-machine

- v1: one coordinator per flock; `hc` aggregates machines over SSH.
- Do not distribute SQLite WAL across hosts.
- If the coordinator runs on a laptop, remote autonomy stops when the laptop sleeps.
- For 24/7 operation, run the coordinator on an always-on host.
- Multiple coordinators for the same flock require leases and fencing; avoid initially.

## 7. Cross-platform

The initial matrix must follow the core:

- Linux x86_64 and aarch64;
- macOS x86_64 and aarch64;
- Windows x86_64.

Do not announce native Windows ARM64 while `hc` does not publish that target.

Decisions:

- Unix domain socket on Unix; named pipe on Windows.
- `directories` for native paths.
- Never assume `/tmp`, POSIX signals, or `sh`.
- Pass commands as `argv`.
- Delegate attach to `hc attach`.
- Test paths with spaces, Unicode, CRLF, PowerShell, and a terminal without a TTY.
- Linux: prefer musl for the main binary; offer glibc if there is demand.
- macOS: Developer ID signing and notarization.
- Windows: Authenticode.

## 8. Configuration

### 8.1 Layout

- Global: `$XDG_CONFIG_HOME/sheeps/config.toml` on Linux; native paths via `directories` on macOS/Windows.
- State: `$XDG_STATE_HOME/sheeps/<herd>/state.sqlite3`.
- Runtime: private socket/pipe per flock.
- Project: `sheeps.toml`, `bots/*.toml`, `prompts/*.md`.

### 8.2 Precedence

```text
CLI > environment > project > global configuration > defaults
```

Rules:

- `schema_version` is mandatory.
- `deny_unknown_fields`.
- Validation with no side effects.
- JSON Schema generated from the Rust types.
- `config show --origin` shows the origin of each value, without secrets.
- No remote includes in v1.
- Secrets never live in TOML; only references.

Conceptual example:

```toml
schema_version = 1

[herdr]
session = "default"
minimum_core_version = "0.1.22"

[coordinator]
max_concurrent_bots = 8
restart_backoff_seconds = [5, 15, 60]

[secrets]
provider = "system-keyring"

[updates]
channel = "stable"
```

### 8.3 Model routing

Bento, the capataz sheep, runs on a **main-brain CLI**: an agent CLI installed on the machine that executes the conversation turn and calls the typed tools. The CLI is a configuration value, not a hard-coded integration, and so is the model behind it.

Minimum configuration:

```toml
[brain]
cli = "opencode"             # main-brain CLI that runs Bento
simple_model = "..."         # cheap model: classification, short answers, summaries
medium_model = "..."         # everyday work: reading state, drafting a plan
complex_model = "..."        # planning, large diffs, risky reviews, multi-workspace reasoning
fallback_cli = "codex"       # used only when the primary CLI is unavailable

[brain.routing]
simple_max_input_tokens = 8000
complex_min_plan_steps = 4
audit = true                 # default and not disableable for a3-adjacent work
```

Semantics:

- `simple_model`, `medium_model`, and `complex_model` are model ids resolved inside the catalog of the selected CLI; the onboarding screen and `sheep capataz models` label them `simple`, `medium`, and `complex`;
- `fallback_cli` is a second supported CLI with its own model catalog; it is optional, but if set it must be installed and authenticated;
- a missing or invalid model fails validation, it is not silently replaced;
- a per-sheep `bots/<name>.toml` may set `cli`, `model`, and the same three tier keys, so each sheep can run on a different CLI and model;
- the coordinator resolves the effective configuration per run and records it; the model never chooses its own tier.

**Complexity router.** A deterministic classifier picks the tier from observable signals, never from model output: input size, number of tool calls, plan steps, files touched, diff size, workspaces involved, retry count, and whether the turn may end in `a2`/`a3`. The classification and its signals are recorded before the CLI is spawned. The router is a pure function in `sheeps-core`, unit-tested without network access.

**Fallback.** The fallback chain is tried only on an explicit trigger: provider error, authentication failure, quota or rate limit, timeout, missing binary, or a capability/model mismatch. Each attempt records `cli`, `model`, trigger, and outcome. The chain is bounded (primary + `fallback_cli`), and exhausting it fails the run closed. Fallback never changes the fence, grant, approval class, or budget of the operation; it only changes which engine drafts the plan or answer, so a fallback cannot be used to bypass a gate.

**Authenticated CLI detection without leaking secrets.** `doctor` probes each candidate CLI with `--version` and a non-interactive auth check under a short timeout. It reads only: presence, version, protocol generation, authentication boolean, and the model catalog summary. It never reads token files, keychains, environment contents, session transcripts, or prompts, and it never prints a secret. Engine credentials stay in the engine's own store. Detection results are cached with a timestamp and a config hash so a stale result is visible.

**Capability and model validation.** A supported-engine registry lists, per CLI version, the capabilities the router may rely on: tool calling, streaming, image input, MCP, context length, and the model catalog. Before spawning, the coordinator checks that the chosen model exists, that it supports the capabilities the turn needs (Bento requires tool calling), and that the CLI generation is compatible with the adapter. Failure is `E_CAPABILITY`, `E_MODEL_UNSUPPORTED`, `E_CLI_UNAUTHENTICATED`, or `E_CLI_UNAVAILABLE`; the run is refused, not retried with a guess.

**Routing audit.** Every Bento turn and every sheep run records a `routing` event: tier, router signals and score, chosen `cli`/`model`, fallback attempts and triggers, detection snapshot hash, and config version. It contains ids, counts, and hashes, never prompt text, file content, or secret values. The receipt shows one line when a fallback or a downgrade happened (`routed complex -> simple: primary CLI hit quota`).

**Cost.** Budget is checked before each model call, including fallback calls; the sum of attempts counts against the same run budget.

## 9. Extensibility

### Alternatives

1. **Adapters compiled into Rust:** safe and fast, but require a release.
2. **Dynamic libraries:** flexible, but fragile ABI and unsafe code in-process.
3. **Subprocesses with a versioned protocol:** crash isolation, language freedom, independent updates.

**Recommendation: subprocesses.** The Herdr TUI itself already adopts plugins executed out of process and states that the implementation language belongs to the plugin. [6]

### Initial protocol

- `sheeps-plugin.toml` manifest;
- JSONL on stdin/stdout, one request per invocation;
- `describe` and `handle_event` operations;
- timeout, output limit, and stable error codes;
- plugins disabled by default;
- installation with an allowlist and digest;
- Bun/TypeScript for the SDK and examples.

`hc` templates can be imported, but they are shell commands and instructions; **they are neither isolation nor a permission system**. [5]

Declarative capabilities are guardrails, not a sandbox. A malicious plugin still runs as the Sheeps user.

## 10. Secrets and security

The `hc` security document is explicit: the core runs commands with the user account, is not a sandbox or permission broker; `HC_SESSION` sessions are not security boundaries; state is not encrypted and may contain secrets in screens and histories. [3]

### Sheeps policy

- references such as `secret://OPENAI_API_KEY`;
- `keyring-core` with Keychain, Credential Manager, and Secret Service;
- no silent fallback to a plain-text file;
- headless: an environment variable only as explicit opt-in;
- `SecretString`/`secrecy` and zeroization;
- redaction in logs, errors, events, and artifacts;
- `0700` directories and `0600` files on Unix; user-restricted ACL on Windows;
- terminal history disabled by default;
- no telemetry by default;
- no secret in `argv`;
- shell commands only with opt-in and a warning.

### Unavoidable limit

Once a secret is injected into a bot's environment, the bot can read it. For untrusted bots:

- a separate OS user;
- a container or VM;
- a dedicated core/session;
- minimal credentials per host.

An isolated `HC_SESSION` does not replace those barriers.

## 11. Update and distribution

### Core dependency

It is recommended **not to embed `hc` initially**:

- `sheeps doctor` checks version, generation, methods, and features;
- explicit initial support for `0.1.22` and for the most recent version tested in the release;
- a different protocol generation is an error;
- optional methods are detected at runtime;
- core updates remain `hc update`, under user control.

An offline bundle signed by Sheeps can be offered later. In that case, the hash of the included `hc` becomes covered by the Sheeps signature, but licenses and native signatures must be preserved.

### Sheeps update

`cargo-dist` generates artifacts, installers, checksums, SBOM, and attestations, but the default updater is experimental and the documentation does not establish an independent signature as a requirement. [13]

Recommendation:

1. canonical manifest with version, target, URL, SHA-256, core requirements, and timestamp;
2. **minisign/Ed25519** signature, with the public key embedded;
3. verification before downloading and after the download;
4. anti-rollback by version and timestamp;
5. atomic swap, backup of the previous binary, and rollback;
6. explicit downgrade only;
7. Homebrew/Scoop/etc. installs disable self-update.

GitHub Artifact Attestations/Sigstore complement this with provenance and a transparency log, but they do not guarantee that the artifact is safe. [14]

### Channels

Initial phase:

- GitHub Releases;
- shell and PowerShell installers;
- Linux musl binaries;
- signed/notarized macOS;
- signed Windows;
- checksums, signature, SBOM, and attestations.

Later: Homebrew, Scoop/winget, Nix/AUR on demand.

## 12. Quality, tests, and observability

### Mandatory tests

- unit tests for the state machine, policies, and reconciliation;
- property tests for idempotency and convergence;
- contract tests with real `hc 0.1.22` in temporary XDG directories;
- JSON-RPC fixtures for future responses and unknown fields;
- simulation of `missed`, core restart, SSH reconnection, and coordinator failure;
- crash tests in every outbox phase;
- tests for disk full, permissions, and SQLite corruption;
- fuzzing of the JSONL parser and configuration;
- tests that secrets never appear in logs;
- snapshot tests of help, errors, and JSON;
- native smoke tests on Linux, macOS, and Windows;
- model-router tests: deterministic tier selection for the same signals, per-sheep override precedence, and a property test that routing never widens a fence or an approval class;
- fallback tests with fake CLI fixtures for the triggers in section 8.3 (error, auth failure, quota/rate limit, timeout, missing binary, capability mismatch), including chain exhaustion failing closed;
- CLI detection tests that assert only presence/version/auth/catalog are read, with zero network calls, zero secret reads, and no secret value in any output;
- capability tests: an unknown model, a model without tool calling, or an incompatible protocol generation fails before spawn with a stable error;
- routing-audit tests: every attempt produces a `routing` event with tier, signals, `cli`, `model`, trigger, detection snapshot, and config version, and no prompt content or secret.

Tools:

- `cargo nextest`;
- `clippy -D warnings`;
- `cargo deny`;
- `cargo audit`;
- `cargo fuzz`;
- `trycmd`/`snapbox`;
- `cargo mutants` optional for the reconciler. [15]

### Initial targets, not facts

- `sheeps list --json` with p95 under 150 ms, excluding core cold start.
- Reconciliation of 100 bots in under 1 second.
- No silent event loss.
- No blind retry after a timeout.
- No secret in Sheeps' own persistence.
- 100% of Bento turns and sheep runs carry a routing record.

### Observability

- structured `tracing`.
- Local logs with rotation.
- Domain events persisted.
- `doctor --json` with versions, paths, permissions, and capabilities.
- Metrics only if there is a service mode; no external sending by default.

## 13. Proposed directory tree

```text
sheeps/
├── Cargo.toml
├── Cargo.lock
├── rust-toolchain.toml
├── deny.toml
├── justfile
├── dist-workspace.toml
├── README.md
├── LICENSE-APACHE-2.0
├── NOTICE
├── crates/
│   ├── sheeps/
│   │   └── src/
│   │       ├── main.rs
│   │       ├── cli/
│   │       ├── commands/
│   │       ├── render/
│   │       └── service.rs
│   ├── sheeps-core/
│   │   └── src/
│   │       ├── model/
│   │       ├── reconcile/
│   │       ├── scheduler/
│   │       ├── policy/
│   │       ├── routing/
│   │       ├── events/
│   │       ├── plugin/
│   │       └── error.rs
│   ├── sheeps-herdr/
│   │   └── src/
│   │       ├── client.rs
│   │       ├── transport/
│   │       ├── rpc/
│   │       ├── schema/
│   │       └── capabilities.rs
│   └── sheeps-store/
│       └── src/
│           ├── lib.rs
│           ├── migrations/
│           ├── repositories/
│           └── backup.rs
├── schemas/
│   ├── config.schema.json
│   ├── bot.schema.json
│   └── plugin.schema.json
├── templates/
│   ├── worker.md
│   └── reviewer.md
├── extensions/
│   └── hello-world/
├── tests/
│   ├── contract/
│   ├── e2e/
│   ├── fixtures/herdr/0.1.22/
│   └── fixtures/cli/          # fake engines for routing and fallback tests
├── docs/
│   ├── adr/
│   ├── architecture.md
│   ├── cli.md
│   ├── security.md
│   └── compatibility.md
├── scripts/
└── .github/
    └── workflows/
        ├── ci.yml
        ├── compatibility.yml
        ├── security.yml
        └── release.yml
```

`sheeps-core` must not depend on `sheeps-herdr` or `sheeps-store`; the composition root lives in the binary.

## 14. Initial proposed ADRs

| ADR | Proposed decision | Rejected alternative |
|---|---|---|
| 001 | Integrate with `herdr-core`/`hc` | Forking the core or coupling to the TUI |
| 002 | Rust for the CLI and coordinator | Go or TypeScript/Bun |
| 003 | RPC on the hot path; CLI for attach and interactive operations | CLI only, or implementing the framed terminal protocol |
| 004 | SQLite WAL as Sheeps' own state | Using `hc` documents or Postgres |
| 005 | One single-writer coordinator per flock | Multiple/distributed writers |
| 006 | Strict TOML + JSON Schema | YAML or imperative configuration |
| 007 | JSONL subprocess plugins | Shared libraries or compiled plugins |
| 008 | Secrets by reference in the keyring | Persistent `.env` file |
| 009 | Signed release; core as a separate dependency | Auto-update based only on checksum |
| 010 | Compatibility by generation, methods, and a tested matrix | Trusting 0.x semver |
| 011 | Normal CI on `instabox-medium` | `ubuntu-latest` |
| 012 | Native exception only for macOS/Windows signing and smoke | Pretending a Linux runner tests those OSes |
| 013 | Ratatui 0.30.2 + Crossterm 0.29.0 for the TUI | Another TUI framework or ad hoc mouse capture |
| 026 | Complexity-based model routing with `simple_model`/`medium_model`/`complex_model`, per-sheep CLI/model overrides, validated `fallback_cli`, and a routing audit event | A single fixed model, silent fallback, or model-chosen tiers |

ADRs 014–025 are proposed in the [capataz architecture](../architecture/capataz.md). Each ADR must record context, decision, alternatives, consequences, date, and review condition. See the [decision index](../decisions/README.md).

## 15. Pipelines and commands

### Normal CI

All jobs must use `runs-on: instabox-medium`, per the personal rule and the InstaBox documentation. The free plan accepts only that size. [16]

Jobs:

1. **quality**
   ```bash
   cargo fmt --all -- --check
   cargo clippy --workspace --all-targets --all-features -- -D warnings
   cargo nextest run --workspace --all-features
   cargo test --doc --workspace
   ```

2. **supply-chain**
   ```bash
   cargo deny check advisories bans licenses sources
   cargo audit
   ```

3. **contract**
   - install the `hc 0.1.22` fixture;
   - create a scratch `HOME`, XDG, and session;
   - validate schema, events, reconciliation, and delegated attach.

4. **cross-check**
   - compile/check additional targets when the toolchains allow it;
   - do not treat `cargo check` as equivalent to a native test.

5. **release-dry-run**
   - `cargo dist plan`;
   - generate installers and artifacts without publishing;
   - validate checksums, signature, SBOM, and Linux smoke.

### Release

- tag `v*`;
- build and publish as a draft;
- sign the manifest and the artifacts;
- GitHub attestations;
- smoke test in a clean environment;
- manual approval before promoting.

### Important runner limitation

`instabox-medium` is Ubuntu. It does not run macOS or Windows natively. There are two options:

1. **Keep the strict rule:** cross-compile and test macOS/Windows manually; do not declare stable support until that happens.
2. **Approve a small exception:** `macos-latest`/`windows-latest` jobs only for signing, notarization, and native smoke.

Recommendation: option 2 for releases, keeping **all PR CI on InstaBox**. Because it involves the zero-cost rule, the exception needs explicit approval.

For a local CLI, there is no reason to publish a GHCR image or use Coolify. The right channel is GitHub Releases and packages.

### Development commands

```bash
just check
just test
just contract
just compat
just fuzz-smoke
just release-check

cargo run -p sheeps -- doctor --json
cargo run -p sheeps -- config validate
cargo run -p sheeps -- completion zsh
```

## 16. Risks that must become gates

- **Core API preview:** if generation 2 appears, the adapter needs explicit work.
- **Missing status:** agents without OSC 7501 stay `unknown`; do not treat silence as success.
- **External effects:** exactly-once is impossible; every relevant action needs idempotency.
- **Untrusted bots:** without an external sandbox, the keyring does not protect the bot's secret.
- **Apple/Windows:** without signing and a native smoke test, distribution must be marked as preview.
- **Core dependency:** if installing `hc` makes the product hard to adopt, re-evaluate a signed bundle.
- **Weak routing:** a misclassified tier sends hard work to a cheap model; keep thresholds versioned, measure outcomes, and allow an explicit human override per sheep.
- **Fallback drift:** `fallback_cli` may lag in version or model catalog; validate capabilities on every switch, and fail closed instead of guessing.
- **Detection leakage:** a CLI probe that reads token files or environment dumps turns `doctor` into a secret-exposure path; keep the probe allowlisted and test it.

## 17. Sources

All accessed on **2026-11-24**, unless noted otherwise:

1. Herdr Core, README, and product page: <https://herdr.dev/core> — <https://github.com/herdrdev/herdr-core>
2. Core API and OpenRPC schema: <https://github.com/herdrdev/herdr-core/blob/master/schema/README.md> — <https://raw.githubusercontent.com/herdrdev/herdr-core/master/schema/hc.openrpc.json>
3. Core security: <https://github.com/herdrdev/herdr-core/blob/master/docs/security.md>
4. `0.1.22` changelog, published on **2026-11-22**, and current manifest: <https://raw.githubusercontent.com/herdrdev/herdr-core/master/CHANGELOG.md> — <https://releases.herdr.dev/core/latest.json>
5. Commands, templates, and machines: <https://raw.githubusercontent.com/herdrdev/herdr-core/master/docs/commands.md> — <https://raw.githubusercontent.com/herdrdev/herdr-core/master/docs/templates.md> — <https://raw.githubusercontent.com/herdrdev/herdr-core/master/docs/machines.md>
6. Herdr TUI `v0.9.5`, published on **2026-10-14**: <https://github.com/herdrdev/herdr/releases/tag/v0.9.5> — <https://herdr.dev/docs/socket-api> — <https://herdr.dev/docs/session-state>
7. Clap `4.6.9`, docs from **2026-11-20**: <https://docs.rs/clap/4.6.9/clap/>; Clap Complete `4.6.12`: <https://docs.rs/clap_complete/4.6.12/clap_complete/>
8. Bun, executable documentation at tag `v1.4.2`: <https://github.com/oven-sh/bun/blob/bun-v1.4.2/docs/bundler/executables.mdx>
9. Cobra and Go cross-compilation: <https://cobra.dev/> — <https://go.dev/doc/install/source#environment>
10. Rusqlite `0.43.0`, docs from **2026-11-15**: <https://docs.rs/rusqlite/0.43.0/rusqlite/>; migrations `2.9.0`: <https://docs.rs/rusqlite_migration/2.9.0/rusqlite_migration/>
11. SQLite WAL, updated on **2026-08-25**: <https://www.sqlite.org/wal.html>
12. Directories, Tokio, keyring, secrecy, and schemars: <https://docs.rs/directories/6.0.0/directories/> — <https://docs.rs/tokio/1.54.1/tokio/> — <https://docs.rs/keyring/4.2.0/keyring/> — <https://docs.rs/secrecy/0.10.3/secrecy/> — <https://docs.rs/schemars/1.2.3/schemars/>
13. cargo-dist `0.33.1`, release of **2026-10-21**, checksums, updater, and attestations: <https://github.com/axodotdev/cargo-dist/releases/tag/v0.33.1> — <https://axodotdev.github.io/cargo-dist/book/artifacts/checksums.html> — <https://axodotdev.github.io/cargo-dist/book/installers/updater.html>
14. GitHub Artifact Attestations and the Sigstore security model: <https://docs.github.com/en/actions/concepts/security/artifact-attestations> — <https://docs.sigstore.dev/about/security/>
15. cargo-deny and cargo-nextest: <https://embarkstudios.github.io/cargo-deny/> — <https://nexte.st>
16. InstaBox CI: <https://instabox.sh/docs/ci>; corresponding local rule: `~/.agents/INFRA.md`, state of **2026-11-15**.
