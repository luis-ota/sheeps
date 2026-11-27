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
- **F2 (mitigated) — all model-side text entry is refused.** `browser.act`
  rejects `fill`, `type`, `select`, `drag`, and free-form `press` with
  `E_HUMAN_INPUT_REQUIRED`; only named navigation keys (`Enter`, `Tab`, arrows,
  `Escape`) remain. Credentials and page-derived input belong in
  `browser.handoff`, where the operator types into their own browser.
- **F3 (fixed) — no typed value reaches the approval summary.** The summary
  shows a navigation key when one is used and never serializes a `value`. A
  human verifies credentials by performing them in the handoff surface.
  Reversible value previews are intentionally not implemented.

- **F4 (fixed) — scroll/hover failures are ambiguous.** Both scroll and hover
  now go through `mutation_failed`: a post-send failure marks the tab `unknown`
  and returns `E_UNKNOWN_RESULT` instead of a plain error.
- **F5 (fixed) — `fec0::/10` is private.** `classify_v6` now treats deprecated
  IPv6 site-local addresses as private, with tests for both `fec0::1` and a
  non-zero prefix form.
- **F6 (fixed) — the CLI wire accepts only fixed primitives.** It refuses every
  URL-bearing or free-form call (navigation, waits, typed actions, handoff,
  capture) before spawn, because `--json` serializes all arguments into the
  process-visible argv. Waits with `url`/`selector`, token-bearing URLs, and
  value-bearing fields are all rejected; those operations belong on the MCP
  wire.
- **F7 (blocked) — capture tools fail closed.** The gateway does not dispatch
  network/console capture or recording and omits them from its catalog. They
  remain unavailable until the gateway has a locally verifiable sanitizer;
  adapter-declared redaction claims are never trusted.
- **F8 (fixed) — DNS answers are capped.** `MAX_DNS_ANSWERS` is 16; both
  `SystemResolver` and `validate_resolved` fail closed above it. A hostile
  resolver can no longer force unbounded allocations.
- **F9 (partially fixed, medium) — cleanup checks `(bot, run)`.** The approval
  ledger is now removed by both ids and cleanup refuses to operate without an
  owned run profile. Artifact APIs remain keyed by globally unique run id, so
  converting every artifact path to `(bot, run)` remains open.
- **F10 (blocked, medium) — real Browse profiles are unavailable without
  isolation proof.** `BrowseAdapter::profile_isolation_proven` defaults false;
  the gateway refuses to open any real profile unless the adapter proves an
  exclusive browser process and storage directory. The fake explicitly opts in
  for offline tests. The current Browse MCP/CLI adapters provide no such proof,
  so no real session can be opened through them.
  - *What is missing, exactly:* a real adapter must (a) pass the per-run `0700`
    directory from `ProfileFiles` to Browse, (b) run a dedicated browser process
    for that directory, (c) read back the directory or process identity Browse
    actually used, and only then return `true` from
    `profile_isolation_proven`. This branch has not verified whether the Browse
    CLI/MCP wire offers (a)–(c); that needs the Browse binary and is not done
    here. The binary, Exa and Firecrawl were not touched. Until then the
    fail-closed refusal is the implemented control: no real session opens.
- **F11 (mitigated) — grants use the canonical SQLite store.**
  `StoreGrantRepository` shares the coordinator's `Store` writer and stores
  scoped records in its existing settings table; no parallel JSON file or
  migration is used. Production composition accepts this concrete repository.
  Dedicated typed grant tables and migration remain future coordination work;
  settings mutations must be restricted to trusted coordinator code.
- **F12 (fixed) — test-only sinks and ports are not nameable in production.**
  `NoopAudit` and `NoSessionGrants` are `cfg(test)`. `BrowserRuntime::new` is
  crate-private, so the only production constructor is `composition_ready`,
  which builds `GrantSessionPort` itself and accepts no caller-supplied
  `BrowserSessionPort`.
- **F13 (fixed) — grant file and pending reconciliation fail closed.**
  The JSON grant repository was removed, eliminating its ignored permission
  operations. The gateway marks its durable pending intents reconciled only after the
  sweep succeeds; a failed sweep is retried on the next call.

