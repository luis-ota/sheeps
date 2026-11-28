# sheeps-herdr

Adapter for `herdr-core` (`hc`) in sheeps.

This is the only crate that knows JSON-RPC, `hc connect`, sockets, machine aliases and Core versions. It delivers **facts** about the runtime (records, events, operation results) and does not decide run success, approval, queueing or policy: `idle`, `done` and exit code `0` are not success.

## Contract

- Research baseline: `hc 0.1.22` (official OpenRPC pinned in `tests/fixtures/herdr/0.1.22/`), protocol generation `1`.
- Transport: `hc connect --json` + JSON Lines, JSON-RPC 2.0, monotonic IDs, independent reader and writer, default line limited to 8 MiB.
- The `methods` list of `hello` is the authority for capabilities; the version alone does not authorize optional calls.
- `ValidationMode::Compatible` accepts newer versions in the same generation with a warning; `ValidationMode::Strict` rejects any version different from the tested one.

## Port

`HerdrPort` covers `connect`, `spawn`, `get`, `list`, `send`, `read`, `wait`, `set_labels`, `set_keep`, `interrupt`, `kill`, `cancel_tree`, `subscribe` and `attach_plan`. The only public adapter is `HerdrClient`, which talks to the real `herdr-core` via `hc connect`.

Test doubles are not part of the API: `FakeTransport` exists only under `#[cfg(test)]`, and the scripted transport of the contract test lives in `tests/contract.rs`. Fixtures live in `tests/fixtures/herdr/<version>/`, outside the library build.

Canonical labels: `sheeps=true`, `sheeps.herd`, `sheeps.bot_id`, `sheeps.run_id`, `sheeps.attempt`, `sheeps.spawn_id`. They are validated locally (ULIDs, positive `attempt`) and cannot be removed or overwritten by a label patch from another run/spawn.

`TerminalRef` stores `core_id`, the permanent `machine_id` and `terminal_id`; the machine alias is volatile and is always resolved via `machine.list`.

## Security invariants

- **A timeout is an ambiguous result.** The Core may have executed the operation. The connection enters an ambiguous state and does not accept new non-idempotent calls until an authoritative read.
- **No blind retry** of `terminal.run`, `terminal.send`, `terminal.label`, `terminal.keep`, `terminal.interrupt`, `terminal.kill` and `terminal.wait`.
- `spawn` uses an explicit `argv` (never `sh -c` by default), `no_parent=true` when there is no parent, size `120x40`, and reconciliation by `sheeps.spawn_id`. A pending spawn returns `SpawnPending` and is not repeated.
- `cancel_tree` validates ownership before each mutation, interrupts leaves first, escalates to kill with bounded passes, and returns `CancelOutcome { complete, remaining, errors, detached_processes_may_survive }`. `complete = false` means that cleanup was not proven.
- Events use a dedicated connection (`hc connect` plain), an atomic initial snapshot, heartbeat, `missed` and gap detection; the consumer queue is bounded, and filling it produces `Lagged`/`ReconcileRequired` instead of silence.
- Errors never include terminal output; the `hc` `stderr` is only counted.

## Known limitations

1. **Plain mode only.** The client does `hello` with `framed=false` and does not implement channels/framing; if the Core responds framed, the subscription fails with `NeedsFramed`.
2. **Attach is not reimplemented.** `attach_plan` returns an `AttachPlan` for the CLI to run `hc attach` (with `--observe`, `--history`, `HC_SESSION`, inherited stdio and the TTY requirement).
3. **Automatic reconciliation exists only for `spawn`.** After a timeout in other operations, the caller must call `close()`, open a new connection and obtain an authoritative read (`get`/`list`) before repeating the operation; the crate does not guess the result and does not repeat non-idempotent calls.
4. **Cancellation is best-effort.** Detached processes may survive (`detached_processes_may_survive` on Unix), and an interrupt may return `InterruptEffect::StillWorking`; the client never turns that into success.
5. **`terminal.read` may be partial.** `complete=false` and `how=screen` indicate that only the screen was read; the text is not an authoritative transcript.
6. **`terminal.wait` with a timeout is a check-in.** `WaitOutcome::is_check_in()` covers `timeout`, `message` and `not_started`.
7. **No persistent event log.** A gap or a full queue requires a new snapshot (`ReconcileRequired`); there is no guaranteed replay.
8. **The machine alias is volatile.** An unknown alias fails closed with `MachineUnknown`; nothing is inferred from the name.
9. **The Core identity is permanent.** If `core.id` changes (state erased), old `TerminalRef`s are refused with `Conflict` instead of being migrated.
10. **Composition root wired to `HerdrClient`.** `crates/sheeps` reaches the Core through `HerdrClient` behind the `HerdrPort` trait (`src/chat/mod.rs`, `src/tui/herdr_runtime.rs`), and the workspace builds with it. The offline tests in this crate cover the adapter only, not the application wiring.

## Tests

- Offline: `cargo test -p sheeps-herdr` covers the handshake, capabilities, ID correlation, JSONL decoder, timeout without retry, JSON-RPC errors, labels/ownership, event reducer, cancellation tree and attach, using the fixture `tests/fixtures/herdr/0.1.22/contract.jsonl`.
- Real contract (opt-in): `HERDR_CONTRACT_HC=/path/to/hc cargo test -p sheeps-herdr --test integration_hc -- --ignored`. The test uses disposable `HOME`/`XDG_*` and an exclusive session; it never touches the user's state.

## Maintenance

When bumping the Core version: update `SUPPORTED_CORE_VERSION`, replace the fixtures (`hc.openrpc.json`, `released.openrpc.json`, `contract.jsonl`), review `map_rpc_error`, `REQUIRED_METHODS`/`OPTIONAL_METHODS`, and run the opt-in test with the real `hc`. The fixtures' `README` records the origin and the SHA-256 of the pinned OpenRPC.
