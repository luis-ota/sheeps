# sheeps-browser

> **Status: not production, not wired.** This merge must not be deployed,
> enabled for real sheep, or labeled production. It touches only
> `crates/sheeps-browser` and the workspace lock entry: **it does not change
> `crates/sheeps`**, which never constructs a `BrowserGateway`, calls
> `open_run_profile`, or supplies `ProfileFiles`. F0/F1 are only partial, and
> the remaining gaps in `GAPS.md` (F1 residual and F2/F3, among others) remain
> open. Real Browse use is blocked until profile isolation is proven.
>
> **F6 (fixed):** the diagnostic CLI refuses `open` URLs with a query,
> fragment, userinfo, or encoded `?` before spawning a process, so a token
> never reaches argv. Product traffic uses the MCP wire.
>
> The composition seam is `runtime::BrowserRuntime`: model-facing `ToolCall`s
> become typed requests only after an injected session grant is checked, and
> the catalog is published as `ToolDescriptor`s with `a0`–`a3` classes. The
> binary is still not wired; see [`RUNTIME.md`](RUNTIME.md).

Browse is the only browser backend for Sheeps sheep, and **no sheep talks to
Browse directly**. This crate is the browser slice of the coordinator's
`ToolGateway`: it authorizes, canonicalizes, classifies, audits, and dispatches
typed `browser.*` calls to a long-lived adapter inside the browser cell.

Design source: [`docs/architecture/browser.md`](../../docs/architecture/browser.md).

## What the bot can call

Only canonical `browser.*` tools with a typed request:

`browser.status`, `browser.open`, `browser.read`, `browser.find`,
`browser.screenshot`, `browser.wait`, `browser.scroll`, `browser.hover`,
`browser.act`, `browser.upload`, `browser.handoff`, `browser.tabs.close`,
`browser.profile.bind`. `browser.capture_network`, `browser.capture_console`,
and `browser.record` are recognized but never dispatched: they fail closed with
`Unavailable("capture_disabled")` and are omitted from the catalog until a
local sanitizer exists.

`download` and the pastor lending stub are not part of the catalog: a bot
cannot turn a page into arbitrary bytes, and lending a profile needs its own
authorization model.

`eval`, `execute`, `settings`, and `webmcp` are not `browser.*` tools, are
filtered from the adapter catalog, and return `E_UNKNOWN_TOOL` if called
directly. Reading uses one fixed expression owned by the adapter.

## Classes and gates

| Class | Meaning | Examples |
|---|---|---|
| `a0` | read/reversible, no notification | status, read, find, screenshot, wait |
| `a1` | reversible mutation, notified | open, handoff |
| `a2` | exact human approval | scroll, hover, act, upload, network, console, record |
| `a3` | double confirmation + local step-up | profile.bind |

A gate is bound to `(op_hash, profile, handle, page_digest, policy_version,
grant_version, expires_at)`. The `op_hash` is an HMAC the bot cannot forge and
each decision is consumed once; a navigation or page change invalidates the
gate with `E_CONFLICT`, and an approval never widens a missing scope.

Session state narrows the matrix: a `blocked_human` tab accepts only `handoff`
and `tabs.close`, an `unknown` tab accepts only `tabs.close`, and nothing reads
or acts on a tab whose state is not known to be safe. A completed handoff marks
the **profile** `authenticated`, so every tab of that browser profile — including
ones opened later — is treated as `restricted` for class and clearance, even if
the profile had a lower class. A new tab inherits the mark without another
handoff. The mark is in memory: it is lost on restart, a persistent profile
comes back unauthenticated, and it does not create real isolation between
profiles sharing one browser (F1 residual).

Every gated content tool (`read`, `find`, `screenshot`, `wait`, capture,
`upload`, `record`) re-checks the live page digest before it runs, so an
approved action never applies to a page that changed after the decision. A
cached `a2`/`a3` result is not replayed: a retry asks for a fresh decision, and
a retry of a gated `open` never opens a second tab from cache.

## Handles, profiles, artifacts

- The bot sees `bh_...` handles. The real Browse tab id and browser id stay in
  the gateway. A profile must name the browser it runs in; there is no fallback
  to the single connected browser, so an unpinned profile (including a Pastor
  one) never lands on somebody else's browser. Every open response must report
  the chosen browser id, and a page that reports another id is refused.
- Profile directories are created per run and erased at the end. The current
  Browse adapter cannot prove exclusive browser storage, so real `open` fails
  closed unless an adapter explicitly proves profile isolation. Persistent
  profiles are encrypted, `a3`, and bound to one bot and one workspace; a Pastor
  binding is always `restricted` and read-only. `open` preserves a binding's
  read-only setting.
- Page metadata is page data: `open`, `read`, `find`, `screenshot`, `wait`,
  `scroll`, `hover`, `act`, `upload`, `handoff`, and captures all require the
  provider clearance to cover the profile's class, not only bulk reads.
- Screenshots and uploads use gateway `artifact_id`s and staging,
  never model-supplied paths. Stored artifacts are write-once; an upload is
  sealed into a private copy whose hash, size, and data class are bound into
  the approval and re-checked before Browse receives the file, and the
  destination origin must be declared for that class in the grant. Capture and
  recording tools are currently unavailable. Artifact directories are `0700`, files are
  `0600` and then read-only, each run has an artifact/byte quota, staging is
  capped and swept with the retention window, and every failed capture discards
  only its own staging file.

## Adapters

- `adapter::mcp::McpBrowseAdapter` is the product path: a long-lived MCP session
  with `OPENCODE_BROWSER_TOOLS=plain`, auto-update off, and the dangerous cookie
  and file switches removed. It never reads or passes the relay token. The
  channel is single-flight per cell: a concurrent call fails with `E_BUSY` before
  sending, reads and writes have deadlines, the pinned version is checked during
  `connect`, and the child runs in its own process group so closing it kills the
  whole Browse tree.
