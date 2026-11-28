# Account routing and durable capacity waiting

Status: product proposal, not approved for release. **Partly implemented:** the registry and durable scheduler slice exists (see the implementation note); the release milestones below are not complete. Date: 2026-11-25.

> Implementation slice: [`account-routing-implementation.md`](../architecture/account-routing-implementation.md) records the CLI and durable scheduler available on `feat/sheeps-accounts`. Full release remains gated by the milestones below.

See the [architecture contract](../architecture/account-routing.md) for persistence, adapter boundaries, scheduling and evidence. This proposal consolidates the supplied account-routing research, with same-CLI/provider rotation as the primary scope.

## 1. User promise

**Your task stays queued, your recorded work stays intact, and execution resumes automatically when an eligible account becomes available.**

Users can explicitly connect multiple accounts to one supported CLI/provider pool. When the current account reaches a temporary limit, sheeps selects another authorized account at a safe continuation boundary. If all eligible accounts are limited, work enters durable `waiting_capacity` rather than failing or requiring repeated manual retries.

The initial target is two ChatGPT accounts through the same Codex binary. The normal path is `codex/a -> codex/b -> wait -> recovered eligible codex account`. It preserves the model, complexity tier, workspace, logical run and budget. Other CLIs require their own qualified adapters.

**Native sessions may not be portable between accounts, even when both use the same CLI.** Automatic rotation requires proven native continuation or a validated portable checkpoint. If neither exists, sheeps preserves the original session and waits for its original account, or shows `blocked_resume`. “Work preserved” means durable recorded messages, completed tool results and artifacts; it does not promise identical hidden model state or exactly-once arbitrary external side effects.

## 2. Scope and user control

### Included

- Explicit per-CLI/provider account enrollment, labels, pools and workspace/sheep authorization.
- Sticky account selection, limit-triggered rotation and shared quota awareness.
- A coordinated all-exhausted wait, honest reset/next-check information and automatic recovery.
- Persistent run/turn identity, checkpoints, queue order, pause/cancel and restart reconciliation.
- Separate actionable states for authentication, billing, unsupported continuation and configuration errors.

### Separate policies

Cross-CLI `fallback_cli` remains opt-in and is disabled for quota exhaustion by default. It requires explicit per-engine model mappings and validated handoff. No automatic complexity downgrade, paid API-key fallback, purchase, permission expansion or privacy-policy change is part of account rotation.

A hard account pin is a user constraint: wait for that account even if another has capacity. A preferred account is soft affinity. Personal and work accounts are interchangeable only within explicitly authorized workspace policies. Two enrollments of one upstream identity must not be presented as two independent quota allocations without evidence.

## 3. Proposed CLI and TUI experience

All commands below are proposed syntax, not existing commands. Visible product text remains lowercase English, following the project convention; opaque IDs are preserved.

```text
sheep accounts add --engine codex --provider openai --label primary
sheep accounts add --engine codex --provider openai --label secondary
sheep accounts list --engine codex --json
sheep accounts inspect <account-id>
sheep accounts login <account-id>
sheep accounts check <account-id>
sheep accounts disable <account-id>
sheep accounts enable <account-id>
sheep accounts remove <account-id>
sheep pools inspect <pool-id>
sheep runs inspect <run-id> --json
sheep runs pause <run-id>
sheep runs resume <run-id>
sheep runs cancel <run-id>
```

Enrollment opens the engine's supported login flow in an isolated account runtime. For a second account, explain that the existing browser session may select the first identity again. Show account metadata privately for confirmation and clearly flag unknown or suspected duplicate identity. Failed/cancelled login remains incomplete. Do not ask users or agents to extract tokens.

List/inspect views are pure reads: opening a panel never refreshes tokens, consumes inference quota or rotates accounts. `check` is an explicit bounded probe and cannot erase an authoritative future reset. Credential storage choices must disclose their protection; an engine-owned file store is explicit, not a silent fallback from keyring.

The account panel shows CLI/provider, user label, compatible models, readiness/authentication, in-flight count, separate quota windows and reset provenance. Percent usage is an observation, not a remaining-token promise. Labels default to user-chosen names rather than email addresses.

```text
codex / openai · waiting for capacity · 2/2 accounts exhausted
first eligible check: 15:00 · provider-reported reset
checkpoint saved · step 4/7 · automatic resume enabled
[pause] [manage accounts] [cancel]
```

