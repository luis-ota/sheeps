# sheeps documentation

This directory holds the **structure, research and proposals** for the project. Each document declares its own status: proposal, partially implemented or implemented. What actually runs is in the `sheeps` binary and the crates in `crates/`; the binary-wiring status is in the table at the end of this file.

## Index

- [Research synthesis](research/summary.md) — completed.
- [Competitor research](research/competitors.md) — completed.
- [Business model](research/business-model.md) — unvalidated desk research: monetization, pricing hypotheses, go-to-market, risks and next steps; nothing implemented.
- [Agent platform patterns](research/agent-platform-patterns.md) — research: Anomaly and Nous Research, recurring patterns, gaps and P0–P3 recommendations.
- [herdr-core study](research/herdr-core.md) — completed.
- [TUI technical interaction](research/tui-interaction.md) — mouse, keyboard, resize and restore completed.
- [TUI UX patterns](research/tui-ux-patterns.md) — OpenCode and Herdr TUI completed.
- [Target architecture](architecture/target.md) — consolidated proposal, awaiting validation.
- [Memory architecture](architecture/memory.md) - proposal: SQLite WAL + FTS5 as source of truth, Markdown projection, per-run episodes and scoped retrieval.
- [Account routing architecture](architecture/account-routing.md) — proposal; registry, admission and durable-wait slice implemented (see [implementation note](architecture/account-routing-implementation.md)).
- [Account routing product](product/account-routing.md) — proposal: user guarantees, account-management UX, milestones and acceptance criteria for same-CLI rotation and recovery.
- [Automation server](architecture/automation-server.md) — post-MVP proposal; edge slice in `crates/sheeps-server` (not wired to `sheeps`).
- [Canvas messages](architecture/canvas-messages.md) — phase 1 done; phase 2 chat-store source and chat identity join implemented.
- [Gate display evidence](architecture/gate-evidence.md) — `CommandEvidence` render boundary for the in-process TUI draw path.
- [Product and MVP](product/mvp.md) — consolidated proposal, awaiting validation.
- [TUI direction](product/tui-direction.md) — requirement defined; research consolidated, detailed design pending.
- [Bot chat](product/bot-chat.md) — proposal: interaction grammar, guarantees and the chat surface.
- [Canvas](product/canvas.md) — implemented in the TUI: pasture view, `SheepFace` sprites and message pulses.
- [Integrations](product/integrations.md) — detection, install/login checks and activation record implemented; sheep usage pending.
- [Automation](product/automation.md) — post-MVP proposal; runtime slice in `crates/sheeps-server` (not wired to `sheeps`).
- [Onboarding and capataz](product/onboarding-capataz.md) — proposal: first run, `bento`, permissions and phases F0–F3.
- [capataz architecture](architecture/capataz.md) — proposal: grants, intent, plans, audit, isolation and tests.
- [Browser architecture](architecture/browser.md) — proposal: Browse as the single browser backend for every sheep, mediated by `ToolGateway`, with `browser.*` tools, profiles, headful/Xvfb, egress, security, `a0`–`a3` classes, pinned versions, and tests.
- [Web crawl architecture](architecture/web-crawl.md) — proposal: Firecrawl Local as a phase 2 `web.*` reading/crawl family, complementary to Browse, in an isolated cell with cloud fallback off; security, privacy, AGPL posture, and spike-to-MVP criteria.
- [Web research architecture](architecture/web-research.md) — proposal: Exa for semantic discovery (`search.*`), Firecrawl Local for public reading and crawl (`web.*`), Browse for authenticated navigation (`browser.*`); routing policy, cost, cache, privacy, fallback, approvals, and tests.
- [Engineering foundation](engineering/foundation.md) — consolidated recommendation, awaiting validation.
- [Bot chat plan](engineering/bot-chat-plan.md) — implementation M0–M3 merged with reservations; M4 blockers pending, M4–M6 still planned.
- [Bot chat M0–M3 notes](engineering/bot-chat-m0-m3-notes.md) — implementation notes and schema decisions for the M0–M3 vertical slice.
- [TUI performance](engineering/tui-performance.md) — p99 targets and measurement of 25/11/2026.
- [Instabox workflow](engineering/instabox.md) — operational reference for CI and local workstation queue validation.
- [Engine `agy`](engines/agy.md) — partially implemented: detection with an unchecked login, explicit choice in onboarding and `sheeps chat --adapter agy`; what is not supported and where it comes from.
- [Project page](site.md) — dependency-free static site in `site/` and verification checks.
- [Open questions](open-questions.md) — resolved choices and remaining open items.
- [Architecture decisions](decisions/) — process and proposed ADRs.

## Conventions

- Every current external claim must have a source and an access date.
- Explicitly separate **observed fact**, **inference**, **recommendation** and **decision**.
- No research document treats a proposed choice as approved.
- Lasting structural decisions go in as ADRs, with context, alternatives and consequences.
- Documents must describe the project's actual state; placeholders are not features.
- All visible product text and every display name of a user, bot, channel or pasture is lowercase; internal identifiers and opaque values are not normalized.

## Project status

| Area | Status |
|---|---|
| Name and concept | Proposed by the user |
| Terminal-first direction | Set for this phase |
| Use of herdr-core | Real HerdrClient adapter; protocol 0.1.22, generation 1 |
| Competitor research | Completed |
| TUI research | Completed; detailed design pending |
| Architecture and product | Consolidated recommendations; capataz has its own proposal |
| Stack | Rust workspace implemented and validated |
| Capataz | Product and architecture proposal; phases F0–F3 |
| Visible text and names | Lowercase; `bento` as the default name |
| License | Apache-2.0 |
| Executable code | TUI, onboarding, durable memory, chat M0-M3 and the account registry/scheduler are implemented in the `sheeps` binary |
| Binary wiring | **Browser (`sheeps-browser`), WebTools (`sheeps-web-tools`) and Server (`sheeps-server`) are NOT wired to the `sheeps` binary.** They are library crates, tested in isolation; the binary does not depend on them and no command exposes `browser.*`, `web.*`, `search.*` or the HTTP edge |
