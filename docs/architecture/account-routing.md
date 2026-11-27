# Account-aware CLI routing

Status: proposed architecture, not an approved ADR. **Implemented slice:** the account registry, admission and durable-wait scheduler on `feat/sheeps-accounts`; the M0 qualification gates in this proposal are not complete. Date: 2026-11-25.

> Implementation slice: [`account-routing-implementation.md`](account-routing-implementation.md) records the registry, admission, and durable-wait code shipped on `feat/sheeps-accounts`. It does not complete the M0 qualification gates in this proposal.

This document consolidates the account-routing research supplied on 2026-11-25, including its clarified Codex scope. See [product contract and release gates](../product/account-routing.md) and [engineering foundation](../engineering/foundation.md). External API details below are documented findings from that research, not independently verified runtime behavior; adapter qualification must pin the installed CLI version.

## 1. Scope and architectural decision

Introduce account-aware admission after deterministic complexity/model selection and before engine dispatch. An account pool belongs to a CLI/provider pair. The first proposed slice is two OpenAI/ChatGPT accounts using the same Codex binary with independently authenticated engine homes and processes:

```text
codex/account-a -> codex/account-b -> wait(codex/openai pool)
                                      -> first recovered eligible account
```

Keep the selected model, complexity tier, logical run, workspace, grants and budget. Cross-CLI `fallback_cli` is a separate opt-in policy, disabled for quota exhaustion by default in this feature. Account rotation never authorizes a model downgrade, paid API fallback, purchase, broader permission or different data boundary.

The foundation currently proposes failing after a bounded primary/fallback chain and includes an ambiguous quota-driven downgrade example. This proposal requires an ADR to replace failure with durable waiting for recoverable capacity exhaustion and remove implicit downgrade semantics. It does not silently amend the foundation or weaken fail-closed authorization.

**Native CLI sessions may not be portable between accounts, even within the same CLI.** Sheeps owns logical task continuity; an engine owns its native session and credentials. Rotation is permitted only at a reconciled boundary with a proven continuation path. Otherwise preserve the original session and wait for its account, or expose `blocked_resume`.

## 2. Admission pipeline and account boundaries

```text
effective sheep configuration
  -> deterministic complexity tier and CLI/model
  -> authorized pool and capability filters
  -> eligible account and shared quota scopes
  -> transactional reservations and turn binding
  -> account-bound engine dispatch
```

Filter by workspace authorization, privacy, endpoint, model entitlement, tools, context size, supported engine version, budget, hard account pins and every applicable quota window before ranking. Unknown quota permits cautious admission, not an assertion of unlimited or zero capacity.

Use sticky priority within a run. For new work, prefer least-reserved capacity within the preferred priority group, with stable round-robin ties. Distinguish soft `preferred_account_id` from hard `required_account_id`; hard-pinned work waits even when another account is ready. Account retries do not contribute to the classifier's reasoning-retry count.

### Codex enrollment and runtime proposal

1. Allocate a random local account ID, independent of email, tokens or token hashes. Create a private home under `$XDG_DATA_HOME/sheeps/engines/codex/accounts/<account_id>/` with restrictive permissions.
2. Launch a dedicated Codex app-server with that `CODEX_HOME` and a version-negotiated protocol. Bind its transport to the local account ID before authentication. The runtime authenticates as one account for its lifetime.
3. Choose credential storage explicitly: a proven account-isolated keyring, or an explicitly selected engine-owned file store with disclosed at-rest limitations. Never silently select `auto`, copy refresh-token families, or modify the user's ordinary Codex auth file. Separate homes alone do not prove keyring or background-service isolation.
4. Invoke the runtime's supported managed login (`account/login/start`, ChatGPT or supported device-code flow). Serialize enrollment if callbacks conflict. Ask the user to select the intended second browser account rather than accidentally repeat the first login.
5. Correlate login completion by transport, process generation and login ID. Confirm metadata through the same runtime's `account/read`, then read its quota and enroll the binding. Cancelled or incomplete login is not ready capacity.

The research documents `CODEX_HOME`, explicit credential-store modes, managed login, `account/read` with `refreshToken: false`, and account rate-limit read/update methods [C1, C2]. Managed Codex owns persistence and refresh. Experimental externally supplied tokens are outside this MVP.

Local identity confirmation is not proof of independent upstream quota. Keep `distinct_subject_status = confirmed | suspected_duplicate | unknown`. Email may support a private warning but is not a stable account/workspace key. If a supported metadata API later exposes a stable subject, a separately keyed local HMAC may support duplicate detection; never inspect token files to derive it.

