# Open questions

These choices still depend on technical validation, team preference or an explicit decision by the user. Items marked **defined by the user** already have a direction but may still need specification. The other recommendations are not approved.

## Defined by the user on 25/11/2026

- **visible text casing:** all system text and every display name of a user, bot, channel and pasture is lowercase. Internal identifiers (`capataz`, `steward`, `bot_id`, ULIDs), JSON keys and opaque values do not change.
- **default capataz name:** `bento`, lowercase and editable; `sheep capataz rename "x"` preserves history.
- **product examples:** commands, messages, cards and gates appear in lowercase.

## Questions

Questions 1–5, 8–10, 13, and 15–16 are **decided** in the shipped `v0.2.0` workspace; the remaining items stay open for post-MVP or F0–F3 phases.

| # | Question | Options | Decision / Recommendation | Why it matters | How to decide |
|---|---|---|---|---|---|
| 1 | Binary name | `sheep`, `sheeps` | **Decided: `sheeps`** | Matches repository and shipped CLI (`sheeps tui`, `sheeps chat`) | Shipped in `v0.1.0` |
| 2 | Primary surface | TUI-first; CLI-first | **Decided: TUI-first** | Interactive TUI with full mouse and keyboard interaction; CLI/JSON for automation | Shipped in `v0.1.0`; see [TUI direction](product/tui-direction.md) |
| 3 | Main stack | Rust; Go; TypeScript/Bun | **Decided: Rust + SQLite WAL** | Native binary, IPC and robustness for a durable coordinator | Shipped in `crates/` (`sheeps-store`) |
| 4 | Providers in the MVP | One adapter; three engines | **Decided: multi-engine CLI adapters** | Supports `codex`, `opencode`, and partial `agy` | Shipped in onboarding and `sheeps chat` |
| 5 | MVP platforms | Linux-only; Linux + macOS; include Windows | **Decided for MVP: Linux x86_64** | macOS/Windows signing and native tests widen the scope | Release targets Linux x86_64; other OSes deferred |
| 6 | Default isolation | Trusted local; container/VM; configurable profile | Container/VM for untrusted work; trusted local opt-in | A policy fence does not contain arbitrary shell | Escape test and mitigation in the security spike |
| 7 | Own or external sandbox | Implement; integrate container/devcontainer/VM | Integrate an external solution | Building a sandbox is a separate and risky product | Compare Docker, devcontainer and a dedicated Unix user |
| 8 | Coordinator | On-demand process; native service | **Decided for MVP: on-demand process** | Smaller install surface; 24/7 can wait for the next phase | Shipped; daemon/service deferred |
| 9 | Updating `hc` | Separate dependency; signed bundle | **Decided for MVP: separate `herdr-core` dependency** | Preserves Core updates and licenses | Shipped via `sheeps-herdr` |
| 10 | License | Apache-2.0; MIT; other | **Decided: Apache-2.0** | Aligns with the Core and favors the ecosystem | `LICENSE` in repository root |
| 11 | macOS/Windows CI | InstaBox only; native exception | Small exception for releases | InstaBox runners are Linux; no native smoke test without an exception | Explicit approval, since it affects the zero-cost policy and infrastructure |
| 12 | Monetization | Local open source; team/cloud plans | Charge for governance/operations, not AI | Avoids reselling tokens and competing only on price | Validate willingness to pay after beta |
| 13 | Sheep representation | Always the 8x3 face; mini sprite + face in details; 2-line compact face | **Decided: `SheepFace` in canvas/details + compact rows** | Professional lists favor compact rows, while the supplied face is part of the identity | Shipped in `crates/sheeps/src/tui/sheep.rs` |
| 14 | Privileged role | capataz as a new entity; sheep with an official template | **normal sheep with the `capataz` template** | Reuses registry, run, fence, trail and gate; avoids a second domain model | Validate in onboarding and toolset; see [onboarding](product/onboarding-capataz.md) |
| 15 | Role name | `capataz`; canine metaphor (`sheepdog`) | **Decided: `capataz`** | The user already named it that way; no second metaphor | Shipped in TUI and `CHANGELOG.md` |
| 16 | Display name | `bento`; other | **Decided: `bento`, lowercase and editable** | Follows the series of cute names; it is only a default | Shipped in onboarding |
| 17 | "workspace" as an entity | pasture + machine + fence; separate workspace | **do not create an entity**; use `pasture` | Avoids duplicate vocabulary between architecture and product | Review CLI and TUI |
| 18 | Channels in the MVP | include local slice; defer | **include**: 5 channels, 1 pasture, 2–5 participants | Covers coordination without importing team chat | Test channel isolation |
| 19 | Capataz executing `purge` | yes; only open a gate | **only open a gate (p2)**; human executes | Destruction is never automatic | e2e test of `pending_gate` |
| 20 | Capataz in its own tab | tab 1 + stripe; drawer | **tab 1 + stripe in the flock** | Lower cost and higher discoverability | Snapshot and navigation test |
| 21 | `purge` quarantine | 7 days; delete immediately | **7 days** with restore | Reduces the damage of human error without keeping data forever | Define retention and cleanup |
| 22 | Second human for solo `a3` | block; cool-down | **degraded double confirmation** (step-up + cool-down) | A solo install has no second approver | Document as an explicit degradation |
| 23 | Audit and transcript retention | 1 year/30 days; other | audit 1 year, transcript 30 days, configurable | Growth and privacy | Measure usage after f2 |
| 24 | `sheep.stop` | `a1`; `a2` conditional | **`a2` if there is an unpublished artifact** | Lost work is a real decision | Test with a pending artifact |
| 25 | Capataz in a separate Core/session | yes; share | **yes** | `stop` on a tree must not reach the capataz | Isolation spike |
| 26 | Standing grant for `tell`/`pause` | 24 h; no | **yes**, with count and TTL | Reduces approval fatigue for reversible actions | Measure approvals per day |
| 27 | Capataz release | big bang; phases | **F0–F3**, with security/test gate | Broad mutations require a green attack suite and 0 unaudited operations | Review the gate between phases; see [architecture](architecture/capataz.md#14-phases-f0-f3-and-release) |
