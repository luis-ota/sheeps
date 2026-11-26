# sheeps-server

Sheeps HTTP edge and autonomy runtime, shipped here as an isolated prototype.

> **Not integrable yet.** This crate opens its own `automation.sqlite3` and
> refuses the coordinator's `state.sqlite3`, so it cannot become a second
> writer on the coordinator store. Production integration must replace this
> store and run creation with `StorePort`/`DomainService` adapters.

## What goes in

| area | module | contract |
|---|---|---|
| signed webhook | `hooks`, `crypto` | HMAC-SHA-256 over `timestamp.event.idempotency_key.body`, key id, skew, persistent dedupe |
| HTTP | `http`, `server` | minimal HTTP/1.1, limited body, strict framing, typed routes, redacted `Debug` |
| idempotency | `store::deliveries` | same key + same digest = original `200`; different body = `409` |
| queue/claim | `store::queue` | `work_items` per workspace, lease, fencing token, recovery |
| schedule | `cron`, `store::schedule` | `(schedule_id, scheduled_for)` ledger, explicit catch-up and overlap |
| wakes | `store::wake` | durable event per workspace, coalescing with cursor + count |
| approvals | `store::approvals` | exact digest, TTL, ordering, first decision wins, human-only |
| audit | `store::audit` | append-only, hash-chained; external head anchor required to detect tail truncation |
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
- Tokens, hooks, automations and sheep come from the in-memory composition;
  secrets are references (`SecretValue`) and are never persisted.
- The gate decision route is loopback-only, without `Authorization`, and is
  disabled outside local mode.
- `ListenerPolicy::LoopbackOnly` refuses a non-loopback bind. Exposing the
  listener requires `ListenerPolicy::OperatorToken`; signed hook ingress keeps
  its HMAC, while remote management routes require the operator bearer token.
- `Debug` for HTTP headers redacts credentials/signatures and request bodies are
  shown only as lengths.
- Audit completeness needs an external anchor: `audit_head_hash()` must be
  stored outside the database and later checked with `audit_chain_ok_against`.
- There is no SSE at this stage; event reads use `GET /v1/events?after=N`.
- The schema uses its own prefix and is idempotent, in a separate
  `automation.sqlite3`; opening `state.sqlite3` is rejected.

## Tests

```bash
cargo test -p sheeps-server
cargo clippy --workspace --all-targets -- -D warnings
```