## What the composition root must still do

This branch exposes the tool family at `sheeps-browser::runtime::BrowserRuntime`,
but **does not touch `crates/sheeps`**. The following wiring is deliberately
absent and must be done before any sheep can call `browser.*`:

1. Build `BrowserRuntime::composition_ready` with a real `BrowseAdapter`,
   `ArtifactStore`, `HandleGenerator`, durable `AuditSink` backed by the
   workspace hash chain, an `ApprovalKey` from the key store, `ProfileFiles`,
   and a `StoreGrantRepository` sharing the coordinator's canonical `Store`. `NoopAudit`,
   `NoSessionGrants`, and the in-memory fake are `cfg(test)` and cannot be
   named in production.
2. Register the gateway's profile bindings and offered profiles through the
   trusted side (`gateway_mut`), and put the run's granted origins and
   `authenticated_sessions` decision on the coordinator-side `BrowserGrant`.
3. Add `browser.*` to a sheep's fence/template explicitly: no sheep gets the
   family by default, and the catalog returned by `BrowserRuntime::catalog`
   is what the MCP bridge must publish.
4. Route human gates and `a3` step-up through the coordinator's approval UI;
   a model argument can never carry an `ApprovalProof` (`parse_call` rejects
   the field).
5. Revoke grants in the canonical store at run end before calling
   `BrowserRuntime::end_run`; the port observes revocation on the next call.
6. Enforce egress on the browser cell (proxy/netns), pin the Browse/Chromium
   versions, keep `OPENCODE_BROWSER_TOOLS=plain`, and keep the relay token and
   profile outside every sheep sandbox.
7. Close F9 artifact keying, add proven isolation to the real Browse adapter,
   and verify its wire. Capture tools stay unavailable: `capture_outcome`
   forwards adapter-declared redaction labels without a local verifier, so even
   if the tool were re-enabled the gateway could not prove that a secret was
   removed. Never trust those claims.

## Production labeling

- The merge is **not production**: no composition-root wiring, no real Browse
  end-to-end validation, and the open gaps above (F1 residual, F9).
  F1 residual and F9 are medium. F2/F3 are mitigated in code, and F6/F7/F10
  are blocked fail-closed. Do not enable it for a real sheep or label the
  release production until the remaining gaps are closed and this file is
  updated.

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
  namespace that applies the same allowlist. Until that exists, capture tools
  fail closed in the gateway with `Unavailable("capture_disabled")`.
- A cross-origin redirect is refused when the landing page is observed, but
  Browse may already have fetched one or more intermediate hops (and sent
  cookies to them) before the gateway sees the result. Redirect chains are
  therefore not enforced hop by hop; that needs Browse to expose the chain or a
  proxy that applies the allowlist on every request.

## Profiles

- `ProfileFiles` creates `0700` directories per run and `close_ephemeral`
  erases them. The current Browse adapter cannot prove those directories map to
  exclusive browser storage, so runtime `open` fails closed unless an adapter
  explicitly proves isolation. No path is sent through model arguments.
- A profile must pin the browser it runs in. There is no single-browser
  fallback: an unpinned binding is refused with `E_PROFILE_DENIED`, so a Pastor
  profile can never silently use the operator's browser. Every open response
  must report the pinned browser id; a mismatch is refused.
- `runtime::SessionGrant` is a distinct, revocable record. `GrantSessionPort`
  reloads it from the injected repository on every call and checks bot, run,
  profile, opaque handle, origin, verb, expiry, and revocation. The binary still
  has to supply a durable repository.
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
- The gateway writes a content-free durable `Pending` audit intent before
  dispatch and a terminal event afterward. If finalization fails after an
  effect, the tab is marked unknown and the result is ambiguous. The audit sink
  still must provide durable append/recovery in the composition root; it is not
  atomic with the remote browser effect.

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
  recording support are unverified and fail closed with
  `Unavailable("capture_disabled")`; the gateway never trusts adapter-declared
  redactions.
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
