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
  enforce.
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
- **F4 (low) — scroll/hover failures are not ambiguous.** Both are
  non-idempotent page effects, but a post-send adapter failure returns a plain
  error and does not mark the tab `unknown`; it should be
  `E_UNKNOWN_RESULT` like `act`.
- **F5 (medium) — `fec0::/10` is treated as public.** Deprecated IPv6
  site-local addresses are absent from `classify_v6`, so they pass the public
  check. They must be classified private and covered by a test.
- **F6 (low) — an `open` URL reaches the CLI argv.** The diagnostic CLI wire
  passes the URL as a process argument, so a query token in the URL is visible
  to local users through the process list. The CLI is diagnostic only; product
  traffic uses the MCP wire, which does not put the URL in argv. Do not enable
  the CLI path beyond diagnostics until this is fixed or token-bearing URLs are
  refused.
- **F7 (medium) — `capture_network` has no local denylist.** The gateway
  returns Browse-provided text and trusts adapter-declared redactions; it does
  not itself deny `Authorization`, `Cookie`, `Set-Cookie`, bearer tokens, or
  query secrets. Capture is disabled by coordinator policy until fixed, and the
  gateway still needs its own allowlist/redaction before it is enabled.
- **F8 (low) — DNS answers are unbounded.** `SystemResolver` collects every
  A/AAAA answer without a cap, and validation walks all of them, so a hostile
  resolver can force large allocations and long classification. A hard answer
  cap must fail closed.
- **F9 (medium) — `end_run` deletes by run id across bots.** It closes only the
  caller bot's tabs, but approvals, artifacts, and the ephemeral profile are
  keyed and deleted by `run` alone. A mismatched `(bot, run)` can delete another
  bot's run state; cleanup must verify ownership and key every store by
  `(bot, run)`.
- **F10 (medium) — `open_run_profile` is unusable.** It requires
  `with_profile_files`, which no composition-root caller sets, and no crate
  calls it. Even when called, the directory is never passed to Browse, so it
  only creates an unused directory.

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
