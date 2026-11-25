# Sheeps Server

**Status:** architecture proposal, not approved, no implementation.
**Date:** 2026-11-25.
**Scope:** the optional, always-on server edge of Sheeps and the autonomy runtime that keeps sheep working without a human at the keyboard. It covers HTTP, SSE, webhooks, external agent calls, tool and MCP hosting, automations, scheduling, polling, wake-up, heartbeats, workspace queues and claims, deadlines, retries, overlap prevention, runtime states, team coordination, incremental consumption, shutdown, recovery, and tests.
**Basis:** [target architecture](target.md), [capataz architecture](capataz.md), [engineering foundation](../engineering/foundation.md), [herdr-core study](../research/herdr-core.md), [MVP](../product/mvp.md), [automation, webhooks, and hosted tools](../product/automation.md). Where this document and the product contract disagree on wire format, the product contract wins.
**Position:** post-MVP extension. The MVP excludes complex webhooks and a managed cloud; this document does not change the MVP scope.

> Convention: **pastor** = human operator and owner; **sheep** = persistent bot; **run** = one task with a start, an end, and acceptance criteria; **workspace** = ownership, isolation, and audit boundary; **pasture** = a path on a machine inside a workspace; **gate** = an `a2`/`a3` human approval. Product text stays lowercase; identifiers, JSON keys, HTTP headers, and opaque values do not change.

## 0. Executive summary

The Sheeps Server is **not a second control plane and not a second database**. It is the supervised edge and the always-on runtime of the same coordinator:

- **Server edge:** authenticates and normalizes webhooks, external agent calls, and MCP traffic, then writes durable work into the coordinator.
- **Autonomy runtime:** decides *when* a sheep should wake, claims work per workspace, runs it through the existing Run Coordinator, and puts the sheep back to sleep when there is nothing to do.
- **Single source of truth:** `state.sqlite3`, one writer per flock, the same `runs`, `operations`, `outbox`, and `audit_events` used by the TUI, CLI, and capataz.
- **Execution:** still through `Run Coordinator -> HerdrPort -> hc`; the server never receives a raw `hc` client, a shell, host files, or secret values.

The design makes these promises:

1. An accepted request is durable before the server answers.
2. Delivery is at-least-once; effects are once-only only through idempotency.
3. No work item has two active claimants.
4. A stale process cannot commit after losing its lease.
5. A blocked sheep is not a dead sheep.
6. `unknown` is never converted to success by a timeout.
7. No automation token can approve a gate.
8. The server fails closed when authentication, policy, or dependencies are unavailable.

The autonomy runtime works **without HTTP**. Webhooks are one trigger source; cron, polling, domain events, manual calls, and team handoffs use the same durable wake path.

## 1. Purpose and boundaries

### 1.1 What it is

- an opt-in `sheep server start` mode that starts the coordinator with an HTTP/SSE edge and the autonomy runtime;
- an ingress for external systems: signed webhooks, external agent runs, tool calls, and MCP sessions;
- an egress for callbacks and signed notifications;
- a durable scheduler for cron and one-shot work;
- a polling host for sources that cannot push;
- an event-driven waker for domain events, approvals, and team handoffs;
- a queue and claim layer partitioned by workspace, with leases, fencing, deadlines, and retries;
- a host for the tool catalog and for MCP servers that sheep may use;
- an audited, observable surface that never bypasses `ToolGateway`, the Policy Engine, or the Approval Service.

### 1.2 What it is not

- it is not a second coordinator; it does not own a second writable database;
- it is not a public tunnel by default and does not expose `hc`, the keyring, the state directory, or the host filesystem;
- it is not a sandbox; run isolation still comes from the execution profile;
- it is not an approval authority; humans approve, tokens do not;
- it is not an arbitrary code runner; automations are typed triggers and typed actions, never shell scripts;
- it is not an exactly-once system; it provides at-least-once delivery plus idempotent effects;
- it is not a multi-tenant SaaS control plane; workspaces are boundaries, not billing tenants;
- it is not a replacement for the TUI or CLI; approval and break-glass remain human surfaces.

### 1.3 Use cases

| use case | ingress | example |
|---|---|---|
| webhook automation | signed HTTP POST | an issue is labeled `sheep:fix`; a fixer run starts |
| external agent call | scoped bearer token | a CI agent asks a reviewer sheep to inspect a commit |
| scheduled routine | cron | every weekday at 08:00, summarize open work |
| source polling | adapter poll | read a repository feed every five minutes and enqueue new items |
| event wake-up | domain event | a run finished; a dependent reviewer wakes |
| tool hosting | HTTP or MCP | an external client calls `repo.read` within its scope |
| MCP hosting | MCP client | a sheep uses a pinned MCP server for a tracker |
| team coordination | shared queue | reviewer produces a finding; fixer claims the follow-up |
| result callback | outbox | a signed `run.succeeded` is posted to the caller |

### 1.4 Trust model

The server assumes:

- **all inbound content is untrusted**, including webhook bodies, MCP tool output, polled items, and external agent prompts;
- **the network is hostile** in remote mode;
- **the server process may crash at any instruction**, including after an external effect;
- **a token may leak** and must have a short life, a narrow scope, and immediate revocation;
- **a worker may be stale, partitioned, or duplicated**, so leases need fencing;
- **the model may be wrong or compromised**, so authority stays outside the prompt;
- **the host may be compromised**, which is outside this document's security boundary.

### 1.5 Design principles

1. **Durable before acknowledged.** A `202` means the work is committed, not merely accepted in memory.
2. **One writer.** Server, TUI, CLI, and autonomy share one coordinator; no second process writes state.
3. **Wake is a hint; state is authority.** A wake-up never replaces a read of the durable run and queue.
4. **Claims are leases, not flags.** A lease expires, and a fencing token rejects stale writes.
5. **Blocked is alive.** A waiting gate keeps its heartbeat; it is not retried or reclaimed as dead.
6. **Unknown is honest.** Timeout after a possible external effect becomes `unknown`, then reconciliation.
7. **No success without evidence.** A result needs an `op_id`, a terminal state, and evidence.
8. **Fail closed.** Missing signature, ambiguous workspace, stale view, or unavailable policy denies.
9. **Bounded everything.** Body size, queue depth, attempts, deadline, fan-out, SSE connections, tool output.
10. **Local first.** Loopback and Unix sockets are the default; remote exposure is explicit and authenticated.

## 2. Architecture and components

### 2.1 Placement

```text
external client / webhook sender / MCP client / CI agent
                         │
                         ▼
┌──────────────────────────────────────────────────────────────┐
│ sheeps server (same process as the coordinator by default)   │
│                                                              │
│ ingress ─ auth ─ replay ─ idempotency ─ rate limit           │
│    │                                                         │
│    ├── Run API ───────────────┐                              │
│    ├── Tool/MCP host ─────────┤                              │
│    ├── Automation API ────────┤                              │
│    └── SSE hub ───────────────┤                              │
│                               ▼                              │
│                    Autonomy runtime                          │
│  scheduler · pollers · event waker · heartbeat · claim       │
│  deadline supervisor · retry policy · shutdown coordinator   │
│                               │                              │
│                               ▼                              │
│                    Run Coordinator (single writer)           │
│  Policy · Approval · Operation · Outbox · Audit · Reconciler │
│                               │                              │
│                               ▼                              │
│                    HerdrPort → herdr-core → PTY → agent      │
└──────────────────────────────────────────────────────────────┘
```

The HTTP edge and the autonomy runtime share the coordinator's store and services. They do not open a second writable SQLite connection from another process, and they never construct a `HerdrClient` of their own.

### 2.2 Components

| component | responsibility | must not |
|---|---|---|
| `HttpIngress` | parse HTTP/1.1 and HTTP/2, enforce limits, route, assign `request_id` | parse bodies before authentication |
| `SignatureVerifier` | verify HMAC, key id, timestamp, and delivery id | compare secrets in non-constant time |
| `TokenAuthenticator` | resolve a scoped token to a principal, workspace, and capability ceiling | accept a workspace from the body |
| `ReplayGuard` | persist deliveries and reject replay or conflicting reuse | keep replay state only in memory |
| `IdempotencyStore` | bind a key to a canonical request hash and a stored response | let the same key execute twice |
| `RateLimiter` | token buckets per source, token, workspace, and route | drop already accepted work |
| `RunApi` | create, read, cancel, and stream runs | execute a run inline |
| `TriggerService` | register schedules, pollers, event subscriptions, and manual triggers | execute typed automations itself |
| `ObjectiveService` | store durable team/sheep goals, cadence, priority, budget, and progress | grant authority or mark a goal done without evidence |
| `Scheduler` | materialize due schedules into work items | run the same occurrence twice |
| `Poller` | fetch incremental items from a source with a cursor | advance a cursor before commit |
| `EventWaker` | turn committed domain events into wake requests | use an in-memory-only subscription |
| `QueueService` | persist work items partitioned by workspace | let a worker write without a claim |
| `ClaimService` | lease a work item and issue a fencing token | hand the same item to two live workers |
| `HeartbeatMonitor` | track liveness and detect stale leases | treat blocked as dead |
| `DeadlineSupervisor` | expire queue waits, runs, gates, and tool calls | mark an expired effect as successful |
| `RetryPolicy` | classify failures and schedule bounded retries | retry an irreversible unknown effect blindly |
| `RunCoordinator` | run state machine, provisioning, cancellation, acceptance | delegate authority to the caller |
| `ApprovalBridge` | create gates and expose pending decisions | approve or decide a gate |
| `ToolGateway` | authorize, canonicalize, classify, and audit tool calls | execute the effect itself |
| `McpHost` | run pinned MCP servers outside sandboxes | pass secret values to the model |
| `McpServer` | expose the filtered Sheeps catalog over MCP | list a tool outside the token binding |
| `SseHub` | fan out durable domain events with resume | create one `hc` subscription per client |
| `OutboxDispatcher` | deliver callbacks at-least-once with signing | mark an effect done before dispatch |
| `Audit` | append-only, hash-chained, atomic with state | accept writes from a bot |
| `ShutdownCoordinator` | drain, checkpoint, release, and recover | abandon accepted work silently |

### 2.3 Process and crate proposal

- `sheep server start` starts the coordinator with the server edge and autonomy runtime enabled. If another coordinator owns the state directory, it fails with `E_STATE_LOCKED`.
- `sheep serve` without the server command keeps the coordinator local-only; autonomy can still be enabled for cron and event wakes. A `--server` alias on `sheep serve` is an open implementation detail, not a second mode.
- Proposed crate layout, not implemented: `crates/sheeps-server` as a transport and runtime adapter that depends on `sheeps-core`, with a `CoordinatorApi` trait implemented by the composition root. `sheeps-core` stays independent of `sheeps-herdr` and `sheeps-store`.
- For v1, co-location is mandatory. Splitting the HTTP edge into another host is allowed later only behind the private coordinator socket; it never gets a second writable store.

### 2.4 Single-writer rule

Every mutation follows the same path:

```text
request or trigger
  → authenticate and normalize
  → canonicalize and authorize
  → one SQLite transaction:
       inbox / delivery / idempotency
       run or work item
       operation (if any)
       outbox row
       audit event
  → commit
  → acknowledge or wake
```

No handler writes domain tables directly. No HTTP worker calls `hc`. No autonomy worker bypasses `OperationService`.

## 3. Autonomy runtime

The runtime turns *time, sources, and events* into *a claimed run*. It is deliberately boring: a durable timer, a cursor, a queue, a lease, a heartbeat, and a deadline.

### 3.1 The autonomy cycle

```text
sleeping
  │  schedule due / source item / event / manual call
  ▼
awake
  │  claim a work item for this workspace
  ▼
working
  │  gate opened                  │  done / failed
  ├──────────────► blocked        ├──────────────► sleeping
  │                   │           │
  │  human decision   │           │  retry due
  │◄──────────────────┘           └──────────────► awake
  │
  └── deadline / shutdown ──► draining ──► sleeping
```

