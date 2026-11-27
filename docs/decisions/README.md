# Architecture decisions

This directory holds ADRs (Architecture Decision Records). In this phase, the decisions below are **proposed**, except the user's explicit requirements of 25/11/2026 (lowercase visible text and the default name `bento`), which already count as the defined direction.

## Process

Each ADR must contain:

1. title and stable ID;
2. status: `Proposed`, `Accepted`, `Superseded` or `Rejected`;
3. date and responsible authors;
4. context and constraints;
5. alternatives considered;
6. decision and rationale;
7. positive and negative consequences and risks;
8. review condition;
9. references and experiments that support the choice.

A recommendation becomes `Accepted` only after validation and explicit approval by the project owner.

## Proposed index

| ADR | Topic | Status | Source document |
|---|---|---|---|
| 001 | Integrate with `herdr-core`/`hc` | Proposed | [Engineering foundation](../engineering/foundation.md#14-initial-proposed-adrs) |
| 002 | Rust for the CLI and coordinator | Proposed | [Engineering foundation](../engineering/foundation.md#14-initial-proposed-adrs) |
| 003 | RPC on the hot path; CLI for attach | Proposed | [Engineering foundation](../engineering/foundation.md#14-initial-proposed-adrs) |
| 004 | SQLite WAL as its own state | Proposed | [Engineering foundation](../engineering/foundation.md#14-initial-proposed-adrs) |
| 005 | One single-writer coordinator per flock | Proposed | [Engineering foundation](../engineering/foundation.md#14-initial-proposed-adrs) |
| 006 | Strict TOML + JSON Schema | Proposed | [Engineering foundation](../engineering/foundation.md#14-initial-proposed-adrs) |
| 007 | JSONL subprocess plugins | Proposed | [Engineering foundation](../engineering/foundation.md#14-initial-proposed-adrs) |
| 008 | Secrets by reference in the keyring | Proposed | [Engineering foundation](../engineering/foundation.md#14-initial-proposed-adrs) |
| 009 | Signed release; core as separate dependency | Proposed | [Engineering foundation](../engineering/foundation.md#14-initial-proposed-adrs) |
| 010 | Compatibility by generation and tested matrix | Proposed | [Engineering foundation](../engineering/foundation.md#14-initial-proposed-adrs) |
| 011 | Normal CI on `instabox-medium` | Proposed | [Engineering foundation](../engineering/foundation.md#14-initial-proposed-adrs) |
| 012 | Native exception for macOS/Windows signing/smoke | Proposed — requires approval | [Engineering foundation](../engineering/foundation.md#15-pipelines-and-commands) |
| 013 | Ratatui + Crossterm for the interactive TUI | Proposed | [Engineering foundation](../engineering/foundation.md#14-initial-proposed-adrs) |
| 014 | `steward` role, privilege through scoped capabilities | Proposed | [capataz architecture](../architecture/capataz.md#15-adrs-propostos) |
| 015 | `ToolGateway` outside the sandbox; model without `HerdrClient` | Proposed | [capataz architecture](../architecture/capataz.md#15-adrs-propostos) |
| 016 | Intent ticket + plan frozen by hash | Proposed | [capataz architecture](../architecture/capataz.md#15-adrs-propostos) |
| 017 | Append-only chained audit, atomic with the outbox | Proposed | [capataz architecture](../architecture/capataz.md#15-adrs-propostos) |
| 018 | Classes `a0`–`a3`; `a3` with local step-up, never via a channel | Proposed | [capataz architecture](../architecture/capataz.md#15-adrs-propostos) |
| 019 | Capataz in a dedicated sandbox/Core | Proposed | [capataz architecture](../architecture/capataz.md#15-adrs-propostos) |
| 020 | Idempotent `operations` with `unknown` state and reconciliation | Proposed | [capataz architecture](../architecture/capataz.md#15-adrs-propostos) |
| 021 | Capataz as a sheep from the official template, not a new entity | Proposed | [Onboarding and capataz](../product/onboarding-capataz.md#2-what-bento-is-and-is-not) |
| 022 | Visible text and display names in lowercase; `bento` as default | Accepted — user requirement | [Onboarding and capataz](../product/onboarding-capataz.md#11-lowercase-rule) |
| 023 | Capataz release in phases F0–F3; broad mutations only after security/tests | Proposed | [capataz architecture](../architecture/capataz.md#13-fases-f0-f3-e-liberacao) |

## Product decisions not yet turned into ADRs

- binary name: `sheep` or `sheeps`;
- primary TUI: set by the user; patterns and feasibility still to detail;
- provider scope in the MVP;
- platforms supported in the first release;
- default isolation profile;
- project license;
- `workspace` as a separate entity (recommendation: no; use `pasture`);
- channels in the MVP, with the local slice of 5 channels;
- 7-day quarantine on `purge`;
- capataz in its own tab versus a drawer;
- a second human for `a3` in a solo install.

See [open questions](../open-questions.md).
