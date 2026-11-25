# sheeps-browser

Browse is the only browser backend for Sheeps sheep, and **no sheep talks to
Browse directly**. This crate is the browser slice of the coordinator's
`ToolGateway`: it authorizes, canonicalizes, classifies, audits, and dispatches
typed `browser.*` calls to a long-lived adapter inside the browser cell.

Design source: [`docs/architecture/browser.md`](../../docs/architecture/browser.md).

## What the bot can call

Only canonical `browser.*` tools with a typed request:

`browser.status`, `browser.open`, `browser.read`, `browser.find`,
`browser.screenshot`, `browser.wait`, `browser.scroll`, `browser.hover`,
`browser.act`, `browser.upload`, `browser.download`, `browser.handoff`,
`browser.capture_network`, `browser.capture_console`, `browser.record`,
`browser.tabs.close`, `browser.profile.bind`, `browser.pastor_lend`.

`eval`, `execute`, `settings`, and `webmcp` are not `browser.*` tools, are
filtered from the adapter catalog, and return `E_UNKNOWN_TOOL` if called
directly. Reading uses one fixed expression owned by the adapter.

## Classes and gates

| Class | Meaning | Examples |
|---|---|---|
| `a0` | read/reversible, no notification | status, read, find, screenshot, wait |
| `a1` | reversible mutation, notified | open, scroll, hover, handoff, console |
| `a2` | exact human approval | act, upload, download, network, record |
| `a3` | double confirmation + local step-up | profile.bind, pastor_lend |

A gate is bound to `(op_hash, profile, handle, page_digest, policy_version,
grant_version, expires_at)`. A navigation or page change invalidates it with
`E_CONFLICT`; an approval never widens a missing scope.

## Handles, profiles, artifacts

- The bot sees `bh_...` handles. The real Browse tab id and browser id stay in
  the gateway.
- The default profile is ephemeral per run and is erased at the end. Persistent
  profiles are encrypted, `a3`, and bound to one bot and one workspace.
- Screenshots, recordings, and uploads use gateway `artifact_id`s and staging,
  never model-supplied paths.

## Adapters

- `adapter::mcp::McpBrowseAdapter` is the product path: a long-lived MCP session
  with `OPENCODE_BROWSER_TOOLS=plain`, auto-update off, and the dangerous cookie
  and file switches removed. It never reads or passes the relay token.
- `adapter::cli::CliBrowseAdapter` is the diagnostic fallback through an
  injected `CommandRunner`; tests never spawn Browse.
- The in-memory `adapter::fake::FakeBrowse` is compiled only under `#[cfg(test)]`.

## Security invariants

- No token, MCP process, browser id, profile path, or real tab id ever enters a
  bot request or outcome.
- `allowedOrigins` is not treated as egress: `OriginPolicy` rejects loopback,
  private, link-local, metadata, single-label internal names, and non-HTTP
  schemes before Browse sees the URL.
- Page text is sanitized (ANSI/OSC, C0/C1, bidi, zero-width), truncated, hashed,
  and marked `trust=untrusted`.
- A `challenge` from Browse marks the session `blocked_human`; it is not a retry.
- Handoff belongs to the run; a timeout is `E_HANDOFF_TIMEOUT` with an `unknown`
  state, never success.
- Audit records contain ids, classes, origins, and digests, never page text,
  cookies, credentials, or artifact bytes.

## Tests

The crate tests run entirely offline:

```sh
cargo test -p sheeps-browser
```

Coverage includes origin canonicalization and egress rejection, class
classification, catalog filtering, handle scope, profile binding and ephemeral
cleanup, approval matching and expiry, page-change conflicts, read-only refusal,
quotas, idempotent reads, artifact staging, CLI/MCP adapters with scripted
transports, version detection, handoff timeouts, and offline fail-closed.