## 3. Durable data model

Use opaque IDs, schema versions, UTC timestamps, row revisions and deletion tombstones. Labels are mutable metadata, not foreign keys. No table below contains authentication secrets.

| Record | Required responsibility |
|---|---|
| `account_identity` | Provider, local ID, label, enabled/deleted state, optional pseudonymous upstream identity and distinct-subject status |
| `engine_binding` | Account, CLI/version, credential owner/reference, engine home reference, endpoint scope, credential generation, capability snapshot |
| `account_pool` and membership | CLI/provider, policy version, priorities, authorized workspaces/sheep and binding membership |
| `quota_scope` and membership | Credential/account/organization/project/model-family/endpoint/IP scope, sharing confidence; many bindings can share a cap |
| `quota_window` | Scope, limit ID, dimension, window kind, nullable remaining/reset/not-before, source, confidence, observation time, expiry and revision |
| `route_health` | Binding/model/endpoint health, reason, cooldown, probe owner and revision |
| `account_lease` | Run/attempt, owner, expiry, heartbeat, fencing token, reserved concurrency/tokens/spend across affected scopes |
| `run_route` | Tier/model, authorized pool, immutable policy snapshot and selection cycle |
| `turn_binding` | Logical turn, account, runtime generation, native thread/turn IDs, attempt, route generation and lease; one current binding per turn |
| `attempt` | Dispatch state, correlation ID, outcome, usage, retry parent and timestamps |
| `checkpoint` | Native locator, transcript/tool cursors, artifact manifest, worktree, pending effects/approvals and adapter/schema version |
| `wait_ticket` | Run/step, reason, candidate set, nullable wake time, queue age/priority, generation and pause/cancel state |
| `pool_wait_state` | CLI/provider/pool/eligibility class, generation and next coordinated probe |
| `routing_event` and `wait_ticket` | Atomic decision audit plus the durable account scheduling source; the general outbox is not used for account wakes |

A single `remaining_quota` field is insufficient. One account can simultaneously encounter short and long plan windows, model-specific limits, organization budgets and concurrency caps. Multiple credentials may share all of them.

## 4. Limit observations and state transitions

Adapters normalize a `LimitObservation` containing class, affected scope, evidence source/confidence, optional reset, retryability and allowlisted request/error identifiers. Prefer structured events, then supported metadata, then version-pinned locale-tested error parsers. Arbitrary stdout containing “quota” is not sufficient evidence.

For Codex, wrap `account/rateLimits/read` and `account/rateLimits/updated` with the account ID, runtime generation and observation timestamp. Support documented multi-bucket `rateLimitsByLimitId` and compatible single-bucket responses. Preserve `primary`/`secondary` windows without hard-coding their duration. `usedPercent` is not an exact remaining-token count; missing or unfamiliar fields remain unknown. These endpoints describe ChatGPT quotas, not general API-key quota introspection [C2].

| Observation | Action |
|---|---|
| Explicit temporary plan exhaustion | Record affected windows; rotate to independent eligible capacity without immediate same-account retry |
| Generic 429 | Separate upstream limits from local saturation; honor retry metadata; at most one short same-route retry within the total budget |
| Multiple blocking windows | Require every applicable window to permit admission |
| Billing hold or insufficient balance without reset | `waiting_budget` if no authorized alternative; never invent a reset |
| Expired credentials | Engine-owned single-flight refresh and bounded retry |
| Revoked grant | `waiting_auth` / binding `reauth_required`; no timed resurrection |
| Permission/policy denial | Preserve denial; do not rotate to bypass it |
| Model entitlement failure | Exclude that binding/model, not every model |
| Network/5xx outage | Endpoint backoff/circuit breaker, avoiding credential-by-credential storms |
| Context overflow or malformed request | Request correction or separately authorized mapping, not quota rotation |
| Interrupted tool execution | Reconcile the effect before another attempt |

Keep administrative, authentication, scoped availability and utilization states independent. Being busy does not make an account unhealthy. Delayed success cannot override a newer exhaustion event, deletion or credential generation.

```text
queued -> selecting_route -> running -> checkpointing -> selecting_route
                  |-> waiting_capacity -> durable wake -> selecting_route
                  |-> waiting_auth / waiting_budget / blocked_resume
                  |-> failed_configuration
running -> completed / failed
nonterminal work -> paused / cancelled
```

