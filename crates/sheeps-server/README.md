# sheeps-server

Sheeps HTTP edge and autonomy runtime, co-located with the coordinator.

## What goes in

| area | module | contract |
|---|---|---|
| signed webhook | `hooks`, `crypto` | HMAC-SHA-256 over `timestamp + "." + exact bytes`, key id, skew, persistent dedupe |
| HTTP | `http`, `server` | minimal HTTP/1.1, limited body, strict framing, typed routes |
| idempotency | `store::deliveries` | same key + same digest = original `200`; different body = `409` |
| queue/claim | `store::queue` | `work_items` per workspace, lease, fencing token, recovery |
| schedule | `cron`, `store::schedule` | `(schedule_id, scheduled_for)` ledger, explicit catch-up and overlap |
| wakes | `store::wake` | durable event per workspace, coalescing with cursor + count |
| approvals | `store::approvals` | exact digest, TTL, ordering, first decision wins, human-only |
| audit | `store::audit` | append-only, hash-chained, same transaction as state |
| runtime | `runtime`, `worker` | `RuntimePort` with typed `argv`; no shell |

## Tested guarantees

- `202` only after the delivery commits.
- an identical replay creates neither a second delivery nor a second run.
- an invalid signature writes no delivery; the rejection goes to the audit.
- one schedule occurrence never becomes two work items.
- an expired claim cannot finish after a takeover (fencing).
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
- There is no SSE at this stage; event reads use `GET /v1/events?after=N`.
- The schema uses its own prefix and is idempotent, in the same `state.sqlite3`.

## Tests

```bash
cargo test -p sheeps-server
cargo clippy --workspace --all-targets -- -D warnings
```
