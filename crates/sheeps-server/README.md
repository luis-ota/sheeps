# sheeps-server

Sheeps HTTP edge and autonomy runtime. **This is a library, not wired into
any binary.** The `sheeps` binary does not depend on `sheeps-server`; nothing in
the workspace starts its listener, worker, scheduler or runtime today.

## What is wired and what is not

| item | status |
|---|---|
| `sheeps` binary → `sheeps-server` | **not linked** (no dependency, no call site) |
| listener (`serve`) | library function; no caller in the workspace |
| autonomy worker (`tick`) | library function; no caller in the workspace |
| runtime invoker | `DisabledRuntime` is the only invoker shipped; it refuses every sheep |
| action mediation / tool allowlists | **not wired** |
| Browser and WebTools | **not wired** |

## Storage: one writer, canonical schema

The edge owns no database file and no schema of its own.

- `EdgeBackend` is implemented for `sheeps_store::Store`, the canonical single
  writer. A composition root opens the store and hands it to
  `ServerStore::from_backend`.
- The edge tables come from the canonical migrations of `sheeps-store`:
  `0009_automation_canonical.sql`, `0010_automation_edge.sql` (creates
  `webhook_deliveries`, `work_items`, `automation_schedules`,
  `schedule_occurrences`, `automation_events`, `wake_requests`) and
  `0011_automation_canonical.sql`; `0012_legacy_audit_anchor.sql` ensures and
  validates the legacy audit anchor. Gates use the canonical `approvals` table
  and the audit trail uses `audit_events`.
- Acceptance (`delivery` + `work_item` + `audit`) commits in one
  `BEGIN IMMEDIATE` transaction on that connection.
- There is no `automation.sqlite3` and no second writer.

## Coordinator

`CoordinatorApi` is implemented by `StoreCoordinator`, which uses
`sheeps_core::DomainService` over `sheeps_store::DomainStore` on the same writer:

- `create_automation_run` → `create_run` (idempotent, key
  `auto:<automation>:<work item>`), then `prepare_run` and `create_attempt`.
  A run that already carries an attempt is refused, so a replay never spawns a
  second process.
- `confirm_start` → `confirm_attempt_start` binds the runtime terminal.
- `fail_run` → terminal failure, so a run that never started cannot block the bot.

The bot is the canonical `bots` row whose `name` equals the sheep name. A
missing or archived bot fails closed with `NotFound("bot")`. Bots are not
provisioned by this crate.

`DomainService` receives its clock through `SystemClock` and its identifiers
through `UlidIdGenerator`; the domain itself never reads the system clock.

## What goes in

| area | module | contract |
|---|---|---|
| signed webhook | `hooks`, `crypto` | HMAC-SHA-256 (`v2`) over `timestamp.event.idempotency_key.body`, key id, skew, persistent dedupe |
| HTTP | `http`, `server` | minimal HTTP/1.1, limited body, strict framing, typed routes, redacted `Debug` |
| idempotency | `store::deliveries` | same key + same digest = original `200`; different body = `409` |
| queue/claim | `store::queue` | `work_items` per workspace, lease, fencing token, recovery |
| schedule | `cron`, `store::schedule` | `(schedule_id, scheduled_for)` ledger, explicit catch-up and overlap |
| wakes | `store::wake` | durable event per workspace, coalescing with cursor + count |
| gates | `store::approvals` | exact digest, TTL, ordering, first decision wins, human-only |
| edge audit | `store::audit` | rows in the canonical `audit_events` (append-only triggers, payload digest per row) |
| canonical domain | `runtime::StoreCoordinator` | run/attempt/terminal/failure via `DomainService` on the writer |
| runtime | `runtime`, `worker` | typed `argv`, no shell; `DisabledRuntime` by default |
| test harness | `testing` | the one `open_store()` used by unit and integration tests |

## Tested guarantees

- `202` only after the delivery commits.
- an identical replay creates neither a second delivery nor a second run.
- an invalid signature writes no delivery; the rejection goes to the audit.
- swapping the signed event or idempotency key invalidates the signature.
- unmatched events are closed as `filtered_out`, never dispatched by a fallback.
- one schedule occurrence never becomes two work items.
- an expired claim cannot finish after a takeover (fencing).
- expired recovery never exceeds `max_attempts`.
- a coalesced wake preserves the latest cursor and the count.
- no token or automation approves a gate.
- the digest changes when `argv`, pasture, fence or task change.
- `sh`, `bash`, `env`, `pwsh` and similar are rejected at sheep registration.
- `DisabledRuntime` refuses readiness and invocation.
- an unknown bot fails closed on the canonical store.

Not covered by an automated test yet: an end-to-end `StoreCoordinator` run
(requires a canonical bot aggregate in the fixture).

## Defaults and exposure

- `ServerConfig::default()` disables the local human approval route
  (`allow_local_approvals = false`).
- `ListenerPolicy::default()` is `LoopbackOnly`. A non-loopback bind is refused
  unless an operator credential is supplied through
  `ListenerPolicy::OperatorToken`. Signed hook ingress keeps its HMAC; remote
  management routes require the operator bearer token.
- `Debug` for HTTP headers redacts credentials/signatures and request bodies
  are shown only as lengths.

## Limits of this lean edge

- Five-field cron in `UTC` only; IANA timezones stay in the calendar adapter.
- Tokens, hooks, automations and sheep come from in-memory configuration;
  secrets are references (`SecretValue`) and are never persisted.
- Audit completeness: `audit_events` is append-only and each row carries the
  digest of its payload (`audit_intact`). Truncating the tail is not detected
  by the database alone; anchoring the last row externally is an operator
  decision.
- There is no SSE at this stage; event reads use `GET /v1/events?after=N`.

## Tests

```bash
cargo test -p sheeps-server
cargo clippy --workspace --all-targets -- -D warnings
```
