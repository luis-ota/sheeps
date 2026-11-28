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
- `web.*` URLs, crawl include/exclude patterns, query strings, and paths are
  egress too. They pass the same secret/PII DLP before approval, pending
  intent, or dispatch.
- Exa uses fixed US/EU provider origins, reached only through the cell's egress
  proxy; that proxy's allowlist names the regional origin when the run has
  search tools. Redirect following is disabled so a key is never forwarded to
  another host.
- Firecrawl Local accepts only a loopback operator endpoint and a private local
  token. Any `source: "firecrawl-cloud"` response fails with
  `E_CLOUD_FALLBACK`. The crate does not route the engine's own public traffic;
  see "Still open".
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

**Production construction is disabled.** No proof of Firecrawl worker
isolation exists, so the egress boundary is not established. Budget and quota
accounting is wired: the gateway uses the canonical Store adapter, injected by
the composition, and no in-memory ledger remains. The gateway itself is
`pub(crate)`; it is not a production security boundary on its own.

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
- `GrantBoundProxy`: built from the run's `OriginAllowlist`, which is the
  effective `WebGrant`'s exact origins plus the regional Exa origin when the run
  has search tools. Redirects cannot widen egress. Each composition owns one
  execution identity and grant-bound proxy; create a separate composition
  rather than substituting grants or sharing proxies.
- `CompositionBuilder::accounting` takes an `Arc<dyn AccountingStore>`, the
  neutral contract in `sheeps-core`. Production passes
  `sheeps-store::accounting::StoreAccounting`, which runs on the existing
  `Arc<Mutex<Store>>` owner and `BEGIN IMMEDIATE` transactions. Schema absence
  returns `SchemaUnavailable` and never creates tables. Migration
  `0013_web_accounting.sql` is registered after 0012 and applied by
  `Store::open`.
- Accounting on every paid path: `search.query`/`search.deep` persist a
  coordinator operation ID by reserving run and bot/day budget before any
  provider request, then debit query, deep, per-minute and store-wide provider
  counters atomically. A refused debit releases its reservation before dispatch.
  A refusal releases only when every attempt of its call was a documented
  no-charge refusal (400, 401, 402, 403, 429). Timeouts, 5xx, transport errors,
  unreadable successes and undocumented statuses keep the reserved estimate,
  and so does a later refusal in the same call.
  Settlement records the actual cost on the reservation's original UTC day.
  `web.*` debits per-minute requests, pages and crawl jobs through the same
  contract.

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
  `OriginAllowlist`. It resolves each host once, refuses non-public answers and
  any origin outside the allowlist (so provider redirects cannot escape), and
  dials only the validated IPs. The verifier runs on every `web.*` dispatch. It
  checks that the proof's netns name resolves to this process's own network
  namespace (device and inode of `/proc/self/ns/net`), then checks the live
  proxy's cell, allowlist, and execution identity.
- `secrets`: Exa and Firecrawl credentials from one env var or one `0600` file,
  never logged or serialized; `FIRECRAWL_CLOUD` must be exactly `off`.

Still open for production:

- Firecrawl Local's own outbound traffic. The client reaches only the loopback
  engine. The operator must confine the engine's public egress to the proxy
  (netns and engine proxy configuration). This crate cannot verify the engine's
  configuration from inside the process.
- The web cell itself. The verifier proves the calling process is in the named
  netns, but who created that netns and what it contains is still an operator
  guarantee.
- Production composition itself. The accounting adapter is wired and tested,
  but enabling composition still requires the Firecrawl worker proof above.
  Each accounting operation uses a fresh ID, so a repeated ID is refused rather
  than replayed. No protection against hostile processes running as the same OS
  user is claimed.
