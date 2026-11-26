# Gate display evidence

## What the render boundary is

`CommandEvidence` cannot be constructed by callers. Its only sanctioned source
is the `sheeps` binary's in-process TUI draw path:

1. The coordinator publishes a `ChatSnapshot`. For the active gate it ensures a
   display nonce exists (a ULID string minted once per pending gate), persists
   it with `Store::issue_gate_display`, and writes it into `GateView.nonce`. The
   nonce stays stable across refreshes so evidence drawn under it remains valid.
2. `sheeps::chat::render::draw` calls `sheeps_chat_proof::render_gate`, which
   draws every covered line of the gate and returns a `RenderCapability` only
   when all of them fit. The capability carries the exact command and the
   coordinator-issued nonce. Its fields are crate-private and it has no public
   constructor; consuming it with `into_evidence` is the sole path to
   `CommandEvidence`.
3. Only the binary's `draw_frame` turns that capability into evidence and calls
   `ChatCoordinator::mark_gate_displayed`, which asks the store to mark the gate
   displayed under that same nonce.
4. `Store::approve_chat_gate` / `deny_chat_gate` accept a decision only when the
   evidence nonce equals the pending gate's issued nonce **and** the gate was
   marked displayed. A stale nonce from an earlier frame cannot decide a
   re-displayed gate because issuing a nonce clears the previous display mark.

## What this boundary is not

This is **not** a security isolation between code in the same process. Any code
linked into the `sheeps` process can call `render_gate` and convert the result
into evidence, and any code with `&mut Store` can call `issue_gate_display` and
`mark_gate_displayed`. Drawing into a `TestBackend` outside the binary TUI path
therefore *can* fabricate a `CommandEvidence` value.

The store is the real boundary: it holds the durable record of which nonce was
issued for a pending gate and whether the trusted render path marked it shown.
A proof from an arbitrary draw carries a nonce the store never issued for that
gate and is refused. The compile-fail tests prove that the capability and
evidence constructors are not reachable from outside `sheeps-chat-proof`.

Action mediation is wired into the coordinator tick, but only for an
operator-authored, versioned allowlist that a human confirmed for that sheep
and workspace. With no confirmed allowlist the policy is restrictive, its rules
are empty and `take_requested_actions` has no effect: no action is polled,
gated or executed. Every proposed action still opens a gate unless a
human-approved grant for that exact command and turn is consumed; decisions
continue to require the nonce-bound display evidence described above.
