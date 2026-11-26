# Browser integration gaps

**Status: not production, not wired.** This merge must not be labeled
production-ready and is not wired into the `sheeps` composition root. It touches
only `crates/sheeps-browser` and the workspace lock entry; **it does not change
`crates/sheeps`**, which never constructs a `BrowserGateway`, calls
`open_run_profile`, or supplies `ProfileFiles`. F0/F1 are partial and the gaps
below are open.

## Severity register

- **F1 (fixed here) — handoff authentication was per tab.** A completed handoff
  now marks the `ProfileId`; the gate consults that mark for every tab of the
  profile, and a tab opened later inherits it without another handoff. A test
  opens a second tab and shows it is authenticated while its read is gated as
  `a2`.
- **F1 residual (medium) — the profile mark is in memory and is not a real
  profile boundary.** Authentication is a `BTreeSet<ProfileId>` in this
  process: it is lost on restart, a persistent profile that outlives the
  process comes back unauthenticated, and the mark does not isolate profiles
  that share one browser or profile directory. It is only as strong as the
  deployment's real browser/profile separation, which this crate still does not
  enforce. What is fixed here: content read from an authenticated tab taints
  the run, so a later `browser.open` URL is refused with `E_TAINTED_URL` before
  DNS or approval; a handoff also requires the explicit
  `BrowserGrant::allow_authenticated_sessions` decision.
- **F2 (high) — credential rejection is heuristic.** `browser.act` refuses
  `fill`/`type` only when the reference/role/name matches a short hint list or
  the value is 6–8 digits. A password typed into a generically named field, a
  passphrase, an alphanumeric OTP, or a value sent through `press`/`select`
  bypasses it. The real fix is field classification from the accessibility
  tree and keeping all credential entry in `browser.handoff`.
- **F3 (high) — approval summary omits key and values.** `press` does not show
  its `key`, and `fill`/`type` show only a truncated value digest, so the human
  cannot verify the exact keystroke or value. A redacted but reversible preview
  (or operator-side entry) is required.
- **F4 (fixed) — scroll/hover failures are ambiguous.** Both scroll and hover
  now go through `mutation_failed`: a post-send failure marks the tab `unknown`
  and returns `E_UNKNOWN_RESULT` instead of a plain error.
- **F5 (fixed) — `fec0::/10` is private.** `classify_v6` now treats deprecated
  IPv6 site-local addresses as private, with tests for both `fec0::1` and a
  non-zero prefix form.
- **F6 (fixed) — an `open` URL no longer reaches the CLI argv with a secret.**
  The diagnostic CLI wire refuses `navigate` when the URL carries a query,
  fragment, userinfo, or encoded `?`, before spawning any process. Plain
  URLs still work for diagnostics; token-bearing URLs belong on the MCP wire.
- **F7 (open, medium) — `capture_network` has no local denylist.** The gateway
  returns Browse-provided text and trusts adapter-declared redactions; it does
  not itself deny `Authorization`, `Cookie`, `Set-Cookie`, bearer tokens, or
  query secrets. Capture stays disabled by coordinator policy until fixed.
- **F8 (fixed) — DNS answers are capped.** `MAX_DNS_ANSWERS` is 16; both
  `SystemResolver` and `validate_resolved` fail closed above it. A hostile
  resolver can no longer force unbounded allocations.
- **F9 (partially fixed, medium) — `end_run` ownership is checked.** Cleanup
  now refuses to delete state when the run's ephemeral profile is owned by a
  different bot, and taint is cleared by `(bot, run)`. The artifact store and
  approval ledger are still keyed by `run` alone internally; making every
  store key `(bot, run)` remains open.
- **F10 (partially fixed, medium) — `open_run_profile` is reachable from the
  composition seam.** `BrowserRuntime::composition_ready` requires
  `ProfileFiles`, so a run profile is created and registered. The directory is
  still **not** passed to Browse (`AdapterOpen` has no profile path), so
  browser-level profile isolation is not enforced; a Browse open argument or a
  per-profile browser process is still required.