Pause blocks automatic admission; cancellation is terminal. Waiting consumes no active inference slot after the executor is quiescent. Workspace ownership may remain held, or be released with mandatory conflict detection before resumption.

## 5. Safe rotation and continuity

On account A's quota failure:

1. Persist its structured observation and prevent new affected dispatches.
2. Quiesce/reconcile the interrupted native turn and tools. Lease expiry alone does not prove the old executor stopped.
3. Checkpoint already captured events, completed results, artifacts and pending operations; do not ask the exhausted model to summarize itself.
4. Validate B's authorization and continuity capabilities, reserve its capacity, and transactionally advance the route generation.
5. Use a tested native continuation/import path, or start a new native thread from a validated portable checkpoint. Preserve the Sheeps logical turn ID and record fresh attempt/native IDs.
6. Reject stale-generation events as mutations of the current route, while retaining late evidence of external effects for reconciliation.

| Continuity mode | Allowed guarantee |
|---|---|
| Qualified native resume | Same native session only where the exact adapter/version proves cross-account support |
| Qualified portable checkpoint | Reconstruct visible messages, completed tools, plan and artifacts with validated permissions and context translation |
| Opaque CLI/session | Preserve original process/session and wait, or block; no seamless migration claim |

Native response IDs, encrypted reasoning, session files and server-side state can be account-bound. Keeping a PTY alive is not a recovery protocol. Never concatenate partial tool arguments from separate attempts, execute incomplete JSON, or automatically replay completed tools. Partial text remains explicitly partial.

## 6. Coordinated all-exhausted waiting

“Global wait” is a shared scheduler condition for a CLI/provider pool and eligibility class, not a claim that all accounts reset together. Eligibility classes separate incompatible models, hard pins and workspace policies.

For each viable account with known recovery times:

```text
ready_at(account) = max(not_before of all required blocking windows)
pool_next_check  = min(ready_at of authorized compatible accounts)
```

If A has windows resetting at 14:00 and 16:00, and B can recover at 15:00, check B at 15:00. Do not wake A at 14:00. An unknown blocker prevents a definite recovery time for that account; known viable routes can still have a scheduled check.

Atomically save the checkpoint, waiting tickets, pool generation, and audit event. Release active inference reservations after quiescence. Waiting tickets are the account scheduler's sole wake source; do not duplicate account wakes in the general outbox. One canonical probe lease per account runtime coordinates direct and ticket-driven probes, while shared quota scopes still block every mapped member at admission. At the due time, inspect supported quota status or use one real queued request if no non-billable status API exists. A passed timestamp means eligible to probe, not restored capacity.

Honor `Retry-After` as seconds or HTTP date [H1]; add only nonnegative jitter after known lower bounds. Unknown resets use sparse bounded checks with backoff and a positive floor, labeled “next check,” never “reset.” Authentication and billing repair do not use quota timers.

Persist UTC deadlines and use monotonic timers while running. Recompute after clock jumps, suspend/resume, restart, account additions, reauthentication and policy changes. Wake claims are generation-checked and deduplicated; pause/cancel invalidates pending admission. Restart drains due tickets in small batches. Continued exhaustion schedules a new durable wake instead of failing or busy-looping.

Use FIFO with bounded priority boosts and aging; retries keep their queue age. Dependent native turns cannot overtake waiting predecessors. Routine scheduling uses the same admission path and deduplicates/coalesces waiting instances to avoid backlog explosions. Separate active execution, attempt and optional total wall-clock deadlines; exhausting a short retry budget does not terminate indefinite quota waiting.

## 7. Persistence, recovery and concurrent ownership

Use the foundation's SQLite WAL single-writer coordinator. Commit attempt outcome, quota changes, route/wait transitions, lease reconciliation, and audit together. For account capacity, `wait_ticket` is the only durable scheduler; the general transactional outbox remains available for unrelated external effects. Compare-and-swap revisions guard stale writes. Index waiting state/deadlines; never persist a stale whole-pool snapshot over newer state.

Persist tool intent before dispatch and its result after completion. A crash between side effect and result creates an `unknown` operation. Reconcile using engine/external status or supported idempotency keys; otherwise remain blocked. **An outbox does not guarantee exactly-once arbitrary shell effects.**