“Global wait” is pool-level coordination, not a universal provider reset. Each account keeps its own windows. If A's windows reset at 14:00 and 16:00 and B becomes eligible at 15:00, the next useful check is B at 15:00. Passing a reset time permits checking capacity; it does not guarantee availability.

| State | Example visible text and behavior |
|---|---|
| Known capacity wait | `first eligible check: 15:00 · provider-reported reset` |
| Unknown reset | `reset unknown · next check in 15m`; sparse checks, no fabricated countdown |
| Authentication needed | `sign-in required · secondary account`; actionable login, no quota timer |
| Billing blocked | `billing action required`; no automatic purchase or fictional reset |
| Incompatible continuation | `resume blocked · account handoff unsupported`; retain checkpoint and explain original-account waiting |
| Hard-pinned work | `waiting for primary account · account required by policy` |
| Paused | `paused · automatic resume disabled` |

Use text as well as color, maintain focus across updates and avoid an execution spinner for multi-hour waits. The timeline records why an account changed and the continuity mode used. Notify once on entering a long wait and once on resumption, not for every probe. Display “checkpoint saved” only after durable persistence succeeds.

JSON exposes stable state/reason enums, nullable `wake_at`, provenance and checkpoint ID without credentials. Detached submission returns an accepted run ID, not task completion. Closing the TUI detaches; the coordinator continues if running. Host shutdown pauses actual scheduling until restart. Pause prevents automatic recovery; cancel terminates the run and invalidates pending wakes. Resume always rechecks policy, capacity, approvals and workspace state.

## 4. Reliability and security contract

- A quota failure changes account eligibility, not logical task identity. Rotation occurs only after interrupted tools are quiescent or reconciled.
- Recorded tool results and artifacts survive rotation/restart. Unknown side effects block replay until reconciled; incomplete streamed tool calls never execute.
- Waiting releases active inference slots. One coordinated probe per affected scope prevents all sheep from waking simultaneously; admissions respect reservations, concurrency caps and queue aging.
- Dependent conversation turns retain order. Scheduled routines do not create duplicate waiting instances or unbounded backlogs.
- Each dispatch, callback, approval and result stays pinned to its account/runtime/route generation. Highlighting a different account cannot change active work.
- Engine-owned authentication remains outside sheeps metadata, ordinary config, logs and exports. Account deletion blocks new work immediately, prevents stale resurrection and clearly distinguishes local removal from upstream revocation.
- Temporary capacity, permanent authentication failures, billing blocks and policy denials remain distinct. Rotation never bypasses a denial.
- The local MVP uses one coordinator owner per shared pool unless host-wide coordination is implemented. Capacity estimates cannot control unrelated external clients.

The current engineering foundation's exhausted-chain failure semantics need an explicit ADR before adoption. This document describes proposed behavior and does not claim that existing single-account behavior has already changed.

## 5. Milestones

| Milestone | Deliverable | Exit gate |
|---|---|---|
| M0 — contracts and Codex qualification | ADR for recoverable exhaustion; pinned protocol/version, error fixtures, retry owner, isolated login/store validation and continuity matrix | Two identities remain distinct after restart; concurrent transport/event binding is proven; native or portable handoff is proven or explicitly unsupported |
| M1 — inventory and controls | Nonsecret accounts/pools, managed login, enable/disable/remove, read-only inventory and audit | Seeded-secret checks pass; stale events cannot restore removed accounts; a single account behaves as a one-entry pool |
| M2 — safe same-CLI rotation | Scoped quota observations, sticky selection, reservations, turn binding and incremental checkpoints | A-only exhaustion continues safely on B with the same logical run/model/tier and no replay of completed tools; unsupported handoff cannot pass as seamless rotation |
| M3 — durable coordinated waiting | Pool wait state, tickets, scheduler, queue fairness, recovery, pause/cancel and honest UX | Both accounts exhausted with different windows; coordinator restart preserves order/pins/deadlines; one eligible probe admits bounded work |
| M4 — concurrency and operational hardening | Refresh races, stale events, ambiguous effects, disk failure, cross-flock ownership and finite-load fairness | No credential cross-talk, stale executor replacement, secret leakage, retry storms or starvation in supported scenarios |
| M5 — optional cross-CLI integration | Explicit tier mappings, portable handoff, shared scopes and cost policy | Separately enabled fallback respects privacy, permission and budget; exhaustion still waits without implicit model downgrade |

