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
  Malformed or missing reset metadata remains unknown. A complete authenticated
  observation replaces the account's quota snapshot; incomplete evidence never
  erases a previously observed reset.
- Deterministic admission: opaque continuity is evaluated before hard pins,
  conflicting pins block an in-progress turn, and normal selection applies
  authorization/model filters, sticky affinity, least-reserved capacity, stable
  round-robin ties, and shared-scope exhaustion.
- Typed account transitions. `enable` accepts only `Disabled -> Ready`; login
  cannot revive `Disabled`; a probe cannot complete `PendingLogin` or revive a
  disabled account. Enrollment completion CAS-checks account generation,
  credential generation, and the previous subject fingerprint.
- One canonical account probe lease plus a per-account runtime file lock shared
  by login and probes. Probe claims have generations and TTLs. Direct and
  ticket-driven probes cannot overlap for one account.
- Transactional account leases with fencing tokens, TTL, immutable route
  identity, and explicit fenced reconciliation reachable from the CLI. `lease
  inspect`, `lease heartbeat`, and `lease reconcile` are the production surface
  for live and lost executors. Expiry alone does not release capacity or prove
  that an executor stopped; a heartbeat only extends a live lease for its fenced
  owner and cannot revive an expired one.
- Durable capacity tickets are the only account scheduling source. The
  coordinator probes due accounts, persists sparse backoff after probe failure,
  preserves FIFO order with bounded batches, and reschedules continued
  exhaustion. Account repairs wake applicable tickets; resume schedules an
  immediate policy/capacity recheck.
- Pause, resume, and cancel use the canonical typed wait-state machine. Disable,
  remove, delayed login, and stale quota results cannot resurrect an account.
- Unit, store, CLI, and Linux PTY tests, including disabled-login, pending-login
  probe, concurrent probe, quota snapshot, resume/backoff, and an end-to-end
  CLI case where an expired lease is reconciled before its capacity is reused.
  Test fixtures are never selected by production code.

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
sheeps accounts lease inspect <lease-id> --json
sheeps accounts lease heartbeat <lease-id> --fencing-token <token> --lease-ttl-secs 900
sheeps accounts lease reconcile <lease-id> --fencing-token <token> --action abandon --reason "executor lost"
sheeps accounts wait inspect <ticket-id> --json
sheeps accounts wait pause <ticket-id>
sheeps accounts wait resume <ticket-id>
sheeps accounts wait cancel <ticket-id>
sheeps accounts coordinator --once --json
sheeps pools inspect --json
```

Only `opaque-cli` and `new-thread` continuity are exposed. Native cross-account
resume and portable checkpoints have no qualified producer and are rejected by
the domain and CLI rather than represented as available features.

`accounts route` is the transactional admission API. It reserves capacity and
records a route; it does not itself start a model or claim a portable session.
The long-running coordinator uses the same admission path after durable ticket
wakes. Account admission does not write scheduling intents to the general
outbox.

`accounts lease heartbeat` is the production heartbeat for a long-running
executor: the fenced owner calls it before expiry to extend the reservation.
There is no automatic background heartbeater in this slice, so a long run must
call it explicitly or let the lease expire and reconcile afterwards. Routes
default to a 900-second TTL. `release` is the fast path for a live lease that
finished normally; `reconcile --action release|abandon` records an explicit
decision, and `abandon` is accepted only for an expired lease. An elapsed TTL
never by itself proves that the executor stopped or frees capacity.

## Codex qualification record

- Observed CLI during the 2026-11-26 qualification pass: `codex-cli 0.169.1`.
- Qualified wire profile: `stdio-jsonrpc-v2`, meaning JSON-RPC 2.0 messages over
  newline-delimited stdio JSON, with `initialize` followed by `initialized`.
- Required stable methods: `account/login/start`, `account/login/completed`,
  `account/read`, `model/list`, and `account/rateLimits/read`. Missing methods
  fail closed. An explicitly reported incompatible protocol version is rejected.
- The exact CLI version and protocol profile are persisted per enrollment. A
  Codex upgrade requires requalification; the observed version is evidence for
  this pass, not a promise that every future binary is compatible.
- Credential storage is explicitly the Codex-owned file store under the
  per-account `CODEX_HOME`. Keyring namespace isolation is **not** claimed and
  keyring is not silently selected.

Official protocol references consulted on 2026-11-26:

- <https://developers.openai.com/codex/app-server/>
- <https://learn.chatgpt.com/docs/auth#credential-storage>

## Local authorization boundary

- **The trust boundary is the local UID of the operator.** Sheeps adds no
  separate authentication layer between processes of that UID. Any process
  running as that UID can already read the Codex-owned credentials and act for
  the operator, so the account commands do not claim to stop it.
- **Lease owner comes from the kernel, not from the command line.** The owner of
  `route`, `release`, `lease heartbeat`, and `lease reconcile` is `uid:<euid>`,
  read from the effective UID (second `Uid:` field of `/proc/self/status`).
  `--owner` is still accepted for compatibility, but only when it equals that
  UID; any other value fails with exit code 2 before the store is touched.
- **Fencing tokens remain the proof of lease possession.** A mutation succeeds
  only when the owner and the fencing token both match the row. The token is
  not a substitute for the UID check, and the UID check is not a substitute for
  the token: the UID says who is acting, the token says which lease incarnation.
- **Credential references are fixed.** `engine_binding.credential_ref` must be
  exactly `codex-managed://<account_id>` of the same account. The store rejects
  literal tokens, another account's reference, and any other scheme, without
  echoing the rejected value.