Recovery reconciles live Herdr/process/session ownership, fences stale writers, locates the last durable checkpoint, rechecks current policies/credentials/worktree/approvals, recomputes quota and resumes or waits. Disk-full or checkpoint corruption must prevent a false “work preserved” acknowledgement.

Every sheep and child execution requests coordinator admission. Reserve concurrency and estimated tokens/spend across all relevant scopes in one transaction; settle actual usage once per attempt, retaining uncertain charges after timeouts. Bind dispatch, approvals, results and callbacks to the account/runtime/route generation for the entire attempt. UI selection and pool reordering cannot change an in-flight identity.

Do not wrap requests with global `auth switch`, auth-file swapping or process-environment mutation. Require native request-local binding, verified isolated runtimes, or full-lifetime serialization with disclosed reduced concurrency. Actual exclusion requires acknowledged stop/rebind or a fence-aware executor; database fencing alone cannot stop remote effects.

MVP must restrict each shared account pool to one coordinator unless a host-level admission/auth broker is implemented. Per-flock limits do not govern other flocks or external clients. External consumption makes local estimates advisory. OAuth refresh has one owner per grant; adapters that own it require a single-flight lock, reread and credential-generation CAS, never independent refresh of copied tokens.

## 8. Security, audit and operational boundaries

- Sheeps stores references and nonsecret health metadata; the CLI owns authentication secrets. Preserve the foundation's secret-blind `doctor` contract.
- Never include credentials in TOML, command arguments, model context, logs, metrics, JSON exports or support bundles. Treat device codes/login URLs as transient sensitive UI data. Exclude credential homes from exports/backups by default.
- Bind credentials to the provider endpoint and tenant namespace. Endpoint edits or redirects must not silently forward secrets.
- Authorize personal/work accounts per workspace and data policy. Enrollment does not automatically make accounts interchangeable or establish independent quota.
- Disable/remove immediately blocks new admission, increments generations and follows an explicit drain/stop policy. Tombstones prevent resurrection; local removal is not upstream revocation.
- Keep prompt/transcript checkpoint storage separate from routing audit. Audit only IDs, reasons, scopes, provenance, policy/adapter versions, timestamps and evidence hashes; redact personal identifiers and retain diagnostic evidence narrowly.
- Record enrollment, route selection, quota observation, rotation, wait/wake/probe, resumption, authentication requirement, blocked recovery and cancellation atomically with decisions. Measure wait/queue age, probe volume, refresh failures, duplicate dispatch prevented and fairness without account IDs as metric labels.

The supplied research reports that app-server authentication documentation restricts commercial/hosted integrations and recommends a supported migration path [C2]. This proposal targets local Sheeps managed login; any hosted/commercial version requires separately validated authentication and current terms. Pooling must not conceal this boundary.

## 9. Validation and unresolved decisions

The [product milestones and acceptance criteria](../product/account-routing.md#5-milestones) define release gates. M0 must pin protocol/version fixtures, establish distinct identity/store isolation, measure native retry bounds, classify reset metadata and prove or reject session portability. No private undocumented quota endpoint is required.

Open decisions: keyring namespace isolation; native cross-home import/resume; portable checkpoint format; shared-subject detection; scope mapping; workspace-lock retention; host-level broker versus single-owner restriction; headless authentication behavior. Unsupported guarantees must remain visible rather than inferred from a multi-account UI.

## 10. Evidence and references

Source research: “Sheeps account routing: product and architecture research,” supplied 2026-11-25; section 18 takes precedence over its earlier optional cross-engine examples. Findings were documentation-based, with no runtime qualification. This document is a recommendation, not a claim that Sheeps or the installed adapters already implement it.

- [C1] [Codex authentication: credential storage](https://learn.chatgpt.com/docs/auth#credential-storage), consulted by the source research on 2026-11-25.
- [C2] [Codex app-server: authentication endpoints](https://learn.chatgpt.com/docs/app-server#auth-endpoints), consulted by the source research on 2026-11-25; managed login, account metadata, quota events and integration boundary.
- [H1] [RFC 9110 §10.2.3: Retry-After](https://www.rfc-editor.org/rfc/rfc9110.html#name-retry-after), consulted by the source research on 2026-11-25.
- [Hermes credential pools](https://hermes-agent.nousresearch.com/docs/user-guide/features/credential-pools), consulted by the source research on 2026-11-25; precedent for scoped health, sticky rotation and refresh ownership, not evidence of Codex capabilities.
- Local baseline: [engineering foundation](../engineering/foundation.md) and [target architecture](target.md).
