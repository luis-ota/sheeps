# sheeps-web-tools

Exa `search.*` and Firecrawl Local `web.*` behind the coordinator-side Sheeps
`ToolGateway`. The sheep receives JSON tool calls and typed outcomes only. It
never receives an Exa key, a Firecrawl token, a provider endpoint, a raw crawl
id, a browser surface, or arbitrary HTTP options.

## Catalog

| Tool | Class | Notes |
|---|---|---|
| `search.query` | `a0` | `auto`/`lite`, 1–10 results, highlights, DLP, region, cache, budget |
| `search.deep` | `a0` | `deep`/`deep-lite`, schema bounds, separate budget, never cached |
| `search.status` | `a0` | Own workspace budget and quota status |
| `search.cache.purge` | `a2` | Exact approval; own workspace only |
| `web.read` | `a0` | Public URL, sanitized markdown/links, 64 KiB default inline cap |
| `web.find_links` | `a0` | Same-origin links, no page content |
| `web.batch` | `a1` | Explicit URL list, JSON artifact |
| `web.crawl.start` | `a1` | Bounded crawl, opaque `wh_` handle |
| `web.crawl.status` | `a0` | Owner-scoped handle, artifact on completion |
| `web.crawl.cancel` | `a0` | Idempotent for a known owner-scoped handle |

A batch or crawl request above its standing grant cap, but within the hard
limit, becomes `a3` for that exact operation. It requires human approval and
local step-up; it does not widen the standing grant.

## Security boundaries

- Search queries are egress. NFC/whitespace normalization, secret/PII DLP,
  data-class checks, and authenticated-taint refusal run before HTTP.
- Exa uses fixed US/EU provider origins. Redirect following is disabled so a
  key is never forwarded to another host.
- Firecrawl Local accepts only a loopback operator endpoint and a private local
  token. Any `source: "firecrawl-cloud"` response fails with
  `E_CLOUD_FALLBACK`.
- Web URLs are canonicalized, limited to granted exact origins, and every DNS
  answer must be public. IP literals, userinfo, non-default ports, private
  ranges, metadata addresses, and internal suffixes are refused.
- Model payloads cannot carry cookies, headers, tokens, grants, sessions,
  profiles, proxies, or credentials.
- Audit records hashes, origins, counts, costs, decisions, and receipts. It
  never records raw queries, highlights, page bodies, provider errors, or keys.

## Cache and cost

Search uses a 500-entry L1 LRU (15 minutes), workspace-scoped SQLite L2
(1 hour for `auto`, 24 hours for `lite`), and an explicit 24-hour stale window.
Deep search and `freshness_hours=0` are never cached. Cache hits cost zero;
stale results always carry `stale=true`.

Cost is reserved before provider dispatch and settled from Exa's
`costDollars.total`, falling back to a marked estimate. Query/deep run budgets,
combined daily spend, call counters, and rate windows are enforced by the
gateway. Firecrawl Local has no per-call provider fee; its operational cost is
tracked outside this crate.

## Tests

`tests/http_fake.rs` uses Wiremock local HTTP servers. No correctness test
reaches the public internet. The suite covers request construction, retries,
error mapping, cache isolation/stale behavior, DLP/taint, budget refusal,
region checks, sanitization, artifact truncation, SSRF, cloud-fallback refusal,
approval classes, and opaque handle ownership.

## Composition status

The crate is implemented but not yet wired into the `sheeps` binary. The
composition contract is now made of explicit types, not documentation-only
conventions:

- `WebToolsSecrets::load/from_environment`: both credentials loaded once from
  an env var or a `0600` file, with `FIRECRAWL_CLOUD=off` required. Values are
  never serialized, logged, or written to the audit database.
- `DurableAudit`: one `SqliteAuditLedger` behind the audit interface; the
  ledger itself atomically stores a `Pending` event and its intent. There
  is no in-memory constructor on this path.
- `CompositionBuilder` → `WebToolsComposition::new`: every production
  dependency (clock, secrets, durable ledger, durable L2/L3 cache, durable
  artifact store, DNS resolver, notifier, egress verifier, proxy/netns proof,
  effective `WebGrant`, cell digest, Exa region, loopback Firecrawl endpoint)
  is mandatory. A missing or inconsistent field fails closed; hard caps are
  the only values with defaults.
- `GrantBoundProxy::from_grant`: the production caller of
  `OriginAllowlist::from_grant`. The effective run's `WebGrant` becomes the
  CONNECT proxy's exact origin allowlist, so redirects cannot widen egress.
  Each composition owns one execution identity and grant-bound proxy; create a
  separate composition rather than substituting grants or sharing proxies.

Other available building blocks:

- `SqliteAuditLedger`: one SQLite database for the hash-chained audit log and
  its pending-intent ledger. A `Pending` event plus its intent, and a final
  event plus its intent removal, commit in the same transaction. On reopen,
  `recover` closes each open intent as a final `E_INTERRUPTED` denial before any
  new dispatch; the recovery flag lives inside the ledger. In-memory handles
  exist for tests only. Append-only triggers refuse UPDATE/DELETE on audit rows.
  `verify_chain` detects edited or reordered rows; a truncated tail is only
  detectable against an external anchor — store `head_hash` outside this
  database and check it with `verify_chain_against` (same limitation as the
  canonical `sheeps-server` audit chain).
- `EgressProxy` and `ProxyEgressVerifier`: a loopback CONNECT proxy bound to an
  `OriginAllowlist` from the request's `WebGrant`. It resolves each host once,
  refuses non-public answers and any origin outside the grant (so provider
  redirects cannot escape), and dials only the validated IPs. The verifier
  checks the live cell identity. Firecrawl Local must be pointed at this proxy
  by the cell; that wiring is still composition work.
- `secrets`: Exa and Firecrawl credentials from one env var or one `0600` file,
  never logged or serialized; `FIRECRAWL_CLOUD` must be exactly `off`.

Still open for production: the isolated web cell and its netns (operator-asserted,
not provable in-process), persisted budget/quota records, and multi-process
accounting. The in-memory run ledgers are not a claim of durable multi-process
accounting.
