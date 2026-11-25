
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
- **gates.** Decision keys are `a`, `t`, `f` and `d` only. `enter` has no decision path in the keymap and the store
  requires `command_visible = true`; a grant is inserted in the same transaction as the approval. Commands are
  canonicalized as `ActionCommand` and hashed, so changing argv, cwd or paths invalidates the grant.
- **policy.** The MVP policy has no allowlist entries and no persistent configuration yet. A destructive action or
  an always-gated family produces a gate; denied actions are audited with `policy.denied` and a system line.
- **out of scope here.** Attachments, `/diff`, `/log`, `/checks`, export, notifications, session pickers and
  grant management UI remain in M4/M5. The palette and the diagnostics overlay are present with contextual reasons.
