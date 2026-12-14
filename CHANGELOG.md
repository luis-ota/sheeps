# Changelog

All notable changes intended for users should be recorded here. Entries under
Unreleased are not shipped yet. Anything the docs call a proposal is not a
shipped feature, and an entry here describes only behavior the code has.

## Unreleased

## [0.3.0] - 2026-12-14

### Added

- Full local control plane wiring all 9 workspace crates into `sheeps` (`sheeps-core`, `sheeps-store`, `sheeps-herdr`, `sheeps-browser`, `sheeps-web-tools`, `sheeps-server`, `sheeps-tools-contracts`, `sheeps-chat-proof`, and `sheeps`), verified end-to-end across 1,539 workspace tests.
- CLI & HTTP edge (`sheeps serve`, `sheeps automation`, `sheeps send`, `sheeps runs`): loopback REST/SSE run API with idempotency, cancellation (`202 Accepted`), SSE resume, and runtime reconciliation.
- Browser & web tools (`sheeps browser`, `sheeps web`): persistent/isolated browser profiles, tainted-URL enforcement, durable approval/audit gates, and local egress-checked web search/fetch composition.
- Schedules, plugins, secrets, config & grants (`sheeps schedule`, `sheeps plugin`, `sheeps secret`, `sheeps config`, `sheeps grants`): non-overlapping local routines, 5-layer configuration with settings routing, grant mediation, and offline expiry checks.
- Capataz & memory (`sheeps capataz`, `sheeps memory`): F0–F3 policy model, evaluator, model router, purge/curator, and SQLite migrations `0016`–`0018` with boot I1–I10 reconciliation.
- Bot Chat M0–M6 & TUI/Canvas: `HerdrRuntime` mouse/resize/approval gates, CJK-safe canvas pastures and message pulses, Capataz/Accounts/Memory panels, and `pty_mouse_smoke` + `e2e_chat_tui` PTY suites.
- Account Routing M5 & diagnostics: `fallback_cli` routing, portable resume, coordinator handle, and full `sheeps doctor --json` checks.

## [0.2.0] - 2026-12-08

### Added

- `agy` (Google Antigravity CLI) is a supported engine id, with partial scope.
  Detection finds it on `PATH` in a trusted directory and lists it as installed
  with its login **not checked**: it is never reported as signed in or signed out,
  it is never executed during detection (no version probe, no login, model or
  network call), and it is never recommended or chosen automatically.
- Onboarding offers `agy` after the verified engines, and `sheeps init --engine
  agy` (or `SHEEPS_ENGINE=agy`) selects it explicitly. The config records
  `login_unchecked = true` in its detection summary.
- `sheeps chat --adapter agy` with no command after `--` starts the `agy` binary
  in the chat terminal. No permission or mode flag is added. An explicit command
  still wins, and other adapters keep the `opencode` default.
- `sheeps init --json` reports an engine with an unchecked login as
  `"status": "login_not_checked"` and `"login_unchecked": true`.
- Documentation: [the agy engine note](docs/engines/agy.md) lists what is and is
  not supported, the official sign-in path and the provenance of the binary.
- Onboarding Codex team brain: conversational team drafting via bounded
  read-only `codex exec`, model cache tier suggestions, `recommended_tools`
  validation, and hardware bar cursor polish.

### Fixed

- `sheeps-herdr`: fixed event subscription, stdio, and chat handling edge cases.
- `sheeps-store`: added explicit corrupt-row reporting instead of silent skips.
- `sheeps-server`: fixed auth, retry, and graceful shutdown handling (crate
  remains unwired from the `sheeps` binary).
- TUI: fixed continuous multi-event mouse drag, approval modal mouse buttons,
  `Home` scrollback-to-top, and `sheeps doctor` non-zero exit codes on failure.
- `install.sh`: allowed release tarballs containing `sheeps` plus optional
  `LICENSE` and `README.md` matching `scripts/package-linux.sh`.
- `site/`: responsive topbar wrapping at 651–800px, compact mobile 2-row header,
  `.security` grid alignment, copy button, and `v0.2.0` release instructions.

## [0.1.0] - 2026-11-29

First tagged release. It is a Linux x86_64 binary built from source in this
repository. The release workflow creates a draft that the owner checks and
publishes by hand, and no other platform is built.

### Added

- Terminal UI (`sheeps`, or `sheeps tui`) with a first-run screen and the
  onboarding flow (`sheeps onboarding`). Onboarding detects the local engine and
  writes a read-only `bento` config after one confirmation.
- `bento` is the default name of that config, and `capataz` is the foreman
  sheep id shown in the message feed. The capataz's grants and plans are still a
  proposal, not shipped behavior.
- Flock chat (`sheeps chat`) over the durable store, with `--bot` naming a
  sheep. Action mediation is opt-in and denies by default: an allowlist passed
  with `--action-policy` is confirmed only inside the chat TUI and recorded in a
  durable audit log.
- Account and pool commands (`sheeps accounts`, `sheeps pools`): the account
  registry, Codex enrollment, quota probing and capacity coordination.
- Integrations screen in the TUI, and the `sheeps integrations` command.
- Canvas with a message feed, and a bridge from chat to canvas through
  `sheeps bots add|list|archive`. A chat opened with a registered `--bot` name
  gets a canvas identity and pulses; archiving keeps existing pins.
- Startup intro on the TUI, skipped with the global `--no-intro` flag.
- Animated installer on interactive terminals: download progress with bytes,
  speed and ETA, and feature cards with their real status. `--quiet` and
  `--no-animation` turn it off.
- Name rule for `sheeps bots add`: a name is refused when it is empty, longer
  than 200 bytes, padded with spaces, contains a control or invisible character,
  contains whitespace other than the space (U+2028, U+2029, no-break space), or
  parses as a bot id. It must be in Unicode NFC and NFKC form (decomposed
  accents, fullwidth letters, ordinal and long-s forms are refused). It must use
  one script of Latin, Greek or Cyrillic, with digits, space, `-`, `_` and `.`
  as common characters, so a Cyrillic `а` in a Latin word is refused. Marks must
  follow a letter, at most two per letter, and the overlay marks U+0334 to U+0338
  are refused. Names are unique across active and archived bots.
- Lowercase CLI messages: errors and status lines are written in lowercase.
- Workspace quality checks in CI: formatting, Clippy with warnings denied, tests,
  installer and packaging checks, and workflow lint.

### Upgrade notes

- The store migrates to schema 14 the first time this version opens it. A binary
  older than 0.1.0 refuses to open a schema 14 store, so the upgrade is one way
  for that store.
- A backup made at schema 13 cannot be restored by 0.1.0, which restores only the
  schema it supports. Keep such a backup only for reference, and take a new one
  with 0.1.0 after the upgrade.
- The `sheeps` binary does not include the web tools, the browser runtime or the
  automation server. Those crates are not linked into this release.
