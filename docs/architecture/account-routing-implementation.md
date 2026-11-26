# Account routing implementation slice

Status: implemented local slice, not a completed M0-M5 release. Date: 2026-11-26.

This document describes the code shipped on `feat/sheeps-accounts`. The product
and architecture proposals remain the contract; this note records what the slice
actually guarantees and what still requires qualification.

## Delivered

- A nonsecret SQLite account registry for one or more `codex` / `openai`
  enrollments, with opaque local IDs, labels, priorities, workspace scopes,
  enable/disable controls, and removal tombstones.
- Managed Codex login through the real `codex app-server` JSONL protocol. Each
  enrollment has a private `CODEX_HOME`; Codex owns authentication and refresh.
- Explicit `cli_auth_credentials_store = "file"` in each Sheeps-owned engine
  home. Sheeps stores only `codex-managed://<account-id>` references. It never
  reads `auth.json`, accepts token flags, copies credentials, or mutates the
  user's ordinary Codex home.
- Structured `account/read`, `model/list`, and `account/rateLimits/read` probes.
  Multi-bucket and compatible single-bucket quota responses are normalized.
  Malformed or missing reset metadata remains unknown.
- Deterministic admission: authorization and model entitlement filters, hard
  pins, sticky affinity, least-reserved capacity, stable round-robin ties, and
  shared-scope exhaustion.
- Transactional account leases with fencing tokens, immutable route audit, and
  a transactional outbox wake intent.
- Durable capacity tickets and a coordinator that probes due accounts, preserves
  FIFO order with bounded batches, and reschedules continued exhaustion. Known
  resets produce a check time; an expired reset is probe-due, not proof of
  restored capacity. Unknown resets use sparse bounded backoff.
- Pause, resume, and cancel generation checks. Disable/remove and delayed login
  or quota results cannot resurrect an account.
- Unit, store, CLI, and Linux PTY tests. Test fixtures are never selected by the
  production composition root.

## CLI

```sh
sheeps accounts add --engine codex --provider openai --label primary --device-code --json
sheeps accounts add --engine codex --provider openai --label secondary --device-code --json
sheeps accounts list --engine codex --json
sheeps accounts inspect <account-id> --json
sheeps accounts login <account-id> --device-code
sheeps accounts check --all --json
sheeps accounts disable <account-id>
sheeps accounts enable <account-id>
sheeps accounts remove <account-id>
sheeps accounts audit --account-id <account-id> --json

sheeps accounts route --run-id <run-id> --model <model-id> --continuity new-thread --json
sheeps accounts release --lease-id <lease-id> --fencing-token <token>
sheeps accounts wait inspect <ticket-id> --json
sheeps accounts wait pause <ticket-id>
sheeps accounts wait resume <ticket-id>
sheeps accounts wait cancel <ticket-id>
sheeps accounts coordinator --once --json
sheeps pools inspect --json
```

`accounts route` is the transactional admission API. It reserves capacity and
records a route; it does not itself start a model or claim a portable session.
The long-running coordinator uses the same admission path after durable wakes.

## Safety boundaries

- The adapter currently declares `opaque_cli`. An in-progress native turn is
  never presented as seamlessly portable between accounts. It stays bound to
  its original account and waits, or reports `blocked_resume`. Rotation for new
  work or an explicitly new native thread is supported.
- The local MVP has one SQLite writer per flock. A second coordinator cannot
  own the same state. External clients and other flocks can still consume the
  same upstream quota; local reservations are advisory outside this process.
- Login URLs and device codes are transient terminal output only. They are not
  written to SQLite, config, audit, or JSON stdout.
- Email is reduced to a keyed local HMAC before persistence. A repeated
  fingerprint is marked `suspected_duplicate` and excluded as independent
  capacity. No token or token hash is inspected.
- Audit records IDs, reasons, generations, provenance, counts, and evidence
  hashes. It does not store prompts, transcripts, provider payloads, or
  credentials.

## Persistence

Migration `0006_accounts.sql` adds:

- `account_identity`, `engine_binding`, `account_pool`, `pool_membership`;
- `quota_window`, `account_lease`, `route_selection`;
- `wait_ticket`, `pool_wait_state`, `routing_probe_lease`;
- append-only `routing_event` and indexes for due waits and account audit.

All state transitions, quota observations, route/wait changes, audit entries,
and outbox intents commit in one `BEGIN IMMEDIATE` transaction. Account and
ticket generations provide compare-and-swap fencing. Waiting tickets persist
the original model, tier, workspace, owner, token/spend reservation, and lease
TTL.

## Qualification still required

This slice does not claim the full M0 exit gate. Before production release:

1. Run managed login with two real ChatGPT identities and verify independence
   after Codex and Sheeps restarts.
2. Pin and record the exact installed Codex CLI/app-server protocol version.
3. Qualify keyring namespace isolation or accept the disclosed private-file
   store limitation.
4. Prove exact-version native cross-account resume or a portable checkpoint.
   Until then, opaque continuation remains blocked rather than silently
   migrated.
5. Exercise real reset recovery, suspend/resume, refresh races, disk failure,
   and sustained concurrent load.
6. Revalidate the current Codex authentication terms for the intended local or
   hosted deployment.

Official protocol references consulted on 2026-11-26:

- <https://developers.openai.com/codex/app-server/>
- <https://learn.chatgpt.com/docs/auth#credential-storage>
