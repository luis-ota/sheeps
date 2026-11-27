# Browser tool family at the runtime seam

**Status: adapter ready, binary not wired.** This branch exposes `browser.*`
to the coordinator's tool runtime through `sheeps-browser::runtime`, but it
does not change `crates/sheeps`. No sheep can call these tools until the
composition root performs the steps below.

## What is exposed

`BrowserRuntime::catalog(&principal)` publishes each granted tool as a
`ToolDescriptor` with the same shape as the web family: canonical `browser.*`
name, family `browser`, effective `a0`–`a3` class, idempotency flag, and a
non-sensitive description. Classes follow the capataz model:

- `a0`: `status`, `read`, `find`, `screenshot`, `wait`, `tabs.close`;
- `a1`: `open`, `handoff` (notification, no gate);
- `a2`: `scroll`, `hover`, `act`, `upload`, `capture_network`, `capture_console`,
  `record` (exact human approval for scroll/hover too: they can change page
  state and return page metadata);
- `a3`: `profile.bind` (double confirmation plus local step-up).

Reading a confidential profile raises content tools to `a1`; reading a
restricted or authenticated profile raises them to `a2`. Authentication is
never inferred from page text.

`BrowserRuntime::invoke` accepts a model-facing `ToolCall` (name plus JSON
arguments), parses it into a typed `BrowserRequest` with an allowlisted field
set, asks the injected `SessionGrantRepository` (through `GrantSessionPort`)
for a live grant, and dispatches through `BrowserGateway`. Raw Browse primitives (`eval`, `execute`, `settings`,
`webmcp`) are `E_UNKNOWN_TOOL`; credential fields, browser/tab ids, file paths,
and model-supplied approval proofs are `E_INVALID_REQUEST`. The exact human
approval is attached only by the trusted coordinator via `invoke_typed`.

## Injected ports

- `BrowseAdapter`: the only component that speaks Browse; holds the token,
  never exposes it. Tests inject a scripted adapter/fake, never a real browser.
- `ArtifactStore`: staged screenshots and sealed uploads, with gateway-chosen
  paths.
- `HandleGenerator`, `Clock`, `ApprovalKey`: injected; the gateway never mints
  its own approval key.
- `AuditSink`: **must be durable** in production (workspace hash chain). Its
  `record` returns `Result` and a failure fails the call closed.
- `ProfileFiles`: required by `composition_ready`; per-run `0700` directories,
  erased at run end.
- `StoreGrantRepository`: coordinator-owned revocable grants in the canonical
  SQLite store's settings table, using the same mutex-protected `Store` writer.
  No separate JSON grant file exists. Production `composition_ready` accepts
  this concrete repository and builds the grant-checking port itself. The
  in-memory repository and `NoSessionGrants` are test-only.
- `SessionGrant`: explicit `(grant_id, bot, run, profile, origins, verbs,
  expiry, revocation, approval_id)` record. A handoff also requires
  `BrowserGrant::allow_authenticated_sessions`.
- `ContentTaint` and `ToolCall` are provider-neutral contracts in
  `sheeps-tools-contracts`, shared with `sheeps-web-tools` through re-exports.
  Both families now use one definition of authenticated provenance and one
  argument-redacting `Debug`, so the two providers cannot drift apart on
  taint or logging safety.

## Authenticated content does not become public egress

The pastor types credentials into his own browser during a handoff. Once a
call returns page-derived content or metadata from an authenticated or persistent
profile, the run is tainted:
`browser.open` is refused with `E_TAINTED_URL` before DNS, gate, or adapter
dispatch. The coordinator can also set `Principal.taint` from its own trusted
provenance. No cookie, header, token, password, OTP, profile path, or real tab
id appears in a request, outcome, or audit event.

## What the composition root must still do

1. Construct `BrowserRuntime::composition_ready` with production ports,
   including a `StoreGrantRepository` sharing the coordinator's `Store`;
   `NoopAudit`, `NoSessionGrants`, and the in-memory repository are test-only.
2. Register profile bindings and offered profiles through `gateway_mut`, and
   put granted origins, tools, class ceiling, and the authenticated-session
   decision on the coordinator's `BrowserGrant`.
3. Enable `browser.*` only in the fences/templates that opt in, and publish
   exactly the descriptors returned by `catalog`.
4. Route gates and `a3` step-up through the human approval UI, and revoke
   session grants at run end before `end_run`.
5. Enforce egress in the browser cell (proxy/netns); pin Browse, Chromium, and
   the extension, keep `OPENCODE_BROWSER_TOOLS=plain`, auto-update off, and
   keep the relay token/profile outside the sheep sandbox.
6. `capture_network`, `capture_console`, and `record` are not dispatched: the
   gateway refuses them with `Unavailable("capture_disabled")`, hides them from
   the catalog, and never trusts adapter-declared redactions. Close the
   remaining items in `GAPS.md` (F2, F3, F9, F10, real Browse wire verification)
   before labeling the release production.

## Validation

All crate tests are offline (no network, no real browser):

```sh
cargo fmt --all && cargo fmt --all -- --check
cargo clippy -p sheeps-browser --all-targets -- -D warnings
cargo test -p sheeps-browser
```