A sheep can be `sleeping` while another sheep in the same workspace is `working`. The runtime state is per sheep and per wake subscription; the run state is per run. They are related but not the same field.

### 3.2 Runtime states

| state | meaning | heartbeats | may claim | exits to |
|---|---|---|---|---|
| `sleeping` | no eligible work; wake sources are registered | yes, low-frequency | no | `awake` |
| `awake` | eligible; looking for a claim | yes | yes | `working`, `sleeping` |
| `working` | holds a lease and an active attempt | yes | no | `blocked`, `sleeping` |
| `blocked` | waiting for a human gate, dependency, or input | **yes** | no | `working`, `sleeping` |
| `paused` | human disabled this sheep or automation | yes | no | `sleeping` |
| `draining` | shutdown in progress; no new claims | yes | no | `sleeping`, `stopped` |
| `stopped` | cleanly stopped | no | no | `sleeping` on start |
| `unknown` | heartbeat stale or state unreconciled | no | no | `sleeping`, `working` |

Rules:

- `blocked` is alive and must heartbeat. A gate that waits 20 minutes is not a crashed process.
- `unknown` is not `failed` and not `succeeded`; it blocks new claims until reconciliation.
- `paused` is a human decision, distinct from `sleeping`; resuming does not backfill missed work unless the policy says so.
- `draining` rejects new work but lets in-flight work finish within the grace period.
- `stopped` is clean; a hard kill leaves `unknown` until recovery.
- `awake`, `paused`, `draining`, and `stopped` are internal lifecycle states; the TUI renders `sleeping`, `working`, `blocked`, and `unknown` with text plus glyph, never a spinner alone.