## Safety boundaries

- The adapter currently declares `opaque_cli`. An in-progress native turn is
  never presented as seamlessly portable between accounts. It stays bound to
  its original account and waits, or reports `blocked_resume`. Rotation for new
  work or an explicitly new native thread is supported.
- Separate homes and mode `0700` directories reduce accidental exposure; they
  are **not** a security boundary against another process running as the same
  UID or as root. Such a process can read the Codex-owned `auth.json`, identity
  HMAC key, locks, and database. Multi-user or hostile same-host isolation
  requires separate OS users/containers and an external admission broker.
- **Accepted risk: same-UID boundary.** For the supported deployment (one
  operator, one local UID, one SQLite writer), file-backed credentials that are
  readable by the same UID are accepted. This is a conscious decision, not a
  claim of isolation. Any deployment with more than one trust principal on the
  host, or any hosted/shared use, must not rely on this and must first qualify
  OS-user/container isolation or an external secret broker.
- `HOME` remains the invoking user's home while `CODEX_HOME` is overridden for
  the child. System or managed Codex configuration can still apply. The explicit
  file store prevents silent keyring fallback but does not elevate file
  permissions beyond the operating system's UID/root model.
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

Migration `0006_accounts.sql` adds the account registry, scoped quota snapshots,
reservations, routes, durable wait tickets, probe leases, and append-only audit.
Migration `0007_account_reconciliation.sql` adds:

- explicit lease/route reconciliation state, timestamps, and reasons;
- monotonic probe fencing independent of lease-row deletion;
- fencing and identity triggers for account leases and routes;
- fail-closed normalization of previously unqualified continuity and producerless
  billing waits.

All state transitions, quota observations, route/wait changes, audit entries,
and lease reconciliation commit in one `BEGIN IMMEDIATE` transaction. Account,
credential, subject, ticket, and fencing-token CAS checks guard stale writes.
Waiting tickets persist the original model, tier, workspace, owner, token/spend
reservation, and lease TTL.

## Qualification still required

This slice does not claim the full M0 exit gate. Before production release:

1. **PENDING (explicit, not yet done): two real Codex identities.** Run managed
   login with two real ChatGPT identities and verify independence after Codex
   and Sheeps restarts. The store-level test in
   `crates/sheeps-store/src/repositories/accounts_tests/qualification.rs` uses
   two *simulated* identities with fixture subject fingerprints. It proves
   rotation and hard-pin behaviour in the store only. It is not evidence about
   real upstream identities, duplicate detection on real subjects, or quota
   independence, and it contains no tokens.
2. Re-run the protocol/profile qualification on every supported Codex upgrade
   and retain the exact version evidence.
3. Same-UID file storage is an **accepted risk** for the single-operator
   deployment (see Safety boundaries). Multi-user or hosted use still requires
   an external secret broker or OS-user/container isolation; do not describe
   separate homes alone as isolation.
4. Prove exact-version native cross-account resume or a portable checkpoint.
   Until then, opaque continuation remains blocked rather than silently
   migrated.
5. Exercise real reset recovery, suspend/resume, refresh races, disk failure,
   and sustained concurrent load.
6. Revalidate the current Codex authentication terms for the intended local or
   hosted deployment.
