# sheeps research synthesis

**Date:** 24/11/2026  
**Nature:** conclusions and recommendations based on public documentation. No practical test of the competitors or of herdr-core was carried out at this stage.

## 1. Opportunity

The market already has cloud workspace-chat (`agentes.chat`, Grok Bot), local agent apps (OpenBot, MausBot) and a terminal runtime (Herdr). sheeps' opportunity is not to repeat any of these surfaces.

The proposal is a **terminal-native, local-first, policy-first control plane** for people who already run several agents and need:

- explicit permissions;
- approval of concrete actions;
- reproducible missions;
- versionable memory;
- cost and audit per execution;
- reliable resumption;
- proof of the delivered work.

Details and sources: [competitors](competitors.md).

## 2. Role of herdr-core

`herdr-core` is the right runtime for keeping processes and terminals persistent. It is not a sandbox, permission broker, queue, scheduler or memory database.

The recommended separation is:

> **Herdr runs; sheeps decides, approves and records.**

sheeps' canonical state lives in SQLite. `hc` is the authority over live processes. Core events are signals and may be lost; the adapter must reconcile snapshots.

Details and sources: [herdr-core study](herdr-core.md).

## 3. Recommended MVP

An interactive TUI and a local CLI that handle one flow well:

1. create a sheep from a template;
2. point it at a pasture and a fence;
3. run a task in a Herdr terminal;
4. show work, blocks and results;
5. require human approval for sensitive actions;
6. preserve artifacts, checks and audit;
7. allow reusing the process as a template or routine.

Proposed initial templates: `reviewer`, `test-runner`, `fixer`, `watchdog` and `incident`.

Out of the MVP: team chat, managed cloud, open marketplace, voice, computer use, multiple providers with full parity, and building our own sandbox.

Details: [product and MVP](../product/mvp.md).

## 4. Recommended architecture

- Interactive TUI as the main surface; CLI and JSON for automation.
- Ratatui/Crossterm is the recommended stack for the TUI, with its own hit-testing, scrolling and mouse handling.
- The layout follows patterns observed in OpenCode/Herdr: workspace/tab/bot, sidebar, anchored composer, single palette and progressive details.
- Local single-writer coordinator.
- `HerdrPort` isolating JSON-RPC and Core capabilities.
- SQLite WAL with outbox and reconciliation.
- Policy Engine and Approval Service outside the terminal.
- Provider Adapters for CLIs/ACP/SDKs.
- Connector Broker for external actions.
- Plugins as subprocesses with a versioned protocol.
- External sandbox/VM for untrusted work.

Details: [target architecture](../architecture/target.md).

## 5. Recommended stack

Rust + Clap + Tokio + rusqlite, with `hc` as an external dependency. Go is the second option; TypeScript/Bun is a more natural fit for plugins and tooling.

The final decision must consider the team's experience and a real integration spike. The observed library versions must not be treated as a contract before that test.

Details: [engineering foundation](../engineering/foundation.md).

## 6. Main risks

1. **Security:** orchestration policy does not replace isolation.
2. **State:** `idle`, `done` and exit zero do not prove success.
3. **API preview:** the Core protocol may change.
4. **External effects:** exactly-once does not exist; idempotency is mandatory.
5. **Scope:** do not turn the CLI into another chat or marketplace.
6. **Adoption:** depending on `hc` and authenticated CLIs still requires careful onboarding.
7. **Distribution:** macOS/Windows need signing and native smoke tests.

## 7. Decisions needed

The recommendations are not yet approved. The main choices are in [open questions](../open-questions.md); the ADR process is in [architecture decisions](../decisions/README.md).

## 8. Recommended next step

Run a technical spike, without building the full product:

- start an isolated `hc`;
- create and observe terminals;
- validate OSC 7501, events and `missed`;
- test restart and cancellation;
- check container/devcontainer;
- measure reconciliation and cost;
- settle the first architecture decisions.

Only then start the MVP code.
