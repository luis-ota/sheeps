# sheeps-server

Sheeps HTTP edge and autonomy runtime. **Not wired to the `sheeps` binary.**

The crate contains no file-opening constructor. A future composition root lends it
the canonical store's single writer connection through `EdgeBackend`; the edge
schema is in migrations 0009–0012 of `sheeps-store`, so there is no `automation.sqlite3`
and no second writer. Runs and attempts are created only through
`CoordinatorApi`, to be implemented in the composition root with
`sheeps_core::DomainService` + `sheeps_store::DomainStore` (`StorePort`) on the
canonical `runs`, `outbox` and `audit_events` tables.

## What goes in

| area | module | contract |
|---|---|---|
| signed webhook | `hooks`, `crypto` | HMAC-SHA-256 over `timestamp.event.idempotency_key.body`, key id, skew, persistent dedupe |
| HTTP | `http`, `server` | minimal HTTP/1.1, limited body, strict framing, typed routes, redacted `Debug` |
| idempotency | `store::deliveries` | same key + same digest = original `200`; different body = `409` |
| queue/claim | `store::queue` | `work_items` per workspace, lease, fencing token, recovery |
| schedule | `cron`, `store::schedule` | `(schedule_id, scheduled_for)` ledger, explicit catch-up and overlap |
| wakes | `store::wake` | durable event per workspace, coalescing with cursor + count |
| gates | `store::approvals` | exact digest, TTL, ordering, first decision wins, human-only |
| edge audit | `store::audit` | rows in the canonical `audit_events` (append-only triggers, payload digest per row) |
| canonical domain | `runtime::CoordinatorApi` | run/attempt/approval/outbox/audit via `StorePort` in the composition root |
| runtime | `runtime`, `worker` | persisted coordinator identities + `RuntimePort` with typed `argv`; no shell |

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

## Limits of this lean edge

- Five-field cron in `UTC` only; IANA timezones stay in the calendar adapter.
- Tokens, hooks, automations and sheep come from the composition's in-memory
  configuration; secrets are references (`SecretValue`) and are never persisted.
- The gate decision route is loopback-only, without `Authorization`, and is
  disabled unless the composition root enables it explicitly.
- `ListenerPolicy::LoopbackOnly` refuses a non-loopback bind. Exposing the
  listener requires `ListenerPolicy::OperatorToken`; signed hook ingress keeps
  its HMAC, while remote management routes require the operator bearer token.
- `Debug` for HTTP headers redacts credentials/signatures and request bodies are
  shown only as lengths.
- Audit completeness: `audit_events` is append-only and each row carries the digest
  of its payload (`audit_intact`). Truncating the tail is not detected by the
  database alone; anchoring the last row externally is an operator decision.
- There is no SSE at this stage; event reads use `GET /v1/events?after=N`.
- Action mediation, tool allowlists, Browser and WebTools are not wired here.

## Tests

```bash
cargo test -p sheeps-server
cargo test -p sheeps --bin sheeps
cargo clippy --workspace --all-targets -- -D warnings
```