Run states remain those in the [target architecture](target.md#3-modelo-de-dominio): `queued`, `provisioning`, `starting`, `running`, `waiting_approval`, `blocked_human`, `needs_review`, `succeeded`, `failed`, `cancelled`, `unknown`.

### 3.3 Scheduler and cron

A schedule is a durable row, not a timer in memory:

```text
schedules(
  schedule_id, workspace_id, automation_id, cron, timezone,
  next_fire_at, last_fire_at, catch_up, overlap_policy,
  jitter_seconds, enabled, version, created_by, updated_at
)
```

Semantics:

- **Cron grammar:** five fields, minute resolution, IANA timezone. Seconds are not part of the public contract.
- **Materialization:** a scheduler tick computes due schedules, and in one transaction inserts a `work_item` with `dedupe_key = schedule_id + ":" + scheduled_for`, updates `next_fire_at`, writes the audit event, and commits. The unique active index makes duplicate materialization impossible across a crash.
- **Tick:** default 1 s; the tick is not the work deadline. A tick that arrives late still materializes the due occurrence.
- **Jitter:** deterministic per occurrence, capped (default 10% of the interval, maximum 60 s), and recorded. Jitter reduces the thundering herd without hiding the scheduled time.
- **Catch-up:** `skip` (default) records the missed occurrence and does not run it; `run_once` runs a single coalesced occurrence; `run_all` is opt-in, bounded, and audited. A missed window is never silently shifted to "now".
- **DST:** a nonexistent local time is skipped; an ambiguous local time runs once at the first occurrence; both cases are tested.
- **Overlap:** `skip`, `queue`, or `coalesce`. `skip` is the default for routines; `queue` is bounded; `coalesce` merges into one pending occurrence. `cancel_previous` is not available for `a2`/`a3` work.
- **Disable:** pauses materialization; it does not delete history. Re-enabling does not backfill unless `catch_up` says so.
- **Versioning:** a run freezes the automation and schedule version. Editing while a run is active does not change the active run.

### 3.4 Polling sources

Polling is for sources that cannot push. It is a first-class wake source, not a webhook fallback.

```text
sources(
  source_id, workspace_id, kind, endpoint, auth_ref,
  cursor, etag, last_poll_at, next_poll_at,
  interval_seconds, backoff_state, enabled, version
)
```

An adapter implements:

```text
poll(cursor, etag, limits) -> {
  items: [ { external_id, observed_at, payload_ref, digest } ],
  next_cursor,
  not_modified,
  rate_hint
}
```

Rules:

- **One poller per source.** A source lease (`lease_owner`, `lease_until`, fencing token) prevents two overlapping polls after a restart or a slow request. A cycle that runs past its interval records `missed` and does not stack; the next poll starts after the current one finishes.
- **Incremental by default.** Use `If-None-Match`/`ETag`, `If-Modified-Since`, a `since` cursor, or an opaque provider cursor. A full rescan requires an explicit `resync` and a human-visible reason.
- **Cursor after commit.** Fetch outside the transaction; insert items, wake requests, cursor, and audit in one transaction. If the process dies before commit, the same page is fetched again and deduped by `(source_id, external_id)`.
- **No silent skip.** A cursor that is older than retention or no longer valid produces `E_CURSOR_EXPIRED`; the source enters `resync_required`, stops advancing, and asks for a policy decision. It never jumps forward silently.
- **Dedupe.** `source_items` has a unique `(source_id, external_id)` index. A replayed page produces zero new wakes.
- **Backoff.** Network errors and `5xx` use exponential backoff with jitter; `429` honors `Retry-After`; `401`/`403` enters `auth_required` and stops until a human fixes the credential.
- **Budgets.** Maximum items per poll, pages per poll, bytes per item, and wall-clock time. Excess items stay behind the cursor for the next poll.
- **Ordering.** Items are processed in provider order when available; out-of-order items are accepted and deduped. There is no global order across sources.
- **Webhook preference.** If a source supports signed webhooks, polling is disabled or reduced to a reconciliation sweep; polling is not a second, duplicate notification channel.

### 3.5 Wake-up by event

Domain events are durable and ordered per workspace. A wake subscription stores a cursor:

```text
wake_subscriptions(
  subscription_id, workspace_id, automation_id, filter,
  last_seq, debounce_ms, enabled, version
)
```

- The coordinator commits a domain event and, in the same transaction or the next transactional read, appends a `wake_request` for each matching automation.
- **Wake is a hint.** The worker re-reads the authoritative run, queue, and event cursor before acting. A stale or duplicate wake cannot create a second effect.
- **Coalescing.** Multiple events with the same `wake_key` inside `debounce_ms` merge into one pending wake. Coalescing must preserve the *latest* cursor and a count; it may drop intermediate wakes, never the fact that work is pending.
- **No lost wake.** A committed event within retention always produces either a wake or an explicit cursor gap. An in-memory notification loss is repaired by the durable cursor.
- **No busy loop.** If there is no eligible work, the runtime sleeps until `available_at`, the next schedule, or a new event. It does not spin on an empty queue.
- **Sources of wake:** schedule due, polled item, domain event, signed webhook, manual API call, approval decision, team handoff, shutdown recovery.
- **Wake policy:** `immediate` wakes as soon as eligible; `defer` waits until the next work window; `digest` batches within a window; `human` requires a pastor action. Quiet hours defer non-`p0` wakes; a `p0` wake may override with an audit record and a visible reason.
- **Priority is scheduling, not authority:** `p0` interactive or incident work may preempt; `p1` is normal; `p2` is background/catch-up. Priority never changes a fence, a gate, or a workspace boundary.
- **Event retention:** wakes are replayable for the retention window; beyond it, the subscription is `stale` and requires a resync.

### 3.6 Heartbeat and liveness

Two heartbeats exist and must not be confused:

| heartbeat | writer | proves | does not prove |
|---|---|---|---|
| runtime heartbeat | server/autonomy process | the process is alive and can renew leases | the run is making progress |
| run heartbeat | run executor | the attempt is alive | the agent is productive or correct |

Defaults are targets, not facts: heartbeat every 10 s, lease TTL 30 s, stale detection after two missed heartbeats, takeover after lease expiry. Values are configuration and are recorded with the lease.

Rules:

- A `blocked` run keeps both heartbeats. Waiting for a human is normal.
- A heartbeat is a liveness signal, not a progress signal. `last_progress_at` is separate and drives silence alerts, not reclamation.
- A remote worker heartbeat is authenticated with its tool token and carries the lease and fencing token; a heartbeat without a valid lease is ignored.
- Every lease renewal and state commit includes the **fencing token** and **coordinator epoch**. A worker that lost its lease cannot commit, even if it is still running.
- A stale lease is not killed immediately. The monitor marks the work item `unknown`, waits for the grace period, then reclaims with a higher fencing token.
- A reclaimed attempt is reconciled before a new attempt starts. If an external effect may have happened, the new attempt does not repeat it blindly.
- On coordinator restart, the epoch increments. All old leases are suspect until reconciled.
- Heartbeat writes are batched when possible, but must be durable enough that a crash does not create a false takeover.

### 3.7 Queue and claim per workspace

Every wake materializes a `work_item`:

```text
work_items(
  work_item_id, workspace_id, run_id, automation_id,
  kind, priority, dedupe_key, available_at, start_deadline_at,
  deadline_at, state, attempt, max_attempts,
  lease_owner, lease_until, fencing_token,
  last_error, payload_ref, created_at, updated_at
)
```

Indexes:

```sql
CREATE UNIQUE INDEX work_items_active_dedupe
ON work_items(workspace_id, dedupe_key)
WHERE state IN ('queued', 'claimed', 'running', 'blocked');

CREATE INDEX work_items_claimable
ON work_items(workspace_id, priority DESC, available_at, work_item_id)
WHERE state = 'queued';
```

Claim is one transaction:

```sql
UPDATE work_items
SET state = 'claimed',
    lease_owner = :worker,
    lease_until = :now_plus_ttl,
    fencing_token = fencing_token + 1,
    attempt = attempt + 1
WHERE work_item_id = (
  SELECT work_item_id
  FROM work_items
  WHERE workspace_id = :workspace
    AND state = 'queued'
    AND available_at <= :now
  ORDER BY priority DESC, available_at, work_item_id
  LIMIT 1
)
AND state = 'queued'
RETURNING *;
```

Semantics:

- **Partition:** the queue is partitioned by `workspace_id`. A workspace has a capacity (`max_active_runs`, `max_active_writes`) and a fairness budget. A noisy workspace cannot starve another.
- **Priority:** `p0` interactive/incident preempts only work with a saved checkpoint; `p1` is normal manual/API/approval-resumed work; `p2` is automation, catch-up, and polling. Priorities are bounded integers, not floats, and never bypass a fence or gate.
- **One active item per dedupe key.** The partial unique index is the overlap guard, not a convention.
- **One active attempt per run.** A retry increments the attempt inside the same run; it does not create a second active run.
- **One writer per pasture.** A workspace may run multiple read-only sheep in parallel, but a write lease per pasture serializes mutations. The run declares its write set during pre-flight.
- **Workspace lease for mutation.** A workspace-wide move (for example, a capataz plan) takes a `workspace_lease` with a fencing token; ordinary runs take pasture locks instead.
- **Fair claim:** the dispatcher claims round-robin across eligible workspaces, then by priority and age. A per-workspace virtual time prevents starvation.
- **Backpressure:** when the bounded queue is full, new *unaccepted* triggers get `429`/`503` with `Retry-After`. Work already accepted is never dropped. The scheduler can coalesce.
- **Manual claim:** `sheep run --wait` can request a specific item, but it still goes through the same claim and lease.
- **Pause:** a paused workspace or automation stops new claims; in-flight work follows the drain policy. Pausing does not delete queued work.

### 3.8 Deadlines

| deadline | applies to | default | on expiry |
|---|---|---|---|
| `available_at` | work item | now or schedule time | not eligible before it |
| `start_deadline_at` | queued work | 15 min after availability | `expired(queue_deadline)`; no run starts |
| `run_deadline_at` | active attempt | 60 min, per template | cancel tree; `cancelled(deadline)` |
| `gate_deadline_at` | approval | 15 min | `cancelled(approval_expired)`; no effect |
| `tool_timeout` | one tool call | 30 s | tool error; run decides |
| `lease_ttl` | claim | 30 s | stale; reclaim after grace |
| `shutdown_grace` | in-flight work | 20 s | checkpoint, release, recover later |

Rules:

- Deadlines are wall-clock and persisted; a restart does not reset them.
- A queue deadline prevents an old routine from surprising the pastor hours later. Catch-up is a separate, explicit policy.
- Cancellation is a tree operation through `HerdrPort`; the runtime never kills by process name.
- A deadline after a possible external effect produces `unknown` and reconciliation, not a retry and not success.
- Budget and deadline are checked before each provider call and each tool call.

### 3.9 Retries and backoff

Failures are classified before retrying:

| class | examples | action |
|---|---|---|
| `transient` | connection reset, `5xx`, `429`, `hc` unavailable, lease lost before effect | retry with backoff |
| `permanent` | invalid input, policy denied, approval denied, auth failure, `4xx` (except `408`/`429`) | fail; no retry |
| `unknown` | timeout after a possible external effect, lost response, stale `hc` event | reconcile first; no blind retry |
| `cancelled` | human cancel, deadline, shutdown | terminal for this attempt |

Retry rules:

- Exponential backoff `min(base * 2^attempt, max)` with full jitter. Product defaults: 5 attempts for runtime/infrastructure failures at `5 s, 30 s, 2 min, 10 min`, then a 15 min cap; 3 attempts for provider or hosted-tool `429`/`5xx`; 8 attempts over 24 h for outbound callbacks. Per-template overrides are allowed but recorded.
- `Retry-After` wins over local backoff.
- A retry is a new attempt inside the same run and work item, with a new fencing token. It must reuse the same idempotency key when it can still reach the same effect.
- Retry budget is per run, per automation, and per workspace/time window. A retry loop cannot exhaust the flock.
- After `max_attempts`, the item goes to `dead_letter`, the run becomes `failed`, and the pastor is notified with the last error and evidence.
- Permanent failures are not retried by a scheduler "just in case".
- An external effect without a reliable post-effect read requires its own idempotency key or a confirmation read before retry.
- `unknown` never becomes `succeeded` by timeout; only reconciliation with evidence changes it.

### 3.10 Overlap prevention

Overlap is prevented at four levels:

1. **Occurrence:** unique `(workspace_id, dedupe_key)` for active items.
2. **Run:** one active attempt per run; one active run per sheep by default.
3. **Workspace/pasture:** write leases for mutation; read-only work can proceed concurrently.
4. **Automation:** `overlap_policy` (`skip`, `queue`, `coalesce`) and a per-automation singleton.

Examples:

- A cron fires while the previous occurrence is still blocked: `skip` records `missed(overlap)`; `queue` creates at most one pending occurrence; `coalesce` merges.
- A webhook retry repeats the same delivery: replay guard returns the original receipt.
- Two external agents submit the same `Idempotency-Key`: one run, both receive the same `run_id`.
- A manual `sheep run` races a cron: the dedupe key wins; the loser gets `E_CLAIMED` or the existing run.
- A team handoff and the original worker both try to continue: the fencing token rejects the stale writer.

### 3.11 Team coordination

A team is a routing and grouping boundary, not a source of authority. Team membership never grants a capability.

```text
objectives(
  objective_id, workspace_id, team_id?, sheep_id?, statement,
  success_criteria, horizon, cadence, budget, priority,
  state, version, created_by, last_evidence_at
)
```

- **Objective:** a durable goal, not a command. It shapes context, scheduling, cadence, and budget. It grants nothing and is marked done only with evidence.
- **Shared queue:** team work items live in the workspace queue with a `team_id`, `objective_id`, and `required_capability`. Any eligible sheep on the team can claim; the claim is still the authority.
- **Lead:** a lead sheep (often the capataz) may create tasks and delegate, but it cannot approve and cannot widen a fence. A lead is a router, not a manager of permissions.
- **Delegation:** `delegate_task` creates a child work item with an attenuated scope, budget, deadline, and depth (`max_depth` default 1). The child cannot inherit the parent's full grant.
- **Handoff:** a handoff transfers the work item lease to another sheep with a new fencing token. The old worker stops writing immediately; the new worker reads the durable run context. Messages are data, not authority.
- **One winner:** if two sheep attempt the same item, exactly one claim succeeds. The other gets `E_CLAIMED` and a pointer to the owner.
- **Shared context:** runs publish artifacts, events, and structured reports. There is no unversioned shared mutable memory; a memory update is a reviewable artifact.
- **Dependencies:** a work item may wait on another run. Dependency cycles are rejected at plan time; depth and total wait are bounded; a deadlock escalates to a human.
- **Escalation:** a blocked team member notifies the lead and the pastor after a threshold. The lead may reassign, not approve.
- **Budget and priority:** an objective has a budget; priority reorders work but a budget exhaustion stops new runs and opens a human decision. A team cannot raise its own budget.
- **No duplicate work:** team-level `work_key` plus the queue unique index; a duplicate "investigate the same failure" collapses.

### 3.12 Incremental consumption of news

"News" means new items from a source: issues, commits, messages, documents, or events. The runtime consumes them incrementally and durably.

- **Cursor per stream:** source cursor, event `last_seq`, webhook delivery id, or MCP session cursor. Cursors are opaque and versioned.
- **Watermark per source:** the highest contiguous committed position. It advances only after the items, wakes, and audit commit.
- **Seen set:** `(source_id, external_id)` for at least the retention window. A re-fetch is deduped even if the cursor is rewound.
- **Commit before advance:** the order is always fetch → transaction (items + wakes + audit) → commit → advance in-memory cursor → next poll. Never advance before commit.
- **Gaps are explicit:** a sequence jump produces `gap_detected`; the runtime pauses advancement and requests a resync. It does not skip the gap.
- **Batching:** an automation may set `batch_window` to combine N items into one run. The batch stores every external id; a retry does not duplicate the batch.
- **No notification storm:** coalescing and per-source debounce bound the number of wakes. A burst of 1,000 items may produce one digest run, with counts and ids.
- **Retention:** seen keys and event streams have a retention window. If a client asks for an older cursor, `E_CURSOR_EXPIRED` returns a snapshot pointer instead of silently replaying a partial history.

### 3.13 Shutdown and recovery

**Graceful shutdown (`SIGTERM`/`SIGINT`):**

1. Mark `readyz=false`; stop accepting new mutations (`503` + `Retry-After`), keep reads available.
2. Stop the scheduler, pollers, and event waker from creating new work.
3. Mark runtime `draining`; let in-flight work finish within `shutdown_grace`.
4. Checkpoint cursors, schedules, and run state; flush the outbox.
5. Send `server.shutdown` to SSE clients and close; release leases where safe.
6. Exit `0`. Queued work stays durable for the next start.

**Crash recovery:**

1. Open the store and run migrations; acquire the exclusive state lock.
2. Increment the coordinator epoch; mark old leases suspect.
3. Reconcile `hc` terminals by labels (`sheeps.herd`, `sheeps.bot`, `sheeps.run`, `sheeps.op`).
4. Recover work items whose lease expired; issue higher fencing tokens.
5. Resume schedules from `next_fire_at`; apply `catch_up`.
6. Resume pollers from `last_committed_cursor`; dedupe the same page.
7. Resume wake subscriptions from `last_seq`.
8. Start `healthz` early; set `readyz=true` only after reconciliation.
9. Expire gates past their TTL; never revive an expired approval.

Rules:

- Accepted work survives a crash.
- In-flight effects are reconciled before retry.
- A stale worker cannot commit after a takeover.
- A missed schedule is recorded, not silently run late.
- A shutdown never deletes queued work or rewrites audit.
- A schema migration is a drain-and-resume operation; a failed migration leaves the old state readable and refuses new work.

### 3.14 Guarantees

| id | guarantee | limit |
|---|---|---|
| G1 | one writer per state directory | HA with multiple writers is not supported |
| G2 | an acknowledged request is durable | acknowledgement means commit, not completion |
| G3 | delivery is at-least-once | exactly-once is not promised |
| G4 | at most one active claim per work item | requires lease + fencing, not wall-clock trust |
| G5 | one occurrence per `(schedule_id, scheduled_for)` | catch-up policy decides missed windows |
| G6 | a stale worker cannot commit | every write checks fencing token and epoch |
| G7 | blocked is not reclaimed as dead | only an expired lease triggers takeover |
| G8 | no success without `op_id` and evidence | a model claim is not evidence |
| G9 | `unknown` never becomes `succeeded` by timeout | only reconciliation changes it |
| G10 | no automation token can approve | approval is human-only |
| G11 | no raw `hc`, shell, host file, or secret value is exposed | server never holds a `HerdrClient` |
| G12 | cursors never skip a gap silently | gap or expiry is explicit |
| G13 | auth, policy, and dependency failures fail closed | no permissive fallback |
| G14 | accepted work survives graceful shutdown; crash recovery reconciles leases before new claims | in-flight effects may be `unknown` |
| G15 | a team objective is done only with evidence | a model claim or a timeout cannot close it |

Non-guarantees:

- exactly-once execution;
- zero missed schedules during downtime (unless catch-up is enabled);
- real-time wake-up;
- global ordering across workspaces;
- protection from a compromised host or root;
- unlimited queue depth, SSE clients, tool output, or history.

## 4. Transport: HTTP, SSE, and webhooks

### 4.1 HTTP rules

- HTTP/1.1 and HTTP/2 over `rustls` in remote mode; no OpenSSL runtime dependency.
- JSON only for control endpoints; `application/json; charset=utf-8`.
- Default maximum body: **256 KiB for webhooks** and **1 MiB for API and MCP**, with lower per-route caps allowed. The product contract's 256 KiB webhook cap wins over a larger global default.
- Request timeout: 30 s for control; SSE has no request timeout but has heartbeat and idle limits.
- `X-Request-Id` is accepted if valid; otherwise generated. It is echoed and recorded in audit and logs.
- Reject conflicting `Content-Length`/`Transfer-Encoding`, duplicate `Content-Length`, and malformed framing before routing.
- No query-string secrets. Webhook routes reject query parameters other than an explicitly signed cursor.
- CORS is disabled by default. Browser use requires an explicit origin allowlist.
- Compression is accepted only within limits; decompressed size is capped.
- API version is in the path (`/v1`). Additive fields are compatible; a breaking change needs `/v2`.

### 4.2 Endpoints

| method | path | authentication | scope | idempotency | success |
|---|---|---|---|---|---|
| `POST` | `/v1/hooks/{hook_id}` | hook HMAC | hook binding | `Idempotency-Key` or derived body hash | `202` + delivery receipt; duplicate `200` |
| `GET` | `/v1/deliveries/{delivery_id}` | bearer token | `read` | n/a | `200` delivery + `run_id` when materialized |
| `POST` | `/v1/runs` | bearer token | `run:create` | `Idempotency-Key` required | `202` + run |
| `GET` | `/v1/runs/{run_id}` | bearer token | `read` | n/a | `200` snapshot |
| `GET` | `/v1/runs/{run_id}/result` | bearer token | `read` | n/a | `200` receipt or `409` not terminal |
| `GET` | `/v1/runs/{run_id}/events` | bearer token | `read` | n/a | `200` SSE |
| `POST` | `/v1/runs/{run_id}/cancel` | bearer token | `run:control` | required | `202`/`409`; a2 gate |
| `GET` | `/v1/events` | bearer token | `read` | n/a | `200` SSE, workspace stream |
| `POST` | `/v1/automations/{id}/trigger` | bearer token | `run:create` + automation allowlist | required | `202` |
| `GET` | `/v1/automations` | bearer token | `read` | n/a | `200` page |
| `POST` | `/v1/tools/{tool}/invoke` | bearer token | `tool:<name>` | required for writes | `200`/`202` |
| `POST`/`GET`/`DELETE` | `/v1/mcp` | bearer token | per-call `read`, `run:create`, `config:draft`, or `tool:<name>` | MCP request id / `_meta` key | MCP response/stream |
| `GET` | `/healthz` | none or loopback | n/a | n/a | `200` liveness |
| `GET` | `/readyz` | loopback | n/a | n/a | `200` ready or `503` |
| `POST` | `/v1/approvals/{id}/decision` | human session only | n/a | decision id | `200`/`409`; disabled in remote v1 |

`POST /v1/approvals/{id}/decision` is reserved for the local human surface. It is not available to automation tokens and is disabled by default in remote mode. Approval through a channel is opt-in by policy and never `a3`.

### 4.3 SSE

SSE streams durable **domain** events, never raw `hc` events:

```text
event: run.status
id: 01JWS...:1042
retry: 3000
data: {"run_id":"01JRUN...","state":"waiting_approval","approval_id":"01JAP...","seq":1042}
```

- Event `id` is the workspace event sequence (`workspace_id:seq`), not a connection-local counter.
- `Last-Event-ID` resumes after that sequence. If the sequence is older than retention, return `409 E_CURSOR_EXPIRED` with a snapshot URL; the client re-reads the run and reconnects.
- Heartbeat comment every 15 s; an idle connection beyond 5 minutes closes with a retry hint.
- Backpressure: per-connection bounded buffer; a slow client is disconnected, not allowed to block the hub. The client resumes from `Last-Event-ID`.
- One durable event stream fans out to all clients; the server does not open one `hc` subscription per SSE client.
- `retry:` is advisory; clients use jitter.
- A terminal run event is followed by a `result` event with the receipt.
- SSE payloads are redacted; no prompt text, terminal scrollback, secret value, or full artifact by default.
- MCP streams are separate and follow the MCP session rules; they do not reuse the domain SSE cursor.

### 4.4 Webhooks

Inbound webhooks are the primary push path:

- route is scoped to one `hook_id` and one workspace; the hook belongs to a source;
- the hook has a secret reference in the keyring and a key id;
- verification happens before JSON parsing, size acceptance, or automation matching;
- the request transaction stores the delivery, the normalized event, the idempotency key, and the audit row, then returns `202`; it does **not** filter or start a run inline;
- automation matching happens from the durable inbox in the autonomy runtime; a filter error is a delivery outcome, not an HTTP error for the sender;
- a duplicate key/body returns `200` with the original delivery receipt, not a second delivery or run;
- an unsigned or mis-signed request is rejected before any state write;
- webhook payloads are untrusted; they can select only fields through an automation filter, never a tool, workspace, template, or policy;
- provider-native signatures (for example, a GitHub `X-Hub-Signature-256`) are handled by a source adapter that normalizes to the same verified envelope; the server never trusts an unsigned provider header.

### 4.5 Outbound callbacks

Callbacks are transactional outbox deliveries:

- signed with the same HMAC scheme and a per-subscription secret;
- headers: `Sheeps-Event`, `Sheeps-Delivery`, `Sheeps-Timestamp`, `Sheeps-Key-Id`, `Sheeps-Signature`;
- retries with bounded exponential backoff and jitter, 8 attempts over 24 h by default; `2xx` is success; `408`/`429`/`5xx` retry; other `4xx` dead-letter;
- redirects are disabled; destinations are allowlisted; private and metadata addresses are blocked;
- a callback delivery has its own idempotency key; the receiver should dedupe by it;
- `run.succeeded` is sent only with a receipt and evidence; `run.unknown` is sent as unknown.

### 4.6 MCP transport

- **Remote/local client:** `/v1/mcp` implements MCP Streamable HTTP: `POST` for messages, optional `GET` SSE stream, `DELETE` to end a session, `Mcp-Session-Id`, and `MCP-Protocol-Version`.
- **Sandbox bridge:** inside a sandbox, a local MCP bridge speaks stdio to the agent CLI and forwards to the coordinator over a private Unix socket with a tool token. The model never receives HTTP credentials.
- **Origin validation:** required for Streamable HTTP; local mode binds loopback only; remote mode uses an explicit origin allowlist.
- **No raw proxying:** an MCP `tools/call` is re-authorized by `ToolGateway`; a tool absent from the token binding is absent from `tools/list` **and** denied if called directly.
- **Session limits:** one session per token binding unless policy allows more; bounded open streams; idle timeout; revocation closes sessions immediately.

### 4.7 Rate limits and quotas

Limits are layered so one sender, token, workspace, or route cannot exhaust the flock:

| layer | default shape | purpose |
|---|---|---|
| global | connection and request budget | protect the process |
| source | deliveries/minute, burst, max body | protect webhook ingress |
| token | requests/minute, concurrent runs, tool calls/minute | bound one integration |
| workspace | active runs, queued items, writes | keep flock capacity fair |
| route | per-route concurrency | protect expensive paths |
| stream | SSE connections, MCP sessions, idle timeout | protect memory and sockets |

Rules:

- token buckets refill continuously; limits are configuration, not hard-coded;
- `429` includes `Retry-After` and `RateLimit-Limit` / `RateLimit-Remaining` / `RateLimit-Reset`;
- rate-limit rejection happens **before** acceptance; work already committed is never dropped;
- `503` is used when the coordinator is draining or the store is unavailable, with `Retry-After`;
- a per-workspace budget prevents one workspace from starving another; priority still favors humans;
- cost budgets (`tokens`, provider calls) are separate from request rate limits and are checked before each provider call;
- rate-limit denials are audited and counted by layer;
- a token that repeatedly hits limits can be throttled or disabled by a human, never silently widened.

## 5. Authentication and authorization

### 5.1 Principal classes

| class | credential | identity | may |
|---|---|---|---|
| webhook hook | HMAC + hook secret | `hook:<id>@<workspace>` | submit verified deliveries for allowed events |
| API/MCP client | scoped bearer token (+ optional mTLS) | `token:<id>@<workspace>` | only its scopes and workspace |
| human approval | local TUI/CLI session | `human:pastor` | approve, deny, step-up |
| internal coordinator | private UDS + peer credentials | `system:coordinator` | deterministic transitions |

No class is interchangeable. A token cannot become a human, and a webhook cannot become a token.

### 5.2 HMAC for webhooks

Headers follow the product contract:

```http
Sheeps-Key-Id: key_...
Sheeps-Timestamp: 1795000000
Sheeps-Signature: t=1795000000,v1=<lowercase hex>
Sheeps-Event: github.push
Sheeps-Delivery: 01JDELIVERY...
Idempotency-Key: github:push:9f1c2a7d
```

Canonical string:

```text
signed_payload = timestamp + "." + raw_request_body_bytes
v1             = lowercase_hex(HMAC-SHA-256(secret, signed_payload))
```

Rules:

- HMAC-SHA-256 over the **exact received bytes**, before JSON parsing or re-serialization; lowercase hexadecimal; constant-time comparison.
- Timestamp is Unix seconds; default accepted skew is 300 s, configurable within 60–600 s.
- Two `v1` values are accepted during key rotation. The old key remains valid for 24 h as `retiring`; both keys are visible in `sheep automation show`.
- Key id selects the hook and key; the secret is resolved from the keyring, never from the database or the request.
- Missing, duplicate, malformed, stale, or wrong signature => `401 E_SIGNATURE`; no body parsing, no automation matching, no state write. The audit reason distinguishes `missing`, `stale`, `key_unknown`, and `signature_mismatch` without telling the sender which part failed.
- The `Sheeps-Event` header is routing data, not authority; a future `v2` signature may bind method, path, and event, but v1 follows the product contract.
- Signature failures are audited with hook, key id, and digest, never the body or secret.
- Body size is enforced while reading; 256 KiB for hooks, and a `Content-Length` claim is not trusted alone.

### 5.3 Scoped tokens

Token shape:

```text
tok_<opaque>
```

- The server stores only a hash of the token; comparison is constant-time.
- A token resolves to exactly one `workspace_id`. A body or header with another workspace is `E_WORKSPACE`.
- Scopes follow the product contract:

| scope | grants | ceiling |
|---|---|---|
| `read` | list, inspect, timeline, result, artifact, redacted logs, SSE | a0 |
| `run:create` | create a run or dispatch an allowlisted automation | a1; a2 if the target fence is `act` |
| `run:control` | tell, pause, resume, cancel | a1; cancel a2 |
| `config:draft` | create drafts of automations, routines, and templates | a2; human confirmation required |
| `tool:<name>` | one hosted or connector tool, one direction | the tool's class |
| `admin` | never issued to API, MCP, or CI; human TUI/CLI only | a3 |

- Explicitly absent: `approval.grant`, `approval.deny`, `policy.write`, `audit.write`, `token.create`, `grant.apply`, `share.accept`, `secret.read`, `herdr.raw`, `shell`.
- Token constraints: sheep allowlist, tool allowlist, max concurrent runs, max run duration, budget, TTL, workspace, optional source CIDR, optional `on_behalf_of`. A request cannot widen a constraint.
- No wildcard: an empty allowlist grants nothing. `read` does not imply `run:create`.
- Lifecycle: created by a human, shown once, hashed at rest, TTL mandatory (default 24 h, maximum 30 days for CI), revocable immediately, `last_used_at` recorded, rotation with overlap.
- Revocation is checked on every request and every MCP tool call; an in-flight run started under a revoked token is cancelled or drained per policy, but already-dispatched external effects are reconciled, not undone.
- Audit records `token_id`, not the token; `on_behalf_of` is context, not a credential.

### 5.4 Human approvals

- Approval is never a token scope.
- `a2` requires a human decision on the exact payload; `a3` requires local step-up and, in a solo install, the documented degraded double confirmation.
- Remote mode does not enable `a3` through HTTP; the human uses the local TUI/CLI.
- A human session is established locally with peer credentials and a TTY; remote OIDC is a later phase, not v1.
- A decision is bound to `(approval_id, op_hash, run_id, workspace_id, policy_version, grant_version, expires_at)`.
- First decision wins; a second decision returns `409 E_APPROVAL_DECIDED`.
- An expired gate cannot be revived by a replay; a new request is required.
- Denial with a reason returns as context and is audited; denial is never retried as a transient failure.

### 5.5 Local peer authentication and remote TLS

- **Local:** private Unix socket (`0700` directory, `0600` socket) with peer uid/gid checks; optional loopback TCP for tools that cannot use UDS. Loopback still requires a token or HMAC for non-CLI clients.
- **Remote:** explicit `mode = "remote"`, TLS terminated by the server or a trusted reverse proxy, `require_https = true`, trusted proxy CIDRs, host allowlist.
- Remote startup refuses: no TLS/proxy, wildcard bind without explicit confirmation, no token/HMAC configured, or an attempt to expose admin/approval routes.
- `hc` is never bound to the remote listener; the server does not proxy `hc`.
- mTLS is optional for high-trust machine clients; it complements, never replaces, scoped tokens.

### 5.6 Authorization path

```text
authenticate credential
  → resolve exactly one workspace
  → resolve principal and token/hook binding
  → check route scope and resource scope
  → canonicalize request
  → Policy Engine authorize
  → a2/a3? open gate; stop before effect
  → OperationService (idempotency, transaction, outbox, audit)
  → dispatch
```

Deny is the default at every step. An internal error denies.

## 6. Replay protection and idempotency

### 6.1 Webhook replay protection

`webhook_deliveries` stores:

```text
delivery_id (dlv_...), hook_id, source_delivery_id?, idempotency_key,
body_sha256, received_at, status, response_status,
response_digest, run_id?, expires_at
```

Order of checks:

1. signature and key id;
2. timestamp skew;
3. body size;
4. idempotency key (sender `Idempotency-Key`, else `sha256(event_type + "\n" + raw_body)`; `Sheeps-Delivery` is correlation, not the dedupe key);
5. duplicate and digest comparison.

Outcomes:

- new delivery: persist and return `202` with `delivery_id`, `status`, and `duplicate: false`; matching and run creation happen later from the inbox;
- same key + same body: return `200` with the original `delivery_id` and `duplicate: true`, no second delivery or run;
- same key + different body: `409 E_IDEMPOTENCY_CONFLICT`, audit, no state change;
- stale timestamp: `401 E_SIGNATURE`, even if the key is known;
- unknown hook: `404 E_NOT_FOUND`; paused/archived hook: `403 E_HOOK_DISABLED`;
- malformed body or missing event: `400 E_BAD_REQUEST`; non-JSON: `415 E_UNSUPPORTED_MEDIA_TYPE`; too large: `413 E_PAYLOAD_TOO_LARGE`.

Replay state is persistent and survives restarts. Dedupe keys live for 24 h by default and 7 days for webhook keys; payload retention is separate. Pruning is bounded and audited. An in-memory cache is an optimization only.

### 6.2 API idempotency

- `Idempotency-Key` is required for `POST /v1/runs`, automation triggers, cancel, and mutating tool calls.
- Key scope: `sha256(principal_id || method || route || workspace_id || client_key)`.
- Stored: canonical request hash, status, response headers/body digest, resource id, state, expiry.
- Same key + same hash: replay the stored response, including `run_id`; no second effect.
- Same key + different hash: `409 E_IDEMPOTENCY_CONFLICT`, audit.
- Same key while the first request is still committing: `409 E_IN_FLIGHT` with `Retry-After`; once committed, replay the receipt.
- Default retention: 24 h for runs and tool calls; 7 days for webhook idempotency keys.
- A read request does not need idempotency.
- Idempotency at the HTTP edge is transport dedupe. The coordinator still enforces `operations(idempotency_key)`; both must agree.

### 6.3 Operation idempotency

The canonical operation key remains:

```text
sha256(capability || canonical_args || workspace_id || share_id || intent_id || policy_version)
```

- Unique index on `operations(idempotency_key)`.
- A retry that reaches the same operation returns the existing `op_id` and state.
- A retry that changes arguments is a new operation and may need a new gate.
- An approval is bound to the operation hash; changing arguments invalidates it.
- `unknown` operations are reconciled, never re-executed blindly.

### 6.4 Delivery semantics

| path | guarantee | dedupe |
|---|---|---|
| signed webhook | at-least-once | `(hook_id, idempotency_key)` + digest |
| API create | at-least-once | client idempotency + operation key |
| poller item | at-least-once | `(source_id, external_id)` |
| domain wake | at-least-once | subscription cursor + wake key |
| outbound callback | at-least-once | `Sheeps-Delivery` |
| tool call | at-least-once attempt, once-only effect when idempotent | operation key |
| approval decision | once | approval id + decision hash |

Exactly-once is never claimed. The product promise is **at-least-once delivery with once-only effects where idempotency is enforceable**.

## 7. Queue, outbox, and consistency

### 7.1 Atomic acceptance

One transaction contains:

```text
webhook path:
  delivery + normalized event + inbox row + audit event
API run path:
  idempotency row + run (queued) + work item + audit event
effect path:
  operation + outbox row + audit event
```

The HTTP handler returns `202` only after commit. If the commit fails, the request fails and no work is accepted. A webhook does not start a run inline: the autonomy runtime matches the inbox row to an automation and creates the run in its own transaction. The delivery status endpoint exposes the resulting `run_id`.

### 7.2 Outbox and inbox

- **Outbox:** external effects (callbacks, channel posts, pushes) are rows written in the same transaction as state. The dispatcher marks `dispatched_at` before the effect, then confirms. A crash leaves a row for reconciliation.
- **Inbox:** verified inbound triggers are durable before processing. Re-processing is deduped.
- **At-least-once:** the dispatcher may deliver twice; the receiver must dedupe by delivery id.
- **Ordering:** per aggregate, not global. A run's events are ordered; two workspaces are independent.
- **Poison messages:** after bounded attempts, move to dead-letter with the last error, payload hash, and audit; never loop forever.
- **Lag:** outbox lag is a first-class metric and alert.

### 7.3 Crash points

| crash point | result | recovery |
|---|---|---|
| before signature verification | no state | client retries |
| after verification, before transaction | no state | client retries; delivery not stored |
| inside transaction | rollback | retry; no partial run |
| after commit, before `202` | delivery or run exists | client retries; idempotency returns the same resource |
| after dispatch marker, before effect | operation `dispatched` | reconcile by label/read; maybe re-dispatch with same key |
| after effect, before confirmation | operation `unknown` | reconcile; never blind retry |
| after commit, before SSE | event durable | SSE resumes from cursor |
| during shutdown | lease released or expires | recovery reclaims |

## 8. Approvals and gates

A gate is a first-class object, not a prompt in a chat. Its canonical id is `approval_id`; product copy and external agent responses may label the same object a gate and expose `gate_id`. Product delivery state `waiting_gate` corresponds to run state `waiting_approval` and runtime state `blocked`; `denied` and `expired` are terminal for that delivery.

- exact action, exact target, exact arguments, canonical hash;
- requester, source (webhook, API, automation, team), workspace, policy version, grant version;
- TTL (default 15 min), expiration, what will change, what will not change;
- evidence available at decision time;
- a human approver distinct from the requester; a bot never approves;
- `a2` single human, `a3` step-up + double confirmation; `a3` never through a remote channel;
- decision is atomic with the operation transition and the audit event.

Flow:

```text
run needs an external effect
  → ToolGateway classifies a2
  → Approval Service creates approval (pending)
  → run state = waiting_approval; runtime = blocked; heartbeat continues
  → SSE approval.required
  → human approves or denies in the local surface
  → decision transaction: approval + operation + outbox + audit
  → approved: dispatch; denied: context to the run; expired: cancel, no effect
```

Rules:

- An automation can request a gate; it cannot create a decision.
- A token with `run:create` cannot approve the run it created.
- A capataz can propose; it cannot approve.
- A gate expiry is not a retry trigger; it is a terminal `cancelled(approval_expired)` for that effect.
- A second decision is `409`, not a silent override.
- The approval card shows `unknown` and pending items; it never claims success in advance.

## 9. Tool and MCP hosting

### 9.1 Sheeps as an MCP server

- `/v1/mcp` exposes a **filtered catalog** for the token binding.
- `tools/list` omits tools outside the grant; `tools/call` re-authorizes and denies absent tools with `E_UNKNOWN_TOOL`.
- Read tools are `a0`; reversible mutations `a1`; external effects `a2+` do not perform the effect. An MCP gate is returned as a tool error `E_APPROVAL_REQUIRED` with `approval_id`/`gate_id` and no external effect; the HTTP tool route uses `202` with `approval_id`. MCP requests never use HTTP `202` as a substitute for a JSON-RPC response.
- Mutating tools require an idempotency key in `_meta.sheeps.idempotency_key`; the server maps the MCP request id and session for tracing.
- Results include `op_id`, `workspace_id`, `state`, `evidence`, `provenance`, and `trust`.
- No tool exposes `shell`, `exec`, raw `hc`, host files, secret values, approval decisions, policy writes, or audit writes.
- Rate limits and concurrency are per session and per token.

### 9.2 Sheeps as an MCP host

Pinned MCP servers run in the connector broker, outside the sandboxes:

- manifest with transport (`stdio` or Streamable HTTP), command/URL, pinned version or digest, capabilities, timeouts, output limit, egress allowlist, and secret references;
- disabled by default; installation and updates are human `a2`; unsigned or unpinned servers are refused;
- stdio servers run under a dedicated OS user or container, no host secrets, no Docker socket, tree-killed on exit;
- HTTP servers require TLS, no redirects, private/metadata IP blocking, DNS rebinding protection, and a response size cap;
- tool names are namespaced (`mcp:<server>:<tool>`); output is untrusted and tagged;
- a server cannot request a tool outside its manifest; secrets are injected by reference, never handed to the model;
- a crashed server is restarted with backoff; a poisoned server is disabled and audited.

### 9.3 Generic tool invocation

`POST /v1/tools/{tool}/invoke` uses the same `ToolGateway` as MCP and the internal bridge:

- canonicalize arguments, resolve workspace and target, authorize, classify;
- `a2`/`a3` returns `202` with `approval_id`;
- `a0`/`a1` may return `200` with a result or `202` if asynchronous;
- every call has an `op_id`, idempotency key, and audit event;
- no arbitrary HTTP fetch or shell through this route.

## 10. Automations

An automation is a typed, versioned rule: **when** a trigger matches, **what** run to create, with **which** constraints.

```toml
[automation]
id = "issue-fix"
workspace = "01J...ops"
enabled = true
version = 3

[automation.trigger]
kind = "webhook"              # webhook | schedule | poll | event | manual | mcp
source = "github"
event = "issues.labeled"
filter = 'payload.label.name == "sheep:fix"'

[automation.action]
kind = "run"
template = "fixer"
task = "fix issue {{ payload.issue.number }}"
pasture = "01J...payments"

[automation.limits]
overlap = "skip"              # skip | queue | coalesce
catch_up = "skip"
max_attempts = 3
max_depth = 1
budget = "run-default"
batch_window_seconds = 0
```

Actions are ordered and typed: `run` (start a sheep), `notify` (pastor/channel), `forward` (signed outbox callback), and `tool` (hosted/connector call). A maximum of five actions, at most three `run` actions, and `run` plus `tool` are not combined in one automation. Every action has its own class, timeout, retry policy, and failure record; a failed later action never rewrites an earlier run result.

Rules:

- **Typed fields, no free-form code.** Filters use a restricted expression language over a JSON payload: JSON pointers, equality, membership, and numeric comparison. No `eval`, no shell, no templates that choose a workspace/tool/policy.
- **One trigger, one workspace.** Fan-out is multiple actions, not multiple triggers. An `mcp` trigger is an authenticated external agent dispatching an allowlisted automation; it creates a delivery, not a second authority path.
- **One pipeline.** Webhook, poll, schedule, event, manual, and MCP triggers all produce a durable delivery and a work item through the same filter, dedupe, retry, gate, and audit path. There is no privileged "direct run" shortcut for automations.
- **Template mapping:** interpolated values come only from allowlisted payload paths and are treated as data. A payload cannot inject a tool, template, workspace, or approval class.
- **Freeze on accept:** a run records the automation version, trigger id, source item ids, and policy snapshot. Editing the automation does not change an accepted run.
- **Lifecycle:** create/update/enable/disable/delete requires a human (`a2`); a bot may propose but not apply. Product copy shows `p1`/`p2` for automation edits; they map to `a1`/`a2` here, and widening is always `a2`. Disable stops new wakes; it does not delete history.
- **Loop prevention:** an automation-triggered run does not re-trigger the same automation by its own events; depth and rate are bounded; a cycle is rejected.
- **Missed windows:** recorded as `missed`, never silently moved. `run_once` and `run_all` are explicit.
- **Batch:** `batch_window_seconds` combines items into one run and keeps every item id for dedupe and audit.
- **Dead-letter:** repeated failure disables the automation after a threshold and notifies the pastor; it does not retry forever.
- **Observability:** every wake records trigger, source, dedupe key, decision (`run`/`skip`/`coalesce`/`gate`), and run id.

## 11. Isolation and security

### 11.1 Boundaries

- Server process outside the sandboxes; it can reach the private coordinator socket, not the other way around.
- Each run still executes in its profile (trusted local, sandbox, or remote); the server does not widen it.
- The server never mounts the state directory into a sandbox; the MCP bridge uses a scoped tool token.
- The connector broker is the only path to external services; it runs outside sandboxes.
- Human approvals remain local; remote mode cannot approve `a3`.

### 11.2 Threat table

| attack | control | result |
|---|---|---|
| forged webhook | HMAC, key id, constant-time compare | `401`, audit, no state |
| body tampering | HMAC over the exact raw bytes | `401`, audit |
| replay of an old delivery | timestamp + delivery store | `401`/`409`, no second run |
| same key, different body | digest comparison | `409 E_IDEMPOTENCY_CONFLICT` |
| token theft | short TTL, scope, workspace, revocation | limited blast radius; audit |
| token used in another workspace | workspace from token, body ignored | `403 E_WORKSPACE` |
| approval replay | approval hash + TTL + first decision | `409`, no effect |
| automation tries to approve | no scope, no route | `403`, audit |
| prompt injection in payload | content never creates intent/authority | at most a scoped run; gate remains |
| SSRF via callback/MCP URL | allowlist, private IP block, no redirects, DNS pinning | blocked |
| DNS rebinding to local MCP | Origin validation, loopback bind, token | blocked |
| request smuggling | strict framing, duplicate header rejection | `400` |
| slowloris | header/body timeouts, connection caps | connection closed |
| oversized JSON / depth bomb | byte cap, depth cap, parser limits | `413`/`400` |
| SSE resource exhaustion | connection cap, bounded buffers, idle close | slow client disconnected |
| MCP tool not in grant | filtered list + call re-authorization | `E_UNKNOWN_TOOL` |
| malicious MCP server | pinned digest, sandbox, egress allowlist, output cap | contained/disabled |
| queue flooding | rate limit, queue cap, coalescing, backpressure | `429`/`503` for unaccepted work |
| stale worker writes | lease + fencing token + epoch | rejected, audit |
| duplicate schedule | unique dedupe key | one occurrence |
| clock skew | server time, skew window, monotonic timers | explicit rejection, not silent |

### 11.3 Secret handling

- HMAC secrets and callback secrets are keyring references, never TOML values, SQLite values, URLs, logs, or errors.
- Token secrets are shown once and stored hashed.
- Provider and MCP credentials are injected by reference; the model never sees the value.
- Logs redact `Authorization`, `Cookie`, `Sheeps-Signature`, and any `secret://` value; `Sheeps-Key-Id` is an identifier and may be logged.
- Error bodies do not reveal whether a workspace, token, or key exists beyond the stable error code.
- `doctor` and `server status` show presence/absence, not values.

### 11.4 DoS and resource limits

- max body, max header count/size, max URL length, max JSON depth, max SSE connections, max MCP sessions, max queue depth, max in-flight runs, max tool output, max poll items/pages.
- per-IP, per-source, per-token, per-workspace, and global token buckets.
- fair scheduling across workspaces; a single workspace cannot consume the whole flock.
- disk full: fail new work with `503 E_UNAVAILABLE`, keep reads and audit; never half-write.
- backpressure is explicit: `429` with `Retry-After` before acceptance, or `503` when the coordinator is draining.

## 12. Audit and observability

### 12.1 Audit

Every accepted, rejected, or failed request writes a structured event in the workspace chain:

```text
event_id, occurred_at, prev_hash, hash, workspace_id,
principal, on_behalf_of, hook_id, source_id, token_id, delivery_id,
action, decision, deny_reason, object_kind, object_id,
run_id, op_id, approval_id, request_hash,
policy_version, grant_version, result, error_code, redactions
```

- append-only, hash-chained, atomic with the state change;
- no body, prompt, terminal content, or secret value: store digests and metadata;
- signature failures, replay attempts, rate-limit denies, token misuse, and missing scopes are all audited;
- a cross-workspace operation writes both chains with one correlation id;
- retention defaults: audit 1 year, transcripts 30 days; configurable;
- `audit.query` is scoped and redacted; broad export is human `a3`.

### 12.2 Logs

Structured `tracing` with:

```text
request_id, hook_id, source_id, token_id, workspace_id, run_id,
work_item_id, attempt, op_id, approval_id, delivery_id,
event_seq, lease_owner, fencing_token, outcome, latency_ms
```

Never log the token, signature secret, body, prompt, or file content. Redaction is tested.

### 12.3 Metrics

- HTTP: requests by route/status, p50/p95/p99 latency, auth failures, replay rejects, rate-limit rejects, body-too-large.
- Queue: depth by workspace/priority, age, claim latency, lease expiries, takeover count, dead-letter count.
- Scheduler: due-to-materialize latency, missed windows, catch-up runs, jitter, duplicate suppressions.
- Pollers: poll duration, items per poll, cursor lag, `not_modified`, backoff state, `resync_required`.
- Wakes: pending wakes, coalesced wakes, wake-to-claim latency, lost/gap count.
- Runs: time to first output, active by sheep/workspace, blocked time, approval latency, success/failure/retry, cost.
- SSE: connections, slow-client disconnects, resume failures, cursor-expired.
- Outbox: lag, attempts, dead-letter, callback failures.
- MCP: sessions, tool calls, denials, tool latency, server restarts.
- Heartbeat: stale leases, unknown runs, reconciliation outcomes.
- Health: `readyz`, dependency versions, migration state, disk.

### 12.4 Traces

OpenTelemetry spans for `http.request`, `auth`, `replay`, `idempotency`, `policy`, `approval`, `queue.claim`, `run.execute`, `tool.call`, `mcp.call`, `outbox.deliver`, `sse.publish`. Attributes are ids and hashes, never content.

### 12.5 Alerts

- signature failure spike;
- replay spike;
- queue age above SLO;
- outbox lag above SLO;
- stale lease/takeover spike;
- SSE resume failures;
- approval wait above SLO;
- dead-letter growth;
- disk below threshold;
- `hc` generation mismatch;
- `readyz` false for more than 2 minutes.

## 13. Local and remote modes

| dimension | local (default) | remote (opt-in) |
|---|---|---|
| bind | Unix socket + optional loopback | explicit interface behind TLS |
| auth | peer uid + token/HMAC for non-CLI | token/HMAC + TLS; optional mTLS |
| webhooks | local relay or loopback | public signed endpoint |
| approvals | TUI/CLI, step-up | TUI/CLI local; HTTP decision disabled in v1 |
| exposure | no public listener | public listener with strict limits |
| `hc` | private, never exposed | private, never exposed |
| trust | single user/host | network is hostile |
| default | enabled only when requested | refuses to start without TLS/auth |

### 13.1 Configuration

```toml
[server]
# The default is off. `sheep server start` enables this block.
enabled = true
mode = "local"                       # local | remote
bind = "unix:///run/user/1000/sheeps/default/server.sock"
loopback = "127.0.0.1:7717"          # optional
public_url = "http://127.0.0.1:7717"
max_body_bytes = 1048576
sse_retention_hours = 24
request_timeout_seconds = 30
shutdown_grace_seconds = 20

[server.remote]
# used only when mode = "remote"
bind = "0.0.0.0:8443"
tls = "proxy"                        # proxy | terminate
require_https = true
trusted_proxies = ["127.0.0.1/32"]
allow_origins = ["https://ci.example.com"]

[[server.hooks]]
id = "hk_7f3a9c2e"
source = "github"
workspace = "01J...ops"
key_id = "key_01J..."
secret = "secret://SHEEPS_GITHUB_WEBHOOK"
max_skew_seconds = 300
allowed_events = ["issues", "pull_request"]

[autonomy]
enabled = true
tick_ms = 1000
heartbeat_ms = 10000
lease_ttl_ms = 30000
max_attempts = 3
shutdown_grace_seconds = 20

[[autonomy.schedules]]
id = "weekday-review"
workspace = "01J...ops"
automation = "weekday-review"
cron = "0 8 * * 1-5"
timezone = "America/Sao_Paulo"
overlap = "skip"
catch_up = "skip"
```

### 13.2 Startup validation

Refuse to start when:

- `mode = "remote"` and TLS/proxy is absent or `require_https = false`;
- a public bind is configured without a token or webhook secret;
- the state directory is already owned by another coordinator;
- the `hc` generation is unsupported;
- migrations fail;
- the keyring is unavailable for a configured secret;
- a webhook source names a workspace the server cannot resolve;
- an approval route would be exposed without a human session policy.

Warn, but allow, for: loopback TCP enabled, jitter disabled, catch-up `run_all`, long token TTL, broad token tool allowlist.

## 14. Compatibility with herdr-core

The server is an adapter above `HerdrPort`, never a replacement:

- it calls `Run Coordinator -> HerdrPort -> hc`; it never calls `hc` directly;
- runs carry labels `sheeps.herd`, `sheeps.bot`, `sheeps.run`, `sheeps.op`, `sheeps.workspace`; reconciliation uses labels, not names;
- SSE streams **domain** events derived from the Sheeps database; it does not expose the `hc` event cursor;
- `hc` events are signals; the Sheeps database is the source of truth;
- `missed` or `events_lost` marks the view stale, triggers a snapshot reconciliation, and emits `run.reconciling`;
- `hc` restart or update preserves holders; the server reconnects and reconciles; a lost program is not retried implicitly;
- `idle`/`done` are not success; the server returns `unknown` until evidence exists;
- terminal attach is not exposed over HTTP; a human uses `sheep attach` locally;
- terminal scrollback is not streamed; only structured, redacted domain events;
- compatibility is checked at startup: `hc 0.1.22`, protocol generation 1, required methods. A mismatch is `E_DEPENDENCY`; `readyz` is false and remote mutations are refused;
- optional methods are detected at runtime; a missing method degrades explicitly, not silently;
- the server never uses `hc` documents as a database, never shares a `HerdrClient` with a model, and never passes `HC_SESSION` to an external caller.

## 15. API contracts and errors

### 15.1 Error shape

```json
{
  "error": {
    "code": "E_RATE_LIMIT",
    "message": "workspace run limit reached",
    "request_id": "01JREQ...",
    "retryable": true,
    "retry_after_ms": 1000
  }
}
```

No stack traces, no internal paths, no secret values, no oracle for workspace/token existence beyond the stable code.

### 15.2 Stable codes

| code | HTTP | retryable | meaning |
|---|---|---|---|
| `E_SIGNATURE` | 401 | no | missing, wrong, or stale HMAC |
| `E_TOKEN_INVALID` | 401 | no | missing, expired, or revoked token |
| `E_SCOPE` | 403 | no | scope not granted |
| `E_WORKSPACE` | 403/404 | no | workspace mismatch or unbound |
| `E_HOOK_DISABLED` | 403 | no | hook paused, archived, or source not allowed |
| `E_NOT_FOUND` | 404 | no | unknown hook, run, delivery, or tool |
| `E_POLICY_DENIED` | 403 | no | policy denied |
| `E_RATE_LIMIT` | 429 | yes | rate, concurrency, or queue limit |
| `E_PAYLOAD_TOO_LARGE` | 413 | no | body or decompressed size exceeded |
| `E_UNSUPPORTED_MEDIA_TYPE` | 415 | no | not JSON |
| `E_BAD_REQUEST` | 400 | no | malformed or out-of-range input |
| `E_IDEMPOTENCY_CONFLICT` | 409 | no | same key, different request |
| `E_IN_FLIGHT` | 409 | yes | same key still committing |
| `E_CLAIMED` | 409 | yes | work item owned by another lease |
| `E_APPROVAL_REQUIRED` | 202 | n/a | gate opened; not an error |
| `E_APPROVAL_EXPIRED` | 409 | no | gate expired; no effect |
| `E_APPROVAL_DECIDED` | 409 | no | decision already made |
| `E_DEADLINE` | 504 | no | queue or run deadline exceeded |
| `E_CURSOR_EXPIRED` | 410 | no | SSE/source cursor outside retention |
| `E_UNAVAILABLE` | 503 | yes | draining, disk full, dependency down |
| `E_DEPENDENCY` | 503 | yes | `hc`/MCP/database incompatible |
| `E_CANCELLED` | 409 | no | run or work item cancelled |
| `E_UNKNOWN_TOOL` | 404 | no | tool absent from catalog/grant |
| `E_TARGET` | 422 | no | sheep, pasture, or template cannot be resolved |
| `E_STALE_VIEW` | 409 | yes | view older than reconciliation window |
| `E_INTERNAL` | 500 | maybe | unexpected failure; no details |

`E_APPROVAL_REQUIRED` is a `202` on the HTTP tool route and a tool-level error inside MCP; it is never an approval denial. A denial is `E_POLICY_DENIED` or a gate decision with `denied`.

### 15.3 Result receipt

```json
{
  "run_id": "01JRUN...",
  "workspace_id": "01J...ops",
  "state": "succeeded",
  "summary": "issue 412 fixed; tests passed",
  "ops": [
    {
      "op_id": "01JOP...",
      "state": "succeeded",
      "evidence": ["exit=0", "artifact:sha256:9f..."]
    }
  ],
  "artifacts": [
    { "id": "01JART...", "kind": "diff", "sha256": "9f...", "size": 4211 }
  ],
  "unknowns": [],
  "audit_seq": { "01J...ops": [1041, 1052] },
  "cost": { "provider_calls": 7, "duration_ms": 184000 }
}
```

A conclusion without `op_id` or evidence is rendered as `no evidence`; the server does not promote it.

### 15.4 Pagination and lists

- opaque cursor, bounded page size (default 50, max 200);
- stable ordering by `(created_at, id)`;
- no unbounded export over HTTP; export is a human `a3` operation.

## 16. Example flow: webhook → run → gate → result

The example uses a relay that signs with Sheeps HMAC. A direct GitHub source uses the `github` adapter, which verifies `X-Hub-Signature-256` and then feeds the same verified envelope; an unsigned `X-GitHub-Event` is never trusted.

### 16.1 Timeline

```text
relay        server              autonomy          coordinator       hc/agent       human
  │ POST hook   │                    │                  │                │             │
  ├────────────►│ verify HMAC        │                  │                │             │
  │             │ tx: delivery +     │                  │                │             │
  │             │ event + inbox      │                  │                │             │
  │◄────────────┤ 202 delivery_id    │                  │                │             │
  │             │                    │ match automation │                │             │
  │             │                    ├─────────────────►│ run + work item│             │
  │             │                    │                  │ claim lease    │             │
  │             │                    │                  ├───────────────►│ spawn       │
  │             │                    │                  │                │ work...     │
  │             │                    │                  │ tool:push a2   │             │
  │             │                    │                  │ gate           │             │
  │             │◄───────────────────┼──────────────────┤ SSE approval.required         │
  │             │                    │                  │                │      approve│
  │             │                    │                  │◄───────────────┼──────────────┤
  │             │                    │                  │ decision+outbox│             │
  │             │                    │                  ├───────────────►│ push        │
  │             │                    │                  │ evidence+audit │             │
  │             │◄───────────────────┼──────────────────┤ run.succeeded  │             │
  │◄────────────┼ signed callback    │                  │                │             │
```

### 16.2 Request

```http
POST /v1/hooks/hk_7f3a9c2e HTTP/1.1
Host: sheeps.local
Content-Type: application/json
Sheeps-Key-Id: key_2
Sheeps-Timestamp: 1795000000
Sheeps-Signature: t=1795000000,v1=5f0c...
Sheeps-Event: github.issues.labeled
Sheeps-Delivery: 01JDELIVERY7...
Idempotency-Key: github:issues:412:labeled

{"event":"github.issues.labeled","delivery":"01JDELIVERY7...","data":{"issue":{"number":412,"labels":[{"name":"sheep:fix"}]},"repository":"payments"}}
```

Canonical string:

```text
1795000000.{"event":"github.issues.labeled","delivery":"01JDELIVERY7...",...}
```

That is, the exact timestamp bytes, a literal `.`, and the exact raw request body bytes.

### 16.3 Accept

```http
HTTP/1.1 202 Accepted
Location: /v1/deliveries/dlv_01J...

{
  "delivery_id": "dlv_01J...",
  "status": "accepted",
  "duplicate": false
}
```

The server has persisted the delivery, the normalized event, the inbox row, and the audit row. It has **not** filtered or started a run yet. A retry with the same key and body returns `200` with the original `delivery_id` and `duplicate: true`; no second delivery or run is created.

The autonomy runtime then matches the inbox row to the `issue-fix` automation and creates the run. The sender can follow the chain:

```http
GET /v1/deliveries/dlv_01J...

{
  "delivery_id": "dlv_01J...",
  "status": "running",
  "automation": "issue-fix",
  "run_id": "01JRUN7...",
  "events_url": "/v1/runs/01JRUN7.../events"
}
```

### 16.4 Autonomy and SSE

```text
runtime: sleeping → awake → working
run:     queued → provisioning → starting → running
SSE:
event: run.status
id: 01J...ops:1041
data: {"run_id":"01JRUN7...","state":"running","attempt":1,"seq":1041}
```

The agent edits the pasture, runs the checks, and requests `git.push`. Policy classifies it `a2`.

### 16.5 Gate

```text
┌ gate · 01JAP... · expires in 14:52 ┐
│ run 01JRUN7... · workspace ops      │
│ action: git.push                    │
│ remote: origin                      │
│ ref: fix/issue-412 → main           │
│ commit: 8c1...                      │
│ does not change: other refs, tags,  │
│ force-push off, secrets untouched.  │
│ evidence: tests 42/42, diff sha256  │
│ [approve] [deny with reason]        │
└─────────────────────────────────────┘
```

Runtime becomes `blocked`; the heartbeat continues. A token cannot approve. A duplicate decision gets `409 E_APPROVAL_DECIDED`.

### 16.6 Result and callback

```text
SSE:
event: run.succeeded
id: 01J...ops:1052
data: {
  "run_id":"01JRUN7...",
  "state":"succeeded",
  "result": {
    "summary":"issue 412 fixed; tests passed",
    "ops":[{"op_id":"01JOP...","state":"succeeded","evidence":["tests:42/42","push:8c1..."]}],
    "unknowns":[]
  },
  "seq":1052
}
```

```http
POST https://ci.example.com/sheeps/callback
Sheeps-Event: run.succeeded
Sheeps-Delivery: 01JCB...
Sheeps-Timestamp: 1795000234
Sheeps-Key-Id: key_callback...
Sheeps-Signature: t=1795000234,v1=...

{"run_id":"01JRUN7...","workspace_id":"01J...ops","state":"succeeded","receipt_url":"/v1/runs/01JRUN7.../result"}
```

The callback is outbox-delivered at-least-once; the receiver dedupes by `Sheeps-Delivery`.

### 16.7 What the example proves

- the request is durable before `202`;
- a retry creates no second delivery or run;
- automation matching and run creation happen after accept, in the durable inbox and queue, not inline HTTP;
- the external effect waits for a human `a2` gate;
- `blocked` keeps the run alive;
- the result has `op_id` and evidence;
- the callback is signed and retryable;
- every step is in the audit chain.

## 17. Failure matrix

| failure | detection | behavior | guarantee |
|---|---|---|---|
| server crash before commit | process exit | no accepted work; client retries | no partial state |
| server crash after commit before `202` | restart | idempotency returns the same delivery or run | no duplicate resource |
| coordinator crash | state lock lost | `hc` keeps terminals; autonomy pauses; restart reconciles | no success invented |
| `hc` restart | reconnect/missed | stale view; reconcile by labels; emit `run.reconciling` | no blind retry |
| provider hangs | no output/silence | deadline or silence policy; cancel tree | `unknown`, not success |
| approval expires | TTL | `cancelled(approval_expired)`; no effect | no late effect |
| duplicate webhook | delivery store | original receipt; no run | one effect |
| duplicate API create | idempotency | original response | one run |
| duplicate poller page | source item unique | zero new wakes | one item |
| poll cursor commit lost | restart | re-fetch page, dedupe | no skip |
| cursor too old | retention check | `E_CURSOR_EXPIRED`; `resync_required` | explicit gap |
| two pollers | source lease | second refuses | no overlap |
| two workers claim | lease + unique index | one winner | one active item |
| stale worker writes | fencing token/epoch | rejected, audit | no double write |
| heartbeat missed | monitor | `unknown`, grace, takeover | blocked not killed |
| queue full | bounded queue | `429`/`503` before accept | accepted work not dropped |
| disk full | write error | `503`; no half effect; keep reads | no corruption |
| outbox duplicate | delivery id | receiver dedupes; retry bounded | at-least-once |
| callback `4xx` | response | dead-letter, alert | no infinite retry |
| schedule DST gap | timezone calc | skip nonexistent, run ambiguous once | deterministic |
| clock skew | timestamp check | `E_SIGNATURE` with `reason=stale` | replay window |
| team deadlock | dependency graph | reject cycle; escalate | no hang |
| shutdown mid-effect | signal | drain; reconcile on start | `unknown` if unconfirmed |
| migration failure | startup | refuse new work; old state readable | no data loss |
| token revoked in flight | per-call check | cancel/drain; reconcile effects | bounded blast radius |
| MCP server crash | process exit | restart backoff; disable after threshold | no secret leak |
| DB corruption | integrity check | restore backup; refuse writes | fail closed |

## 18. Testing

### 18.1 Unit and property tests

| area | test |
|---|---|
| HMAC | canonical string is stable; key id, method, path, digest all bound; tamper fails; constant-time compare |
| timestamp | inside/outside skew; clock injection; skew bounds |
| replay | same delivery/body replay; same delivery/different body conflict; persistence across restart |
| idempotency | same key n times = one effect; different body = conflict; in-flight behavior |
| tokens | scope matrix; workspace mismatch; expiry; revocation; hash-only storage; no secret in logs |
| rate limit | token bucket bounds; `Retry-After`; per-source/per-token/per-workspace fairness |
| SSE | framing; `Last-Event-ID`; cursor expiry; heartbeat; slow client disconnect |
| cron | DST gap/overlap; jitter bound; catch-up policies; unique occurrence |
| poller | ETag/304; cursor commit; dedupe; gap; backoff; `429` |
| wake | coalescing preserves latest; no lost committed wake; re-read before act |
| queue | concurrent claim one winner; priority; fairness; dedupe index; pause |
| lease | expiry; fencing; epoch; stale write rejected; takeover |
| heartbeat | blocked stays alive; stale detected within bound; no false takeover |
| deadline | queue/run/gate/tool expiry; tree cancel; no success |
| retry | classification; jitter; max attempts; `Retry-After`; no retry on denial; dead-letter |
| overlap | schedule vs manual; webhook retry; team duplicate; `skip`/`queue`/`coalesce` |
| team | delegation attenuation; depth; handoff fencing; cycle rejection; one winner |
| incremental | watermark; out-of-order; duplicate; retention/expiry; batch ids |
| shutdown | drain order; no new claims; checkpoint; lease release |
| audit | chain; atomicity; no secrets; denial recorded |
| canonicalization | same request same hash; volatile field changes hash |

Property tests:

- for any sequence of retries with the same key, the effect count is at most one;
- for any two concurrent claims, exactly one fencing token wins;
- a fencing token never decreases for a work item;
- revocation never increases permissions;
- a stale worker cannot commit after takeover;
- retry backoff is within configured bounds;
- schedule occurrence uniqueness holds under crash/restart;
- cursor never advances past an uncommitted item;
- wake coalescing never loses the latest cursor.

### 18.2 Contract tests

- OpenAPI schema for `/v1`; stable error shape; stable headers.
- SSE event schema and `Last-Event-ID`.
- MCP `initialize`, `tools/list`, `tools/call`, `Mcp-Session-Id`, `MCP-Protocol-Version`.
- Webhook HMAC conformance vector, including key rotation.
- Callback signature conformance and retry classification.
- `hc 0.1.22` fixture: labels, events, `missed`, restart, attach not exposed.

### 18.3 Integration and crash tests

- real coordinator + SQLite in a temporary XDG; fake `hc` and fake CLI;
- crash at every outbox phase; assert no duplicate effect;
- kill server after commit before `202`; assert one delivery or run on retry;
- kill during poll fetch and commit; assert no skip and no duplicate;
- kill during claim; assert exactly one live lease after recovery;
- kill a worker, let lease expire, verify takeover and stale write rejection;
- duplicate webhook concurrently (10 clients); assert one delivery and at most one run;
- same idempotency key concurrently; assert one effect and one stored response;
- SSE disconnect/reconnect with `Last-Event-ID`; assert no gap or explicit `E_CURSOR_EXPIRED`;
- slow SSE client; assert disconnect without blocking others;
- approval race (two decisions); assert first wins and second `409`;
- token revocation during a run; assert no new tool call;
- key rotation overlap; old key rejected after expiry;
- `hc` restart during a run; assert `unknown`/reconcile, not success;
- disk full; assert `503`, no partial run, audit intact;
- migration failure; assert startup refusal and readable old state;
- graceful shutdown with in-flight work; assert drain and recovery;
- hard kill with a pending callback; assert durable outbox and one delivery after retry.

### 18.4 Security and attack suite

- forged signature, wrong key id, truncated signature, uppercase/whitespace tricks;
- timestamp replay, future timestamp, clock skew;
- delivery replay with different body;
- token in query string, token in logs, token in error;
- cross-workspace token, cross-workspace delivery, workspace in body;
- approval by token, approval by webhook, approval by automation, approval replay;
- tool not in grant, MCP tool not listed but called, MCP server returning oversized output;
- SSRF to `169.254.169.254`, localhost, private ranges, redirect chain, DNS rebinding;
- request smuggling (CL/TE, duplicate CL, obs-fold);
- JSON bomb, deep nesting, huge string, decompression bomb;
- slowloris, many SSE connections, many MCP sessions;
- prompt injection in a webhook payload trying to change template, workspace, tool, or approval class;
- poisoned polled item; duplicate event storm;
- stale worker trying to commit after takeover;
- malicious MCP manifest, unpinned digest, secret exfiltration attempt;
- audit tamper/truncation detection;
- `hc` socket exposure attempt.

Each test asserts: no external effect, the correct code, and an audit event.

### 18.5 Autonomy scenario tests

| scenario | expected |
|---|---|
| cron every minute, work takes 3 minutes | one active occurrence; others `skip`/queued per policy |
| server down across three occurrences, `skip` | three `missed` records; no late run |
| same with `run_once` | one coalesced run; three ids recorded |
| DST spring forward | nonexistent time skipped; next valid occurrence runs |
| DST fall back | ambiguous time runs once |
| poller with ETag | `304`; no items; cursor unchanged |
| poller page commit crash | re-fetch; dedupe; cursor correct |
| poller `429` | backoff honors `Retry-After`; no overlap |
| event burst of 1,000 | coalesced/digest; no 1,000 runs |
| event gap | `gap_detected`; no advancement |
| blocked run for 20 minutes | heartbeats; not reclaimed; gate still valid |
| heartbeat stops | `unknown`; grace; takeover; stale write rejected |
| worker loses lease mid-run | write rejected; new attempt reconciles |
| team handoff | new fencing token; old worker stopped; one owner |
| team duplicate task | one claim; second `E_CLAIMED` |
| team dependency cycle | rejected at plan; no deadlock |
| shutdown during run | drain; checkpoint; resume or `unknown` |
| restart after crash | leases recovered; no duplicate; readyz only after reconcile |
| token revoked mid-run | no new tool call; run drains/cancels; audit |
| queue full | `429`/`503`; accepted work unaffected |
| approval expires while blocked | `cancelled(approval_expired)`; no effect |

### 18.6 Performance targets

Initial targets, not observed facts:

- webhook verify + commit p95 <= 300 ms (product contract; internal goal 150 ms, excluding sender network);
- `202` to first claim p95 < 2 s with an idle worker;
- SSE event fan-out to 1,000 local subscribers p95 < 100 ms;
- claim transaction p95 < 20 ms;
- scheduler tick with 10,000 schedules < 100 ms;
- poll of 100 items commit < 200 ms;
- outbox lag p95 < 5 s under normal load;
- recovery of 100 stale leases < 5 s after store open;
- memory per SSE connection bounded; no unbounded buffer.

### 18.7 CI

- all jobs on `instabox-medium`;
- deterministic clock and fake timers; no real sleep in unit tests;
- no network in unit/contract tests; loopback fixtures only;
- crash tests in separate processes with a temporary state directory;
- security suite on every PR;
- performance smoke nightly, not as a flaky PR gate;
- `cargo nextest`, `clippy -D warnings`, `cargo deny`, `cargo audit`, `cargo fmt --check`;
- fuzz targets for signature headers, JSON body limits, cron/parser, and SSE framing.

## 19. Acceptance criteria

| criterion | target |
|---|---|
| accepted requests lost after crash | 0 |
| duplicate external effects under retry/crash | 0 when idempotency is enforceable |
| runs without `op_id`/evidence marked succeeded | 0 |
| `unknown` converted to success by timeout | 0 |
| automation/token approving a gate | 0 |
| duplicate active claims for one work item | 0 |
| stale worker commits after takeover | 0 |
| signature failures that write state | 0 |
| replay that creates a second run | 0 |
| cursor advanced past an uncommitted item | 0 |
| missed schedule silently shifted | 0 |
| blocked runs reclaimed as dead | 0 |
| raw `hc`/shell/secret exposure through the server | 0 |
| requests with zero or two workspaces | rejected 100% |
| audit events for denials/rejections | 100% |
| SSE resume with gap | explicit `E_CURSOR_EXPIRED` 100% |
| queue/outbox lag alerts | wired before GA |
| graceful shutdown drain | within configured grace 100% |
| migration failure | refuses new work, old state readable |

## 20. Rollout phases

| phase | scope | gate |
|---|---|---|
| **s0 — read edge** | local `/v1` reads, SSE, health, audit | no mutation; resume works; redaction tests green |
| **s1 — webhooks and runs** | HMAC, replay, idempotency, run create, callbacks | duplicate/replay suite green; 0 auth bypass |
| **s2 — autonomy core** | scheduler, queue, claim, lease, heartbeat, deadline, retry | crash/claim/overlap suite green; 0 duplicate effect |
| **s3 — polling and incremental** | source adapters, cursors, dedupe, gap handling | cursor suite green; no silent skip |
| **s4 — tools and MCP** | filtered catalog, MCP server/host, tool scopes | tool escape suite green; no secret exposure |
| **s5 — teams** | shared queue, delegation, handoff, dependencies | one-winner and cycle tests green |
| **s6 — remote** | TLS, remote tokens, public webhooks, rate limits | security review; approvals still local; `a3` disabled remotely |

Broad remote exposure, team auto-delegation, and catch-up `run_all` are released only after the previous gate is green. No phase lowers an approval class or widens a token for convenience.

## 21. Open questions

1. Should the server default to off with an explicit `sheep server start`, or auto-start when a hook exists? (recommendation: explicit start, except the first-run onboarding card)
2. Default lease TTL and heartbeat interval for slow providers? (recommendation: 30 s/10 s, per-template override)
3. Should `queue` overflow drop the oldest pending occurrence or reject the new one? (recommendation: reject new, never drop accepted)
4. Is `run_all` catch-up ever allowed without human confirmation? (recommendation: no)
5. Do external tokens get a default per-day budget? (recommendation: yes, required above a concurrency threshold)
6. Is mTLS mandatory for remote machine clients? (recommendation: optional first, required for CI service accounts)
7. How long should webhook deliveries and idempotency responses be retained? (recommendation: 24 h for runs/tools, 7 days for webhook keys, payload retention separate)
8. Should the server expose a WebSocket in addition to SSE? (recommendation: no; SSE is enough for one-way events)
9. Can an automation trigger an `a2` run directly? (recommendation: yes, but the gate is mandatory; no auto-approval)
10. What is the team handoff timeout? (recommendation: the work item lease TTL; explicit handoff before expiry)

## 22. Proposed ADRs

| adr | decision | rejected alternative |
|---|---|---|
| 027 | optional server as a transport/runtime adapter over the single coordinator | a second control plane or second writable database |
| 028 | HMAC webhooks + scoped bearer tokens; humans only approve | shared admin token or approval by automation |
| 029 | durable inbox/outbox with at-least-once and idempotent effects | in-memory queues or promised exactly-once |
| 030 | SSE over durable domain events with cursor resume | per-client `hc` subscriptions or raw event proxying |
| 031 | MCP hosting in the connector broker with a filtered catalog | passing `hc`/secrets to the model or raw proxying |
| 032 | autonomy runtime with durable schedules, pollers, wakes, leases, fencing, heartbeats, and deadlines | in-process timers and unleased workers |
| 033 | workspace-partitioned queue with one active claim per work item | global FIFO or multiple writers per workspace |
| 034 | incremental cursors/watermarks with explicit gaps and `E_CURSOR_EXPIRED` | full rescans or silent cursor jumps |
| 035 | graceful drain and lease-based crash recovery; `unknown` is reconciled | blind restart/retry or success by timeout |

## 23. Internal references

- [Target architecture](target.md) sections 4 (execution), 7 (queues), 8 (observability), 10 (tests).
- [Capataz architecture](capataz.md) sections 4 (authorization), 6 (intents/plans/gates), 7 (audit), 10 (idempotency/outbox/recovery), 11 (ToolGateway), 13 (tests).
- [Engineering foundation](../engineering/foundation.md) sections 4 (process), 5 (CLI/JSON), 6 (SQLite/outbox/reconciliation), 9 (plugins), 10 (secrets), 12 (quality), 15 (CI).
- [herdr-core study](../research/herdr-core.md) sections 3–6 (capabilities, limits, events, status).
- [MVP](../product/mvp.md) sections 9 (permissions/gates) and 11 (scope).
- [Automation, webhooks, and hosted tools](../product/automation.md) — the product contract for triggers, deliveries, HTTP headers, responses, tokens, gates, and the server surface.

## 24. External references

Consulted on **2026-11-25**:

1. [RFC 2104 — HMAC: Keyed-Hashing for Message Authentication](https://www.rfc-editor.org/rfc/rfc2104)
2. [RFC 9110 — HTTP Semantics](https://www.rfc-editor.org/rfc/rfc9110)
3. [WHATWG HTML — Server-sent events](https://html.spec.whatwg.org/multipage/server-sent-events.html)
4. [Model Context Protocol — Transports, 2025-06-18](https://modelcontextprotocol.io/specification/2025-06-18/basic/transports)
5. [Model Context Protocol — Tools, 2025-06-18](https://modelcontextprotocol.io/specification/2025-06-18/server/tools)
6. [OWASP — Server-Side Request Forgery Prevention](https://cheatsheetseries.owasp.org/cheatsheets/Server_Side_Request_Forgery_Prevention_Cheat_Sheet.html)
7. [SQLite — Write-Ahead Logging](https://www.sqlite.org/wal.html)

These references describe standards and failure modes. They do not approve a version or a dependency; versions are pinned by the implementation and validated by contract tests.
