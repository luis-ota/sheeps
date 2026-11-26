# Browser integration gaps

This refactor is incomplete and is not ready for production or release.

## Network egress

- Top-level URLs are canonicalized and checked against `OriginPolicy`, and the
  host is resolved with a deadline before an open: every A/AAAA answer is
  classified, and a private, loopback, empty, mixed, slow, or unresolved answer
  is refused.
- Browse resolves the name again when it navigates, so this is not a
  rebinding-proof pin. The gateway pins the answers it classified on the
  session and reuses them for the landing check; a short (30 s) resolver cache
  only avoids a lookup per open. Closing the race needs Browse to accept a
  resolved address or to run behind an egress proxy.
- `allowedOrigins` only limits top-level navigations. **Subresource egress is
  not isolated by this crate**: a page can still fetch a private address from
  the browser. The deployment must force Chrome through a proxy or a network
  namespace that applies the same allowlist. Until that exists, network and
  console capture stay default-deny in every grant.

## Profiles

- `ProfileFiles` creates `0700` directories per run and `close_ephemeral`
  erases them, but **the directory is never passed to Browse**: `AdapterOpen`
  has no profile path and neither wire sends one. Browser-level profile or
  cookie isolation is therefore not enforced, and the crate does not claim it.
  Enforcing it needs a Browse open argument (or a per-profile browser process)
  that the coordinator sets from `ProfileFiles`.
- A profile must pin the browser it runs in. There is no single-browser
  fallback: an unpinned binding is refused with `E_PROFILE_DENIED`, so a Pastor
  profile can never silently use the operator's browser. Every open response
  must report the pinned browser id; a mismatch is refused.
- There is no `SessionGrant` type. The grant lives in `Principal::grant`, and
  the gateway copies the ceiling, version, and clearances into each decision;
  it is not a separately signed, revocable session object.
- A `Pastor` binding is coerced to `DataClass::Restricted` and must be
  read-only, so the operator's real browser is never treated as a lower class.
- `BrowserGateway::new` requires the approval key; a test that wants an
  ephemeral key must call `ApprovalKey::ephemeral` explicitly.

## Approval

- Core `Approval` only supports the existing `ActionPayload` variants and
  requires an attempt, policy and persistent domain events. The browser ledger
  is HMAC-authenticated, one-shot, keyed by `(bot, run, op_hash)`, and capped per
  run, but it is still in memory and is not a substitute for authenticated,
  durable coordinator decisions. `record_human_approval` is the trusted entry
  point and must never be reachable from a bot-facing surface.
- A gate is the `ToolOutcome::NeedsApproval` outcome, never an error.
- A spent request can be approved again with a new deadline; the old proof is
  still refused by its expiry and decision.
- Audit events are appended to an in-memory `Trace`/journal after dispatch.
  There is no atomic audit record committed with the effect and no durable
  write-ahead log, so a crash can lose the record of a call that happened.

## Artifact

- Core `Artifact` requires a run and attempt and has no browser data-class or
  destination policy. The local receipt is not a persisted core artifact.
- Directories are created `0700`, files `0600` (then read-only), and each run
  has an artifact/byte quota plus a retention sweep. Staging is capped and
  swept with the same retention window, and every failed capture or commit
  discards only its own staging file (an earlier artifact of the run survives).
  `discard_run` removes staging, stored, and sealed data for the run.
- A screenshot is committed only from the path the gateway chose; an adapter
  that reports another path is refused with `E_ARTIFACT_DENIED`.
- Recordings are always stored as `DataClass::Restricted`, because a recording
  can capture an authenticated session even when the profile declared a lower
  class.
- An upload must match a destination declared for its origin and class in the
  grant; a global upload clearance alone never authorizes a page.
- Artifact path checks are still vulnerable to races involving directory or
  symlink replacement. Use race-free directory-relative opens with no-follow
  semantics before accepting an untrusted artifact root or claiming immutable
  uploads.

## Browse backend

- Browse does not expose an atomic page-digest precondition for a mutation. A
  snapshot immediately before dispatch still leaves a race; the gateway's live
  check narrows it but cannot close it.
- The F0/F1 implementation and the real Browse wire contracts have not been
  verified end-to-end. F0 and F1 are partial: the catalog, typed requests,
  policy checks, and offline tests exist, while the real Browse wire, its group
  close, and its cancel/handoff primitives are unverified. Network, console and
  recording support are unverified and stay default-deny in any grant.
- Page metadata (URL, title, digest, text, artifacts) requires the provider
  clearance to cover the profile class for every tool that returns it, not only
  bulk reads; there is no partial redaction mode.
- Page text, URLs, and titles are `OpaqueText`; content and artifact outcomes
  carry a live digest, and recordings carry the digest observed before and
  after.
- A tab group is always prefixed with the run id, so a bot cannot join or name
  another run's group.
- Every observation that reports a challenge marks the tab `blocked_human`.
- A completed handoff marks the tab authenticated: its effective class and
  clearance become `restricted`, so later reads and screenshots are gated as
  `a2` even if the profile declared a lower class.
- A close whose error names a missing tab is mapped to `E_TAB_GONE` and the
  session is forgotten; other post-send close failures stay ambiguous. The
  string match is a heuristic because Browse has no documented structured code.
- `end_run` closes every tab first and deletes no run state (handles, approvals,
  idempotency, artifacts, profile) while any tab remains orphaned.
- A pending handoff is cancelled locally when the tab closes, the run ends, or
  the deadline passes. Browse has no documented cancel primitive, so the worker
  that is already waiting on Browse is released only by its own deadline; a real
  cancel needs a Browse-side operation.
- `status.next_step` is backend/diagnostic only and is not returned in a
  bot-facing `StatusReport`.
- A Browse version outside the tested series is refused; there is no
  `untested` acceptance path.

## MCP and CLI channels

- The MCP channel is single-flight per cell by design: a caller that cannot take
  it before its deadline fails with `E_BUSY` before sending, and a handoff
  occupies the cell while the human decides. Multiplexing is not implemented.
  A real separate handoff channel is also not implemented, so a long handoff
  blocks unrelated calls in the same cell; this is a declared gap.
- A `read` returns text and digest from one stable observation: the wire takes a
  200-item snapshot before and after extraction and fails with `E_CONFLICT` if
  the page changed. `find` always digests the same 200 items and only limits
  the displayed result afterwards.
- Reads and writes both have deadlines. Any failed write is treated as possibly
  sent (`after_send`) and reported as ambiguous, so a mutation is never retried
  blindly even when the write reports a broken pipe.
- The pinned-version policy (`check_version`) runs during `connect`; a missing or
  unsupported version fails closed before the first bot call.
- The MCP child is spawned in its own process group and close/drop kills the
  group, so helpers do not survive the session.
- The CLI wire is argv-visible, so it refuses `fill`, `type`, `press`, `select`,
  `drag`, and `upload`. Value-bearing actions exist only on the MCP wire.

## Idempotency

- A cache entry is bound to its target, profile, grant version, provider
  clearance and upload clearance. Reusing a key for another tab or profile, or
  after a grant downgrade, is `E_CONFLICT` and never a replay.
- A cached `open` is not replayable once `tabs.close` removed its tab; the retry
  sees `E_CONFLICT` and no second tab is created. A cached `tabs.close` after the
  session is forgotten is likewise `E_CONFLICT`, not the original `Closed`
  outcome.
- An `a2`/`a3` outcome is never replayed from cache: a retry with the same key
  asks for a fresh human decision, and a gated `open` is never replayed either.
- Entries are capped per run (256); a new key past the cap is refused before the
  call runs.
