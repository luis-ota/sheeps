
## 17. implementation notes (M0–M3)

The first vertical slice is in `crates/sheeps-core/src/chat`, `crates/sheeps-store/src/{chat_model.rs,repositories/chat_*}`,
`crates/sheeps-herdr/src/chat.rs` and `crates/sheeps/src/chat`. It keeps the contracts above and records the
following decisions where the schema could have been read two ways.

- **table names.** The run-oriented `approvals` and `audit_events` tables already existed with a different shape.
  Chat decisions live in `chat_approvals` and `grants`; the hash-chained chat trail lives in `chat_audit`.
  `messages`, `message_parts`, `turns`, `queue_items`, `session_events`, `drafts`, `adapter_manifests` and
  `event_cursors` follow section 3.1.
- **ids.** Chat ids carry the documented type prefix (`sess_`, `msg_`, `part_`, `turn_`, `qi_`, `appr_`, `grt_`,
  `evt_`, `aud_`) in front of the ULID, and are created through `IdGenerator`.
- **session state.** `derive_state` in `chat::session` is total and ordered: archived, gate, working,
  disconnected, paused, unknown, queued, ready. `queued` and `unknown` accept dispatch; `gate`, `working`,
  `paused`, `disconnected` and `archived` do not. The cached column is rewritten in the same transaction as
  every mutation. `chat_sessions.connection` stores the explicit adapter fact instead of inferring loss.
- **delivery evidence.** `acked` requires `AckEvidence` matching the item nonce, or a human decision with a note.
  `hc.terminal.send` with `started = true` is evidence; `started = None`, an ambiguous transport error and an
  exit code are not. Silence becomes `unknown` at the ack deadline and `unknown` at the 30-minute turn deadline.
- **status turn end.** The real adapter declares `turn_end = status` for opaque CLIs. `working` is running,
  `done` is a provider-declared success, `blocked` is `waiting for you in the terminal`, `error` is failed, and
  `idle`/absent status is `unknown`. An exit is recorded with its code but does not by itself become success.
- **dispatch.** One in-flight item per session is enforced by a partial unique index and by `dispatch_guard`;
  the flock limit is four. Boot calls `reconcile_chat`, which turns every `dispatching`/`dispatched` item into
  `unknown` and never re-dispatches it. Deadline expiry is a separate sweep.
- **gates.** Decision keys are `a`, `t`, `f` and `d` only. `enter` has no decision path in the keymap. A decision
  requires a typed `CommandEvidence` carrying the approval id and the whole `ActionCommand` (argv, cwd, paths and
  env refs); the store compares it with the persisted approval, so changing any field invalidates it.
  `sheeps-chat-proof` owns the evidence type and its private render capability: only the in-process TUI render path
  (`render_gate`, called from the `sheeps` binary's draw path) can create a proof, after it renders and fit-checks
  every field, including `env_refs`. The coordinator issues a fresh display nonce for the visible gate, the render
  binds it into the evidence and marks the gate displayed in the store; a decision is accepted only when that nonce
  matches the pending gate. This is an in-process boundary, not isolation between code in the same process.
  A compile-fail test verifies that no constructor is public with all features enabled.
- **grants.** A grant is inserted in the same transaction as the approval and is single-use: `used_at` and
  `used_turn_id` are written by an atomic conditional update before the action is allowed. `once` and `turn` grants
  are bound to the approval turn and unused rows are revoked when that turn closes; only `flock` grants outlive it.
  Reusing a grant is a replay and fails; `active_grants` only returns unused, unrevoked, unexpired rows for an open
  bound turn or a flock grant. Mediation must query `active_grants_for_turn`; `consume_grant_for` uses one
  conditional `UPDATE ... RETURNING` to filter by turn and consume atomically.
- **queue barrier.** A pending gate holds the queue and blocks the composer: `gate` outranks `working` in
  `derive_state`, so `claim` and `submit` both stop. After `approve`/`deny` the next tick recomputes the state
  and resumes dispatch of the already queued items. `fail` or `unknown` is written on every post-claim path, so
  an item never stays stuck in `dispatching`.
- **policy.** The MVP policy has no allowlist entries and no persistent configuration yet. `argv[0]` must be an
  absolute, non-symlink executable authenticated against canonical trusted paths; basename matches such as
  `/tmp/cat` or `./cat` never classify risk. The semantic table is compartmentalized by program, subcommand and
  option. Unknown programs, unknown read arguments and executable-bearing forms fail closed to `Execute` or
  `Destructive`. Rules are exact and read-only, so they cannot authorize `git difftool --extcmd`, `cargo test`,
  `rg --pre` or trailing arguments. The fence reuses the same semantics and refuses opaque indirection such as
  `busybox sh` and `find -exec`. Policy code is split into `fence`, `semantics` and `evaluation` modules.
- **decision identity.** The actor is the effective uid from `geteuid`, never `$USER`, `/proc` or a placeholder.
  If identity is unavailable, approve/deny fail closed, leave the gate pending and append an `approval.refused`
  audit event with the reason and no actor id.
- **flock identity.** `--flock` is optional; the default id is `flock_<16 hex>` derived from the canonical working
  directory hash. Explicit ids are validated as `[A-Za-z0-9._-]{1,128}` so a name is never confused with a
  different checkout that happens to share its directory name.
- **spawn hardening.** The terminal protocol has no `env_clear` flag, so the adapter prefixes the sheep argv with
  `env -i` and re-injects only an allowlist (`PATH`, `HOME`, locale, XDG, Cargo/Rustup homes, ...). The spawn
  carries a `sheeps.sandbox = env-i/v1` label so pre-hardening terminals are never reused. Observation is only
  trusted when the Herdr turn number matches the one returned by the accepted send for that nonce.
- **out of scope here.** Attachments, `/diff`, `/log`, `/checks`, export, notifications, session pickers and
  grant management UI remain in M4/M5. The palette and the diagnostics overlay are present with contextual reasons.