## What the composition root must still do

This branch exposes the tool family at `sheeps-browser::runtime::BrowserRuntime`,
but **does not touch `crates/sheeps`**. The following wiring is deliberately
absent and must be done before any sheep can call `browser.*`:

1. Build `BrowserRuntime::composition_ready` with a real `BrowseAdapter`,
   `ArtifactStore`, `HandleGenerator`, durable `AuditSink` backed by the
   workspace hash chain, an `ApprovalKey` from the key store, `ProfileFiles`,
   and a `BrowserSessionPort` over the pastor's grant store. Never use
   `NoSessionGrants`, `NoopAudit`, or the in-memory fake outside tests.
2. Register the gateway's profile bindings and offered profiles through the
   trusted side (`gateway_mut`), and put the run's granted origins and
   `authenticated_sessions` decision on the coordinator-side `BrowserGrant`.
3. Add `browser.*` to a sheep's fence/template explicitly: no sheep gets the
   family by default, and the catalog returned by `BrowserRuntime::catalog`
   is what the MCP bridge must publish.
4. Route human gates and `a3` step-up through the coordinator's approval UI;
   a model argument can never carry an `ApprovalProof` (`parse_call` rejects
   the field).
5. Implement `BrowserSessionPort` over a durable, revocable grant store and
   revoke grants at run end before calling `BrowserRuntime::end_run`.
6. Enforce egress on the browser cell (proxy/netns), pin the Browse/Chromium
   versions, keep `OPENCODE_BROWSER_TOOLS=plain`, and keep the relay token and
   profile outside every sheep sandbox.
7. Close F7 (local capture denylist), the F9 run-keyed stores, F10 browser
   profile passing, F2/F3 credential classification and approval previews, and
   verify the real Browse wire. Until then `capture_network`,
   `capture_console`, and `record` stay disabled by coordinator policy and the
   crate is not production.

## Production labeling

- The merge is **not production**: no composition-root wiring, no real Browse
  end-to-end validation, and the open gaps above (F1 residual, F2–F10). F2 and
  F3 are high; F1 residual, F5, F7, F9, and F10 are medium; F4, F6, and F8 are
  low. Do not enable it for a real sheep or label the release production until
  the high/medium gaps are closed and this file is updated.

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
  console capture are disabled by coordinator policy until fixed.
- A cross-origin redirect is refused when the landing page is observed, but
  Browse may already have fetched one or more intermediate hops (and sent
  cookies to them) before the gateway sees the result. Redirect chains are
  therefore not enforced hop by hop; that needs Browse to expose the chain or a
  proxy that applies the allowlist on every request.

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
  recording support are unverified and are disabled by coordinator policy until
  fixed.
- Page metadata (URL, title, digest, text, artifacts) requires the provider
  clearance to cover the profile class for every tool that returns it, not only
  bulk reads; there is no partial redaction mode.
- Page text, URLs, and titles are `OpaqueText`; content and artifact outcomes
  carry a live digest, and recordings carry the digest observed before and
  after.
- A tab group is always prefixed with the run id, so a bot cannot join or name
  another run's group.
- A structured `challenge` field in an open response, page update, or snapshot
  marks the tab `blocked_human`. Challenge detection depends on that structured
  field: a challenge that Browse only renders as page text or a URL is not
  recognized.
- A completed handoff marks the **profile** authenticated: its effective class
  and clearance become `restricted` for every tab of that profile, including
  tabs opened later, so reads and screenshots are gated as `a2` even if the
  profile declared a lower class. The mark is removed when the run's ephemeral
  profile is erased; a persistent profile stays authenticated across runs.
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
  session is forgotten reauthorizes against a handle that no longer resolves, so
  the retry sees `E_TAB_GONE`, not the original `Closed` outcome.
- An `a2`/`a3` outcome is never replayed from cache: a retry with the same key
  asks for a fresh human decision, and a gated `open` is never replayed either.
- Entries are capped per run (256); a new key past the cap is refused before the
  call runs.