- `adapter::cli::CliBrowseAdapter` is the diagnostic fallback through an
  injected `CommandRunner`; tests never spawn Browse. It refuses all navigation
  because every URL may contain a secret in its path or query and argv is
  process-visible. Value-bearing actions are also refused; product calls use
  MCP only.
- Both wires share one primitive table in `adapter.rs`; `eval` and the other
  forbidden primitives are absent from every public path.
- The in-memory `adapter::fake::FakeBrowse` is compiled only under `#[cfg(test)]`.

## Security invariants

- No token, MCP process, browser id, profile path, or real tab id ever enters a
  bot request or outcome.
- `allowedOrigins` is not treated as egress: `OriginPolicy` rejects loopback,
  private, link-local, metadata, single-label internal names, and non-HTTP
  schemes before Browse sees the URL. Before any open, the host is resolved with
  a timeout and every A/AAAA answer is classified; a private, loopback, empty,
  slow, or unresolved answer is refused. The answers are pinned on the session
  and reused for the landing check, with a short (30 s) cache only to avoid a
  lookup per open. Subresource egress is **not** covered by this check and needs
  an operator-enforced browser proxy (see `GAPS.md`).
- URLs reject raw C0/DEL controls and the bidi/zero-width code points that can
  disguise an address, including their percent-encoded forms.
- Page text, URLs, and titles are sanitized (ANSI/OSC, C0/C1, bidi, zero-width),
  truncated, hashed, and marked `trust=untrusted`; the text, URL, and title are
  wrapped in `OpaqueText`, which has no `Display` or `Deref` and a length-only
  `Debug`.
- Page identity hashes length-prefix every field, so a title cannot absorb bytes
  from the outline to collide with another page.
- A structured `challenge` field in an open response, page update, or snapshot
  marks the session `blocked_human`; it is not a retry. A challenge that Browse
  renders only as page content is not recognized (see `GAPS.md`).
- Every content or artifact outcome carries the live page digest observed after
  the call, so the next action can bind to it; a recording also carries the
  digest observed immediately before it started. A `read` returns the text and
  the digest from one stable observation, and `find` always digests the same
  200-item snapshot before applying its display limit.
- A tab group is always prefixed with the run id and each open attempt adds its
  own suffix, so a bot cannot join or name another run's group and an abandoned
  open cannot close tabs from an earlier attempt.
- A tab Browse reports as gone is forgotten and the call fails `E_TAB_GONE`; it
  cannot be resolved again. On a close, an error that is recognized as a
  missing tab (an explicit tab code or a message naming a gone tab) maps to the
  same `E_TAB_GONE`; any other post-send close failure stays
  `E_UNKNOWN_RESULT`. The close classification is a string heuristic, because
  Browse has no documented structured code for it.
- Ending a run closes its tabs first. If any tab cannot be closed, no run state
  (handles, approvals, idempotency entries, artifacts, profile) is deleted: the
  caller must reconcile the orphan tabs and retry.
- A pending handoff is cancelled when its tab closes, the run ends, or the
  deadline passes. Browse has no documented cancel primitive, so the cancel is
  local today (see `GAPS.md`).
- A state-changing call that may have reached Browse and then failed is
  `E_UNKNOWN_RESULT` and marks the tab `unknown`; it is never retried blindly.
  Any failed MCP write is treated the same way, even a broken pipe.
- Both wires spawn their child in its own process group with an allowlisted
  environment, so a deadline or close kills the whole tree and relay tokens and
  cloud credentials are not inherited.
- Handoff belongs to the run; a timeout is `E_HANDOFF_TIMEOUT` with an `unknown`
  state, never success.
- An idempotent retry is reauthorized before a cached outcome is replayed. The
  cache is bound to the target, profile, grant version, and clearances: another
  tab or profile, a grant downgrade, or a closed tab is `E_CONFLICT`, and a
  cached `open` never outlives `tabs.close`.
- The approval ledger is keyed by `(bot, run, op_hash)`, so one run can never
  replace or spend another run's request even for identical bytes.
- The gateway constructor requires the approval key: it can never mint a
  process-local key on its own.
- A Browse version outside the tested series is refused, not accepted as
  `untested`.
- `browser.status` never returns Browse's free-form `next_step`; that string
  stays backend/diagnostic.
- Audit records contain ids, classes, origins, and digests, never page text,
  cookies, credentials, or artifact bytes.

## Tests

The crate tests run entirely offline:

```sh
cargo test -p sheeps-browser
```

Coverage includes origin canonicalization, DNS answer classification, hidden-URL
rejection, egress rejection, class classification, metadata clearance, catalog
filtering, handle scope, profile binding and ephemeral cleanup, approval
matching/expiry/per-run isolation, page-change conflicts, read-only refusal,
quotas, idempotency across tabs/profiles/clearance, artifact staging, privacy
modes, per-run artifact quotas, retention sweeps, CLI/MCP adapters with scripted
transports, version detection, challenge blocking, tab-gone cleanup, handoff
timeouts, and offline fail-closed.

## Known gaps

This crate is not production-ready. Subresource egress isolation (a browser-level
proxy or network namespace), rebinding-proof DNS pinning, durable coordinator
approvals, persisted core artifacts, race-free artifact opens, an atomic
page-digest precondition in Browse, MCP multiplexing (the channel is
single-flight and fails fast), and end-to-end verification against a real Browse
are still open. Content read from an authenticated tab taints the run: later
`browser.open` URLs are refused with `E_TAINTED_URL`. See [`GAPS.md`](GAPS.md)
and [`RUNTIME.md`](RUNTIME.md) before wiring it into the composition root.