The first vertical slice uses one CLI, two accounts, one supported model, one durable run and deterministic fake quota/reset events. Same-CLI rotation and waiting do not depend on optional M5. Each release advertises only the continuity modes its adapter actually qualifies.

## 6. Acceptance criteria

### Enrollment and identity

1. A and B use the same Codex binary with independently verified credential namespaces and account-bound runtimes. Restart preserves identity and separates quota observations.
2. Repeated login to one upstream identity produces a duplicate/unknown independence warning rather than claiming additional quota. Local IDs survive legitimate refresh and relogin.
3. Failed enrollment is not selectable. Disable/remove wins over delayed success, refresh and probe responses. Inventory views have no authentication or inference side effects.

### Rotation and continuity

4. Forced A-only quota exhaustion routes the next safe attempt to eligible B without changing run ID, model, tier, workspace permissions or budget, and without global login switching or auth-file replacement.
5. Exact-version tests prove cross-account native resume or a portable checkpoint path. Without either, original-account waiting/`blocked_resume` is shown and seamless rotation is not accepted.
6. Completed tools and artifacts survive handoff. Partial streams remain partial; incomplete tool arguments never execute. Crash injection around dispatch/effect/result persistence cannot silently replay unresolved effects.
7. Shared organization exhaustion blocks every mapped binding; model-specific exhaustion leaves unrelated models usable. Hard-pinned turns wait for their required account.

### Waiting and recovery

8. Exhausting all eligible accounts creates durable `waiting_capacity`, with no busy loop or active inference slot retained after quiescence. Different reset windows select the earliest fully eligible account, not the earliest individual window.
9. At most one probe per shared scope starts at reset. A failed probe reschedules a durable wake; restored capacity drains fairly under concurrency caps rather than releasing every waiter.
10. Coordinator crash/restart, TUI detach and host suspend preserve checkpoints, queue order, hard pins and wakes. Work resumes automatically only once a coordinator and eligible capacity are available.
11. Pause/cancel racing with wake prevents new dispatch. Account additions and repaired authentication trigger generation-checked reevaluation. Dependent turns cannot overtake earlier waiting turns; scheduled instances are deduplicated.
12. HTTP-date/seconds resets, multiple windows, clock skew, invalid/past/missing metadata and unfamiliar optional fields produce conservative behavior. Unknown/inferred times never appear provider-confirmed.

### Concurrency, errors and security

13. Concurrent sheep cannot use one another's account selection. Every event and approval remains tied to the intended account and generation; expired leases alone never authorize replacement of a potentially live executor.
14. Simultaneous credential expiry has one refresh authority per grant generation. Revoked credentials remain actionable as `waiting_auth`; non-resetting billing failures remain `waiting_budget`.
15. Fixtures distinguish generic 429, plan caps, 401, 402/no-reset, 403, 5xx, local saturation, embedded structured errors, malformed reset and unknown output. Policy denial cannot be bypassed by rotation.
16. Seeded credentials do not appear in sheeps database metadata, TOML, command arguments, audit, diagnostics or JSON exports. `doctor` remains secret-blind. Personal/work boundaries and endpoint binding are enforced.
17. All attempts and rehydration costs count toward the original run. Resume and optional fallback recheck budgets, approvals, workspace changes and privacy policy. Quota retries cannot escalate complexity.
18. Finite sustained-load tests show aged eligible work eventually admitted, bounded retry/probe volume and no retry queue-jumping. Cross-flock ownership is enforced or explicitly restricted.
19. Persistence failures never produce a false saved-work acknowledgement. Single-account compatibility changes only through the approved temporary-exhaustion-to-wait contract.

## 7. Release evidence and open questions

Keep an adapter qualification record with exact CLI/protocol version, authentication owner, store isolation evidence, structured error/reset fixtures, native retry bounds, concurrency level and supported continuity mode. Documentation-based assumptions are not release evidence.

Before M0 exits, resolve native session portability, keyring isolation, duplicate-subject metadata, checkpoint translation, shared quota mapping and workspace ownership during long waits. Before expanding deployment scope, validate current supported authentication: the source research identifies restrictions on commercial/hosted app-server authentication. See the [architecture evidence register](../architecture/account-routing.md#10-evidence-and-references).
