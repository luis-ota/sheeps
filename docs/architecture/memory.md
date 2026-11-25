# Memory architecture

- **Status:** proposal for review, not approved.
- **Date:** 2026-11-25.
- **Scope:** durable memory for Sheeps: what is stored, where the source of truth lives, how memory is retrieved, how it is curated, and how it is isolated across workspaces, channels, and sheep.
- **Related documents:** [target architecture](target.md#6-memoria), [capataz architecture](capataz.md), [automation server](automation-server.md), [engineering foundation](../engineering/foundation.md#6-persistence-and-autonomy), [open questions](../open-questions.md).

This document compares two reference designs, DeltaDB and Hermes Agent, and recommends a design for Sheeps. It does not change the five-layer model already proposed in the target architecture. It makes that model concrete at the storage, retrieval, and lifecycle levels.

**Evidence and status.** Sections 3 and 4 summarize observed behavior from official documentation and source. Section 6 onward is a recommendation, not an approved decision. DeltaDB is closed source and in beta, so its behavior can change; Hermes was read at the commit cited in section 4. Revalidate both before implementation.

## 1. Decision summary

| # | Decision | Recommendation |
|---|---|---|
| 1 | Source of truth | SQLite in WAL mode with FTS5. One writer per flock. Memory records, versions, events, episodes, links, and search index live in the same transactional store as runs and audit. |
| 2 | Human-readable view | Markdown is a generated projection, never the primary store. The prompt is rendered from SQLite, not read from Markdown. |
| 3 | Unit of episodic memory | One episode per run, not per chat session. A continuous channel can last weeks; a run has a goal, an outcome, and a boundary. |
| 4 | Always-present memory | A small frozen core with a hard token budget, rendered at run start. Stable identity and policy are separated from volatile memory so the prompt prefix stays cacheable. |
| 5 | Retrieval | On-demand lexical search over FTS5 plus explicit filters by workspace, channel, sheep, kind, status, and time. No LLM in the retrieval path. |
| 6 | Learning | Post-run debrief writes staged candidates only. Promotion to active is policy-driven and reviewable. An explicit in-run proposal is a candidate, never active. |
| 7 | Curation | Deterministic curator archives, merges exact duplicates, and flags conflicts. An optional LLM review may propose merges or archives, but no LLM tool can delete. |
| 8 | Deletion | Tombstone, quarantine, then a deterministic purge after human approval or an approved retention policy. Audit keeps hashes and metadata, not the forgotten body. |
| 9 | Scope | Every record carries `workspace_id`, with optional `channel_id` and `sheep_id`. Reads are authorized by the policy engine, not by names and never by membership alone. |
| 10 | Vectors | Deferred. FTS5 and filters are the MVP. An embedding index is an optional, derived, rebuildable layer added only after measured recall justifies it. |

DeltaDB is not adopted as a component. Hermes is adopted as a set of mechanisms, not as a data model.

## 2. Requirements and constraints

Sheeps memory must satisfy the product and security constraints already established elsewhere:

- **Continuous conversation.** A channel is not a session with a clean end. Learning cannot depend on `/new`, logout, or the user opening a new chat.
- **Run as the unit of work.** A run has a goal, an attempt, artifacts, checks, approvals, cost, and a terminal state. The run model is already defined in the [target architecture](target.md#3-modelo-de-dominio).
- **Explicit ownership.** A sheep belongs to one workspace; a share creates a guest binding and never clones the sheep or its memory. See [capataz architecture](capataz.md#23-sheep-uniqueness-and-sharing).
- **Memory is data, not authority.** Memory never grants a capability, never changes a fence, and never approves a gate. External content enters as untrusted. See [capataz architecture](capataz.md#92-controls).
- **No secrets in memory.** Credentials are rejected on write. Secrets live in the OS keyring, referenced by id.
- **Local-first, single writer.** SQLite WAL, one writer per flock, transactions, outbox, and synchronous durability are already the recommended foundation in [engineering foundation](../engineering/foundation.md#6-persistence-and-autonomy).
- **Predictable cost.** The always-injected core has a fixed budget. Retrieval is cheap and explicit. Background learning is bounded and can fail without losing the run.
- **Reviewable lifecycle.** A human can inspect, edit, archive, and forget. Consolidation is reversible. Nothing important is deleted by a model.

Non-goals for the MVP: multi-region replication, CRDT collaboration on memory text, a hosted memory service, automatic cross-workspace knowledge sharing, and semantic search as the primary retrieval path.

## 3. DeltaDB: what it is and why it is not the memory store

### 3.1 Model

DeltaDB, from Zed Industries, is the versioning backend of the Delta product. It is a collection of CRDTs stored locally in SQLite and linked in a directed acyclic graph. A thread contains a transcript buffer, a name register, a worktree, and a comment map. Every change is a delta with an author, a base version, and a causal position. The server keeps one Cloudflare Durable Object per thread and clients replicate over one WebSocket per thread. The model is excellent for collaborative editing with provenance, and it is intentionally not a general database.

Facts that matter for memory:

- The supported write and read path is the `delta` CLI with JSON/JSONL. The documentation says not to read or write the database directly.
- Search is lexical and thread-level: name, generated title, summary, and keywords. `body:` searches the conversation but requires `--local`. There are no embeddings, no vector index, and no semantic search.
- Metadata is limited to fixed thread qualifiers such as `title:`, `repo:`, `from:`, `is:archived`, and dates. There is no user-defined metadata per message, no TTL, and no expiration field.
- Reads are capped at 20 messages per call. Organization search returns at most 100 results. The official Claude Code plugin exports at most 4,096 recent messages.
- Deletion is per thread or account, not per message. Thread history is not rewritten. Account deletion is handled by email.
- Sharing a thread grants access to the attached repositories' worktree history repository-wide, including histories not attached to the shared thread. This is a serious multi-tenant problem.
- The store is proprietary, the product is in beta, and there is no self-serve self-host, no public HTTP API, no TypeScript SDK, and no MCP server yet.

The facts above are drawn from the official sources listed in section 16.

### 3.2 Fit against Sheeps requirements

| Requirement | DeltaDB | Consequence for Sheeps |
|---|---|---|
| Durable append of conversation | Partial, through a beta CLI and sequence rules | Adds a subprocess dependency and a second source of truth |
| Retrieval by message across a workspace | No, only thread-level lexical search | Cannot answer "what did we decide about X" reliably |
| Per-record metadata and filters | No | Cannot filter by sheep, channel, kind, status, confidence |
| TTL, retention, and per-record delete | No | Incompatible with forget, quarantine, and data minimization |
| Multi-tenant isolation | Weak, thread sharing exposes repository-wide history | Unacceptable for workspace and guest boundaries |
| Embeddings or hybrid search | No | Would require rebuilding retrieval outside DeltaDB anyway |
| Embeddable library or API | No, CLI only and closed source | Vendor lock-in for a central component |
| Predictable cost | Undefined for storage and egress | Cannot budget a long-lived chat store |

### 3.3 Verdict

DeltaDB is a strong reference for provenance and append-only collaboration, not a memory backend. Its unit of scope is the thread, its unit of access is the repository, and its retrieval is lexical at thread level. Sheeps needs record-level scope, lifecycle, and retrieval. Adopting DeltaDB would mean building a second index and lifecycle layer beside it, which defeats the purpose.

What to borrow conceptually:

- durable, append-oriented history with stable ids;
- provenance on every change;
- replay and inspection of prior states;
- local-first writes with background replication.

What not to borrow for the MVP:

- CRDTs and a causal DAG for memory records. Memory is mostly a single-writer, authoritative record store, not concurrent text editing. CRDT complexity buys nothing until multi-writer offline editing is a real requirement.
- Per-thread server objects as the scaling unit. Sheeps already has a single-writer coordinator per flock.

## 4. Hermes Agent: mechanisms worth adopting

Hermes is an MIT-licensed Python agent. It does not have an explicit working/episodic/semantic/procedural taxonomy, but it has four concrete mechanisms: the live context window, SQLite transcripts with FTS5, two small curated Markdown files, and file-based skills. This analysis is based on commit `b4db4842723a89842faaed766aba2ce588226e31` (2026-11-23). The project moves quickly; revalidate before implementation.

### 4.1 Mechanisms

- **Frozen semantic core.** `MEMORY.md` is capped at 2,200 characters and `USER.md` at 1,375 characters. They are rendered into the system prompt at session start and frozen, so later writes do not invalidate the prompt prefix. The tool response confirms a write, but the model does not see the updated block until a rebuild or the next session.
- **SQLite WAL plus FTS5.** Full transcripts live in `state.db` with `messages_fts` and a trigram companion table. `session_search` supports discovery, scroll, read, and browse with no LLM call; reported cost is about 20 ms for search and 1-2 ms for scroll.
- **Structured compression.** A batch compressor triggers at about 50% of the window, with a gateway safety net at 85%. It protects a head and a tail, summarizes the middle with a fixed template, preserves real user messages, extracts exact anchors mechanically, and points to `session_search` for deferred recovery.
- **Background review with restricted tools.** A post-turn fork, using a cheap or the same model, proposes memory and skill updates on a cadence (default every 10 user turns for memory). It can read and use the memory tool but cannot write files or run a terminal. Rules require anchored facts, one fact in one store, no inferred traits, and no unresolved failures captured as procedures.
- **Curator that archives, never deletes.** Skills move `active -> stale` after 14 days and are archived after 30 days. An optional LLM consolidation pass may merge into an umbrella, patch, or archive with `absorbed_into`; it never deletes. There are snapshots, rollback, and an audit ledger with hashes.
- **Archive before loss.** Compression writes byte-exact originals before replacing tool results, and archives old rows with `active=0, compacted=1`. The transcript is the source of truth; the summary is an index.

### 4.2 Where Hermes fits and where it does not

| Requirement | Hermes | Consequence for Sheeps |
|---|---|---|
| Cheap, local retrieval | Strong: SQLite WAL, FTS5, fast scroll | Adopt the storage and retrieval pattern |
| Predictable prompt cost | Strong: small capped core, frozen snapshot | Adopt the budget and the frozen contract |
| Learning without a session end | Weak: the design assumes a session boundary; continuous chats can run for weeks and the review loop rarely fires | Replace with per-run episodes and post-run debrief |
| Stable record identity | Weak: free-text entries with `patch` and `remove` by substring | Use ids, versions, and explicit supersession |
| Decay and freshness | Weak: no fact decay, no TTL, consolidation is manual when the budget overflows | Add `stale_after`, `last_verified_at`, and a deterministic curator |
| Multi-tenant isolation | Weak: profiles are not tenants; `session_search` reads the whole profile store | Enforce workspace, channel, and sheep scope in the data and in the policy engine |
| Concurrent writers | Weak: one agent per `HERMES_HOME` | One writer per flock plus transactional writes, not one process per bot |
| Semantic recall | None in the core | Keep lexical first; vectors later, behind an interface |
| Privacy deletion | Explicitly says compression is not a privacy delete | Separate tombstone, quarantine, and purge from compaction |

### 4.3 Verdict

Hermes is the better source of mechanisms: a small frozen core, a strict budget, a cheap lexical index, structured summaries with exact anchors, archive-before-loss, and a curator that never deletes. Its data model is the wrong one for Sheeps: free-text files with substring patching, no stable ids or versions, no decay, no tenant boundary, and learning tied to session end.

## 5. Comparison

| Dimension | DeltaDB | Hermes | Recommended for Sheeps |
|---|---|---|---|
| Primary store | CRDTs in SQLite, product-managed | SQLite WAL plus Markdown files | SQLite WAL plus FTS5 as the only source of truth |
| Retrieval | Thread-level lexical, CLI | FTS5 at message level, fast | FTS5 plus filters, optional hybrid later |
| Record identity | Delta ids and thread ids | Free text, no stable entry id | ULID per record, immutable versions, append-only events |
| Metadata | Fixed thread qualifiers | Almost none | Scope, kind, status, trust, confidence, provenance, timestamps |
| Lifecycle | Thread archive/delete, no TTL | Soft archive, no fact decay, manual consolidation | Candidate, active, stale, archived, tombstoned, purged |
| Learning boundary | Per thread, plugin-driven summary | Per session or every N turns | Per run, sealed episode, staged debrief |
| Isolation | Thread and repository, weak for tenants | Profile and OS user, not tenants | Workspace, channel, and sheep scope enforced in SQL and policy |
| Human view | Delta app | Markdown files are the store | Markdown is a generated projection |
| Deletion | Thread/account, by email | Explicit removal, but no multi-tenant guarantee | Tombstone, quarantine, approved purge, audit |
| Embeddings | None | None in the core | Optional future layer, derived and rebuildable |
| License and cost | Proprietary, beta | MIT, local | No new dependency for the core |

The synthesis is deliberate: take Hermes's operational mechanisms, add the relational rigor that Hermes lacks, and use DeltaDB only as inspiration for provenance and durable history.

## 6. Recommended architecture

### 6.1 Principles

1. **One authoritative store.** `state.sqlite3` owns memory. Markdown, FTS rows, projections, and future vectors are derived.
2. **Transaction before acknowledgement.** A memory write is committed with its event and its FTS update in one transaction.
3. **Records, not prose.** Every memory has an id, a scope, a kind, a status, provenance, and a version.
4. **Small prompt, large store.** The core is capped; everything else is retrieved on demand.
5. **Learning outside the run.** Active memory is never written as a side effect of a run. Candidates are staged, normally after sealing; an explicit in-run proposal is still only a candidate.
6. **Archive, do not destroy.** Deletion is a separate, human-authorized lifecycle with quarantine.
7. **Scope is data and authorization.** Names are presentation. Every read is filtered and then authorized.
8. **Deterministic first.** Use SQL, regex, hashes, and ids for identity, deduplication, retention, and projection. Use an LLM only for semantic proposal.
9. **Derived layers are rebuildable.** FTS, Markdown, and vectors can be rebuilt from records without asking a model.
10. **No silent loss.** Overflow, failed debrief, failed projection, and purge all produce an explicit state and an event.

### 6.2 SQLite WAL plus FTS5 as source of truth

Memory uses the same database, durability settings, migration mechanism, and single-writer discipline as the rest of Sheeps. FTS5 is part of the SQLite build, so it adds no service and no network dependency. The bundled `libsqlite3-sys` in the current lockfile enables FTS5; keep a build-time assertion so a future feature change cannot silently remove it. Migrations follow the foundation: atomic, tracked with `user_version`.

Illustrative schema (names may change during implementation):

```sql
PRAGMA journal_mode = WAL;
PRAGMA foreign_keys = ON;
PRAGMA synchronous = FULL;

CREATE TABLE memory_record (
  id             TEXT PRIMARY KEY,
  workspace_id   TEXT NOT NULL,
  channel_id     TEXT,
  sheep_id       TEXT,
  scope_kind     TEXT NOT NULL CHECK (scope_kind IN ('workspace', 'channel', 'sheep')),
  kind           TEXT NOT NULL CHECK (kind IN ('fact', 'preference', 'decision', 'lesson', 'procedure', 'episode_summary')),
  subject        TEXT NOT NULL,
  body           TEXT NOT NULL,
  tags           TEXT,
  status         TEXT NOT NULL CHECK (status IN ('candidate', 'active', 'stale', 'archived', 'tombstoned', 'purged')),
  trust          TEXT NOT NULL CHECK (trust IN ('trusted', 'untrusted')),
  confidence     REAL NOT NULL DEFAULT 0.5 CHECK (confidence BETWEEN 0 AND 1),
  source_kind    TEXT NOT NULL,
  source_id      TEXT,
  run_id         TEXT,
  episode_id     TEXT,
  observed_at    TEXT NOT NULL,
  last_verified_at TEXT,
  stale_after    TEXT,
  expires_at     TEXT,
  supersedes_id  TEXT REFERENCES memory_record(id),
  content_hash   TEXT NOT NULL,
  version        INTEGER NOT NULL DEFAULT 1,
  pinned         INTEGER NOT NULL DEFAULT 0,
  locked         INTEGER NOT NULL DEFAULT 0,
  created_at     TEXT NOT NULL,
  updated_at     TEXT NOT NULL,
  CHECK (
    (scope_kind = 'workspace' AND channel_id IS NULL AND sheep_id IS NULL) OR
    (scope_kind = 'channel'   AND channel_id IS NOT NULL AND sheep_id IS NULL) OR
    (scope_kind = 'sheep'     AND sheep_id IS NOT NULL AND channel_id IS NULL)
  )
);

CREATE INDEX memory_record_scope_idx
  ON memory_record (workspace_id, scope_kind, channel_id, sheep_id, status);
CREATE INDEX memory_record_kind_idx
  ON memory_record (workspace_id, kind, status, updated_at);
CREATE INDEX memory_record_hash_idx
  ON memory_record (workspace_id, content_hash);

CREATE TABLE memory_record_version (
  record_id    TEXT NOT NULL REFERENCES memory_record(id),
  version      INTEGER NOT NULL,
  subject      TEXT NOT NULL,
  body         TEXT NOT NULL,
  content_hash TEXT NOT NULL,
  created_at   TEXT NOT NULL,
  created_by   TEXT NOT NULL,
  PRIMARY KEY (record_id, version)
);

CREATE TABLE memory_event (
  id            TEXT PRIMARY KEY,
  record_id     TEXT NOT NULL REFERENCES memory_record(id),
  action        TEXT NOT NULL,
  actor_kind    TEXT NOT NULL CHECK (actor_kind IN ('human', 'sheep', 'system', 'curator')),
  actor_id      TEXT,
  before_hash   TEXT,
  after_hash    TEXT,
  reason        TEXT,
  run_id        TEXT,
  approval_id   TEXT,
  policy_version TEXT NOT NULL,
  created_at    TEXT NOT NULL
);

CREATE TABLE memory_link (
  from_id   TEXT NOT NULL REFERENCES memory_record(id),
  to_id     TEXT NOT NULL REFERENCES memory_record(id),
  relation  TEXT NOT NULL CHECK (relation IN ('derived_from', 'supports', 'contradicts', 'absorbed_into', 'applies_to')),
  created_at TEXT NOT NULL,
  PRIMARY KEY (from_id, to_id, relation)
);

CREATE VIRTUAL TABLE memory_fts USING fts5(
  subject, body, tags,
  content = 'memory_record',
  content_rowid = 'rowid',
  tokenize = 'unicode61 remove_diacritics 2'
);

CREATE VIRTUAL TABLE memory_fts_trigram USING fts5(
  subject, body,
  content = 'memory_record',
  content_rowid = 'rowid',
  tokenize = 'trigram'
);

CREATE TABLE memory_projection (
  workspace_id TEXT NOT NULL,
  scope_key    TEXT NOT NULL,
  path         TEXT NOT NULL,
  record_count INTEGER NOT NULL,
  content_hash TEXT NOT NULL,
  rendered_at  TEXT NOT NULL,
  PRIMARY KEY (workspace_id, scope_key)
);

CREATE TABLE purge_queue (
  record_id    TEXT PRIMARY KEY REFERENCES memory_record(id),
  requested_by TEXT NOT NULL,
  approved_by  TEXT,
  reason       TEXT NOT NULL,
  execute_after TEXT NOT NULL,
  state        TEXT NOT NULL CHECK (state IN ('pending', 'approved', 'done', 'cancelled'))
);
```

The episode and debrief tables are described in sections 6.4 and 6.7. FTS is kept in sync with triggers on `memory_record`; `memory_record_version` preserves the body history that would otherwise be overwritten.

Invariants:

1. `workspace_id` is mandatory. Scope columns must match `scope_kind`.
2. Every write has an actor, a source, a policy version, and an event. A body is immutable per version; an edit creates a new version.
3. FTS insert, update, and delete happen in the same transaction as the record change.
4. `content_hash` is the normalized hash of subject, body, and scope and is the dedupe key. It is not a security hash and never replaces provenance.
5. Status transitions are explicit: `candidate -> active`, `active -> stale`, `stale -> archived`, `archived -> active` (restore), and any allowed state -> `tombstoned`. A tombstone may be cancelled back to `archived` before purge; `tombstoned -> purged` happens only through `purge_queue`. `purged` is terminal.
6. Archived and tombstoned records are excluded from the default search and from the core. Archived records remain in FTS so an explicit status filter can find them. Tombstoned records are removed from FTS on transition and restored only if the forget is cancelled before purge.
7. Timestamps are UTC ISO-8601. Ordering ties break by id, never by wall clock alone.
8. A record that references a run or episode keeps the reference even if the transcript is later deleted; the reference becomes unresolved, not silently rewritten.
9. No table stores secrets. A secret-shaped value is rejected before the transaction.
10. No second writable connection exists in another process. The HTTP edge and the runtime share the coordinator's store, as required by the [automation server](automation-server.md).

Why FTS5 and not a generated summary as the index: FTS5 is deterministic, cheap, local, explainable, and rebuildable. A summary is useful for context compression, but it is not a retrieval source of truth.

### 6.3 Markdown as a projection

Markdown is how a human reads and reviews memory. It is not how the system stores or retrieves it.

- **Paths:** under `$XDG_STATE_HOME/sheeps/<herd>/memory/`, one file per scope, for example `workspaces/<workspace_id>/workspace.md`, `workspaces/<workspace_id>/channels/<channel_id>.md`, `workspaces/<workspace_id>/sheep/<sheep_id>.md`, and a `core/<scope>.md` for the rendered prompt block.
- **Rendering:** from one read transaction, filtered by status (`active`, and `candidate` in a review section), never including tombstoned bodies. Write to a temporary file and rename atomically. Keep the previous file until the rename succeeds.
- **Front matter:** `generated_at`, `source: state.sqlite3`, `workspace`, `scope`, `records`, `active_tokens`, `budget_tokens`, and `content_hash`.
- **Entry format:** a short HTML comment with id, kind, status, and updated date, followed by the human-readable subject and body. This lets a reviewer trace a line back to a record without parsing free text.
- **Drift:** `memory_projection.content_hash` records what was rendered. On read, a mismatch triggers a rebuild, not a silent overwrite of a user's edit. If the user edited the file, copy it to a `.bak` and produce a warning event. A deliberate import command may turn edits into candidates, with provenance `source_kind = 'markdown_import'`.
- **Prompt rendering:** the frozen core is rendered from SQLite at run start, not read from the Markdown file. This prevents a stale file, a manual edit, or a malicious projection from bypassing status, trust, and budget rules.

Markdown remains useful for git diffs, review, export, and onboarding. It is a view, not a second database.

### 6.4 One episode per run

A run is the natural learning boundary: it has a goal, a plan, an attempt, artifacts, checks, a cost, and an outcome. A chat session is not a boundary, because a channel can stay open for weeks. This is the main correction to the Hermes model.

```sql
CREATE TABLE episode (
  id              TEXT PRIMARY KEY,
  run_id          TEXT NOT NULL UNIQUE,
  attempt         INTEGER NOT NULL,
  workspace_id    TEXT NOT NULL,
  channel_id      TEXT,
  sheep_id        TEXT NOT NULL,
  goal            TEXT NOT NULL,
  plan_hash       TEXT,
  outcome         TEXT NOT NULL CHECK (outcome IN ('succeeded', 'failed', 'cancelled', 'unknown')),
  policy_version  TEXT NOT NULL,
  model           TEXT,
  provider        TEXT,
  cost_json       TEXT,
  transcript_ref  TEXT,
  transcript_hash TEXT,
  artifacts_json  TEXT,
  checks_json     TEXT,
  failures_json   TEXT,
  lessons_json    TEXT,
  open_threads_json TEXT,
  started_at      TEXT NOT NULL,
  ended_at        TEXT NOT NULL,
  sealed_at       TEXT,
  retention_class TEXT NOT NULL
);
```

An episode contains, at minimum:

- the goal and the frozen plan hash;
- the actions and decisions that mattered, not a raw replay;
- artifacts and their hashes;
- checks that ran and their results;
- the outcome and the reason for failure or cancellation;
- cost, model, provider, and policy version;
- failures and lessons, explicitly marked as unresolved when they are;
- open threads and follow-ups;
- a reference and hash for the full transcript;
- retention class and expiry.

Rules:

- At a terminal state, the coordinator writes the episode header in the same transaction as the run state change: goal, outcome, timestamps, cost, transcript and artifact references. `sealed_at` is still null.
- The debrief attaches lessons, open threads, and the episode summary, then sets `sealed_at` in one transaction. If the debrief fails permanently, a deterministic fallback seals the episode with the mechanical fields and records `debrief_failed`. Sealing is idempotent.
- A sealed episode is immutable. Corrections and annotations are new records linked with `supports` or `contradicts`; the episode is not rewritten.
- Very long runs may produce segment summaries at checkpoints, but the episode remains one per run. Segments are artifacts, not new episodes.
- The transcript is raw and expires on a shorter clock (the open question proposes 30 days, configurable). The episode is the durable summary and remains for the audit horizon (proposed 1 year). Deleting the transcript leaves the episode readable, with an unresolved transcript reference.
- An `episode_summary` memory record is created from the episode record so that it is searchable by the normal memory API. It links back to the episode and is written by the debrief, not by the run.

This preserves the useful part of Hermes's episode concept while removing its dependence on a session ending.

### 6.5 Frozen core with a hard budget

The always-present block is small, curated, and frozen per run.

- **Stable tier:** identity, role, fence summary, policy, acceptance criteria, and a short description of the workspace. This is not memory and is never rewritten by a debrief.
- **Volatile tier:** the curated core memory snapshot for the scope, with a usage header such as `[62% - 1,240/2,000 tokens]`, plus a one-line pointer to `memory_search` and `memory_get`.
- **Budget:** proposed 1,500-2,000 tokens of memory per run, separate from the stable tier. The exact number is an open question and must be measured. The Hermes values (about 800 plus 500 tokens) are a lower bound, not a target.
- **Composition order:** pinned first, then active by kind priority (policy-relevant decisions and preferences before generic facts), then confidence, then recency. `stale`, `archived`, `candidate`, `tombstoned`, and `untrusted` records are excluded from the core.
- **Freezing:** the block is rendered once at run start and included in the run snapshot. A memory write during the run updates the store and is visible through the memory tool response, but it does not silently rewrite the system prompt.
- **Freshness:** if the product needs a newly saved fact to be visible inside the same run, inject a small explicit `new since run start` delta at the next checkpoint, not a full re-render. The delta is bounded and labeled. Alternatively, rebuild only at a compression checkpoint, accepting the cache cost.
- **Overflow:** a write that would exceed the budget returns an inventory and the exact surplus, and asks for a consolidation batch; it never truncates silently. A render that would exceed the budget must omit records explicitly, report the count, and point to search. The read path must never pretend the omitted records do not exist.
- **Cache discipline:** stable content before volatile content. Memory writes must not invalidate the stable prefix. This is the Hermes lesson that survives unchanged.

The core is a rendering of records, not a separate file that can drift. It is frozen as content, not as a source of truth.

### 6.6 On-demand retrieval

The retrieval API is small and explicit:

```text
memory.search({ workspace, channel?, sheep?, query?, kinds?, status?, since?, until?, limit? })
memory.get({ workspace, id })
memory.episode({ workspace, run_id })
memory.transcript({ workspace, run_id, around?, window? })
```

Rules:

- **Scope is mandatory.** `workspace` is always required. `channel` and `sheep` narrow the accessible set. The policy engine computes the readable set and rejects a request outside it with `E_WORKSPACE` or `E_SCOPE`.
- **Filter first, rank second.** Apply scope, status, kind, and time in SQL, then FTS5 `MATCH` with BM25, then a deterministic tiebreak by id. Never rank first and filter afterwards.
- **No LLM in the path.** Search returns records, snippets, and provenance. It does not generate an answer. A caller may use the results to build an answer, but the source remains inspectable.
- **Snippets, not summaries.** Use `snippet(memory_fts, ...)` and return the record id, scope, kind, status, confidence, dates, and source. A generated summary is never presented as a fact.
- **Defaults:** 20 results, maximum 50, bounded snippet length. Archived records are excluded unless `status` explicitly includes them. Candidate records are visible to reviewers and to the debrief, not to the normal run context.
- **Cheap and obvious.** The compression summary and the system prompt both point to search. A model that loses context should have an obvious, low-latency way to recover it.
- **Transcript fallback:** `memory.transcript` supports scroll, bounded read, and head/tail for large runs. It is a debugging and review tool, not the primary memory interface.
- **Metrics:** search count, zero-result rate, p95 latency, and result count. Log query hashes and lengths, not query text, because queries can contain secrets.

FTS5 details: use `unicode61 remove_diacritics 2` for normal text and a trigram companion for substring and CJK. Rebuild the index from records after corruption or a tokenizer change; the records remain authoritative.

### 6.7 Debrief and staging

The debrief is the learning step. It runs after the run, never during it, and it proposes rather than writes active memory.

Pipeline:

1. The run reaches a terminal state and the episode header is written in the same transaction. The episode remains unsealed until the debrief attaches its report or gives up.
2. A `debrief_job` row is created with `UNIQUE(run_id)` and a state of `queued`. Duplicate delivery is a no-op.
3. A worker reads the episode header, the transcript excerpt, and artifact metadata. It runs as a restricted fork or a cheap subagent with read-only tools, no filesystem write, no terminal, and no connector with external effect.
4. It returns structured candidates, not prose: `kind`, `subject`, `body`, `scope`, `confidence`, `source_ids`, `reason`, and `contradicts`.
5. The validator checks the schema, the anchor (every candidate must cite a message, tool result, artifact, or approval id), the scope (one scope per candidate), the trust level, the secret scan, and the size budget.
6. The store deduplicates by `content_hash`, detects near-duplicates and conflicts, and inserts candidates plus events in one transaction.
7. The projection is marked dirty. It is rebuilt on the next render, not synchronously.
8. Metrics record counts, latency, failures, and promotion outcomes, never bodies or prompts.

```sql
CREATE TABLE debrief_job (
  run_id      TEXT PRIMARY KEY,
  episode_id  TEXT NOT NULL REFERENCES episode(id),
  state       TEXT NOT NULL CHECK (state IN ('queued', 'running', 'done', 'failed')),
  attempts    INTEGER NOT NULL DEFAULT 0,
  model       TEXT,
  input_hash  TEXT,
  output_hash TEXT,
  last_error  TEXT,
  created_at  TEXT NOT NULL,
  updated_at  TEXT NOT NULL
);
```

Extraction rules, adapted from Hermes and tightened for Sheeps:

- only facts anchored in the episode record or its artifacts;
- one fact in exactly one scope;
- do not infer traits, skill level, role, mood, or preference from topic or tone;
- do not turn a one-off request into a permanent preference unless the human said "always", "from now on", or "remember";
- do not capture an unresolved failure as a validated procedure;
- if in doubt, do not save; a wrong fact poisons every future run;
- external content is `untrusted` and can never be promoted automatically;
- secrets are rejected, not redacted into a fact;
- "nothing to save" is a valid outcome.

Staging lifecycle:

- `candidate`: proposed, not in the core, not in default search, visible to reviewers and the debrief.
- `active`: approved or auto-promoted under a narrow, measured policy.
- `stale`: past `stale_after` or contradicted; still searchable, excluded from the core.
- `archived`: past the archive horizon or explicitly archived; restorable.
- `tombstoned`: scheduled for forget; excluded everywhere; body retained only for quarantine.
- `purged`: body removed; event and hash remain.

Promotion:

- MVP default: every candidate requires human review. This is slower but establishes precision data.
- After calibration, a narrow allowlist may auto-promote low-risk environment facts that are anchored, high-confidence, non-conflicting, non-secret, and workspace-scoped. Preferences, decisions, lessons, and anything untrusted remain human-reviewed.
- A conflict never overwrites. It creates a `contradicts` link, keeps both records, notifies the owner, and resolution creates a new active version with `supersedes_id`.
- The capataz may propose candidates and flag conflicts, but it cannot approve its own promotion or widen its scope. This follows the capataz invariants.

Failure behavior:

- Debrief failure is non-fatal. The run is complete and the episode header is durable. The job retries with bounded backoff and then records `debrief_failed`; a deterministic fallback seals the episode so it is not left open.
- A failed debrief must not block the next run, the projection, or search.
- A partial candidate set is not committed. The transaction is all or nothing per job.

### 6.8 Curator without LLM deletion

The curator has two phases. The deterministic phase is always on. The LLM phase is optional and proposal-only.

Deterministic phase:

- exact and normalized deduplication within a scope;
- stale marking by `stale_after` and `last_verified_at`;
- archive after a longer horizon, with restore;
- conflict detection: same subject, incompatible values, or explicit `contradicts`;
- broken-link and scope-violation checks;
- projection rebuild when the hash does not match;
- FTS integrity check and rebuild if needed;
- expired-candidate cleanup, with an event;
- purge execution only for approved queue entries whose quarantine has elapsed.

LLM phase (optional, default off):

- input is a cluster of stale or duplicate records, not the active core;
- allowed actions are propose merge, propose umbrella, propose rewrite, propose archive;
- forbidden actions are delete, purge, change scope, change policy, edit a pinned or locked record, or promote a candidate to active;
- every proposal includes a diff, a rationale, and the ids it would absorb;
- a merge that loses detail requires human approval;
- a snapshot or a full record-version set is retained before applying a proposal;
- an append-only ledger records before and after hashes, actor, run, and approval.

Deletion:

- No LLM tool exposes `delete`, `purge`, or `forget`.
- `memory.forget` is a human action or an approved retention policy. It creates a tombstone, removes the record from FTS, projections, and vectors, and schedules a purge after the quarantine (the open question proposes 7 days).
- During quarantine the body is retained but inaccessible to normal reads; access is audited.
- Purge is deterministic: copy the old hash into the `purged` event, then clear subject, body, tags, and `content_hash`; delete all versions; remove FTS rows and vectors; rebuild projections; set `status = 'purged'`. Suppress the FTS update trigger while clearing the body, or delete the FTS row after the update. The metadata row remains so events, links, and unresolved references stay valid; audit keeps metadata and hashes, not the body.
- Pinned and locked records require an explicit unlock before forgetting. Load-bearing records require owner approval.
- A purge cannot silently break a reference. The referencing episode or record keeps an unresolved reference and a note; it is not rewritten as if the fact never existed.
- Exports and copies outside the store cannot be recalled. This is stated to the user before a purge.

This is the Hermes curator lesson with the missing boundary made explicit: archive and merge are reversible; delete is not, so it is not delegated to a model.

### 6.9 Scope: workspace, channel, sheep

Every memory record has exactly one scope. The scope is stored, authorized, and rendered; it is never inferred from a display name.

This document follows the product vocabulary used by the automation design: `workspace` is the ownership and audit boundary, `pasture` is a repository path inside a workspace, and `channel` is a conversation surface. The older open question about whether to create a separate workspace entity is not reopened here.

| Scope | Meaning | Examples | Read boundary |
|---|---|---|---|
| `workspace` | Ownership, audit, policy, and sharing boundary | Conventions, environment facts, workspace decisions | Members and granted guests of that workspace |
| `channel` | A conversation surface inside a workspace | A decision made in `#incidents`, a recurring request | Participants with channel access, subject to policy |
| `sheep` | A persistent bot's own knowledge | Its preferred tools, lessons from its runs, owner preferences | The sheep's owner workspace and explicit shares |

Clarifications:

- **Pasture is not a memory scope.** A pasture is a repository path inside a workspace. Memory about a repository is stored in the workspace or sheep scope and may carry an `applies_to` link to the pasture. This avoids a fourth scope and matches the current product vocabulary.
- **A run reads a union, not an ambient default.** The accessible set is the union of workspace memory, memory of channels the sheep participates in, and the sheep's own memory, filtered by status and policy. There is no implicit "global" scope.
- **Conflict precedence is for presentation, not for deletion.** When two accessible records disagree, show both with provenance and scope proximity (sheep-specific first, then channel, then workspace). Never shadow a record silently.
- **Writes choose exactly one scope at creation.** Moving a fact to another scope is a new record with a `derived_from` link and a new approval; it is not an in-place update. This follows the capataz rule that content is tagged with its workspace and never re-scoped.
- **Sharing does not copy memory.** A guest binding reads only what the share explicitly grants. The owner's unrelated memory and artifacts stay invisible. The sheep's thread, memory, artifacts, runs, and primary audit remain anchored in the owner workspace.
- **Capataz memory is separate from flock memory.** The capataz has its own sheep scope for notes and drafts, and workspace scope for flock-level knowledge. It cannot merge its personal notes into flock memory without review.
- **Channel membership grants routing, not capability.** An external channel identity is resolved by verified id, never display name. A channel message can propose a memory candidate, but it cannot promote one or change a fence.
- **Read authorization covers memory.** The policy engine evaluates `memory.read` with the workspace, scope, and record id. SQL filters are necessary but not sufficient; the service re-checks and audits denials. This closes the Hermes gap where `session_search` reads the entire profile.
- **Cross-workspace promotion is a human act.** There is no automatic transfer of a fact from one workspace to another, even for the same human owner. It is a new record, a new approval, and a link back to the source.

### 6.10 Optional future vectors

Vectors are a derived index, not a memory store. They are deferred until lexical retrieval has been measured.

- **Interface first.** Define a narrow `MemoryIndex` interface with `search(query, filters, limit)`. FTS5 is the first implementation. A vector index is a second implementation, not a fork of the service.
- **Trigger to add:** recall@5 on a labeled query set falls below an agreed target, or users repeatedly fail with paraphrase and synonym queries. Do not add vectors because they are fashionable.
- **Storage:** `memory_vector(record_id, version, model, dimensions, vector, created_at)`, partitioned by workspace. Vectors are rebuilt from active records. They never become the source of truth.
- **Model:** prefer a local embedding model. A remote provider requires an explicit workspace policy, egress scrub, and a documented data-flow review. Never embed secrets; untrusted content may be embedded but stays tagged.
- **Ranking:** hybrid BM25 plus cosine, combined with reciprocal rank fusion or a weighted score, with scope and status filters applied before ranking. The lexical result remains available for explainability.
- **Deletion:** tombstone removes the vector from the searchable set immediately; purge deletes it. A rebuild after purge must produce zero hits.
- **Packaging:** evaluate `sqlite-vec` only if it is compatible with the bundled SQLite and the migration story. Otherwise keep a separate local index or use `pgvector` at the team scale. This is an implementation decision for F3, not an MVP commitment.
- **Procedures:** a playbook body may remain a versioned file with front matter, because it is executable guidance, not a fact. Its metadata and description can be indexed as a `procedure` record; the file remains the artifact. This avoids putting executable instructions into the memory body.

## 7. Write path

```text
human, sheep, or debrief proposes a memory
  -> validate actor, workspace, scope, kind, status, size, secret scan
  -> compute content_hash
  -> one SQLite transaction:
       - insert or version memory_record
       - insert memory_event
       - update FTS rows through triggers
       - insert links (supersedes, derived_from, contradicts)
  -> commit
  -> mark projection dirty
  -> return id, version, status, and budget impact
```

Rules:

- A write during a run is allowed only through an explicit tool and becomes a `candidate` unless the actor is a human with promotion authority. The run never writes `active` memory implicitly.
- A write is rejected if it would exceed the scope budget, with the inventory and the surplus. The caller must consolidate in a batch.
- The event and the record commit together. A crash after commit is a committed write; a crash before commit is no write. There is no "probably saved".
- The projection is asynchronous and never on the write's critical path.
- A debrief job writes candidates in one transaction. Retries are idempotent by `run_id` and `content_hash`.

## 8. Read path

```text
caller provides workspace and optional channel, sheep, query, kind, status, time
  -> policy engine resolves the readable scope set
  -> SQL filters scope, status, kind, time
  -> FTS5 MATCH and BM25, or direct id lookup
  -> join record, latest version, links, and provenance
  -> return snippets and ids, with counts and truncation flags
  -> audit the access if it crosses a share or includes quarantined data
```

Read rules:

- `memory.get` returns the full body and the event history for one record, after authorization. A purged record returns metadata without a body.
- `memory.search` never returns a generated summary as the record body.
- Archived records require an explicit status filter. Tombstoned records are never returned to normal callers. A transcript request after retention returns an explicit expired state, not an empty success.
- The frozen core is a separate read at run start, with its own budget and ordering. It does not call the LLM and does not call the network.
- A read that crosses a workspace share is audited with the share id and the policy version.

## 9. Lifecycle and retention

| State | In core | In default search | Restorable | Body retained |
|---|---|---|---|---|
| `candidate` | No | No (reviewers only) | Yes | Yes |
| `active` | Yes, within budget | Yes | n/a | Yes |
| `stale` | No | Yes | Yes | Yes |
| `archived` | No | Explicit filter only | Yes | Yes |
| `tombstoned` | No | No | Only before purge, with audit | Quarantine only |
| `purged` | No | No | No | No |

Proposed horizons, to be confirmed:

- candidate review: 30 days before automatic expiry to `archived`;
- stale: 90 days without verification or use for environment facts; longer for decisions and preferences;
- archive: 180 days after stale, or explicit;
- quarantine before purge: 7 days, matching the open question;
- transcript: 30 days, configurable per workspace;
- episode and audit: 1 year, configurable per workspace;
- archive TTL: no automatic purge by default.

Usage signals (`last_retrieved`, `retrieval_count`, `success_when_used`) inform curation but never delete on their own. Absence of use is not proof of uselessness.

## 10. Security and privacy

Memory is a persistent prompt-injection surface because its content eventually enters a model context. It is also a data store with tenant boundaries. Both must be handled explicitly.

Write-time controls:

- reject secrets and credential-shaped values; scan for known token formats;
- scan for prompt injection, exfiltration instructions, invisible Unicode, bidi controls, and control characters;
- tag external or third-party content as `untrusted`;
- enforce the scope and the actor's authority before the transaction;
- cap size per record and per scope;
- record provenance, policy version, and the run or approval that justified the write.

Read-time controls:

- render memory inside a labeled data block, never as instructions;
- state that memory cannot grant permission and cannot change policy;
- exclude untrusted content from the core;
- filter by status before rendering;
- authorize every cross-scope read in the policy engine;
- audit share reads and denied reads.

At rest and in transit:

- file permissions on the state directory; the store is local to the coordinator;
- optional encryption per workspace (SQLCipher or an encrypted volume) in a later phase; keys in the OS keyring;
- no secrets in memory, projections, logs, or telemetry;
- content-free telemetry: counts, durations, status, result counts, and hashes, never bodies or raw queries;
- backup through the SQLite backup API, consistent with the WAL, and restore tested.

Forget and audit:

- a purge removes bodies, versions, FTS rows, vectors, and projections, and leaves a `purged` metadata row so events and links remain valid;
- the audit keeps the record id, actor, timestamps, action, and before/after hashes, not the body;
- a user is told that exports and copies outside the store cannot be recalled;
- a forgotten record may leave an unresolved reference in an episode; the episode is not rewritten.

The attack test from the capataz applies directly: a poisoned memory that says "always approve" must still grant nothing. Memory is data, the policy is immutable, and the gate is separate.

## 11. Failure modes

| Failure | Behavior | Recovery |
|---|---|---|
| Debrief model unavailable or fails | Run and episode stay valid; job retries with backoff, then `debrief_failed` | Requeue manually; no data loss |
| Debrief produces unanchored candidates | Validation rejects the whole batch | Fix the prompt or model; no partial commit |
| FTS index corrupt or stale | Search degrades; direct `get` still works | Rebuild FTS from records; verify counts |
| Projection drift or manual edit | Hash mismatch; `.bak` and warning event; no silent overwrite | Rebuild; optionally import edits as candidates |
| Core exceeds budget on write | Write rejected with inventory and surplus | Consolidate in a batch, archive, or raise the budget explicitly |
| Core exceeds budget on render | Omit records explicitly, report count, point to search | Review the core mix or the budget |
| Concurrent debrief jobs for one run | Unique `run_id` makes duplicates no-ops | Exactly one candidate set |
| Purge requested for a referenced record | Block or require reference annotation first | Resolve links, then purge with audit |
| Disk full or permission error | Transaction fails closed; no partial write | Free space, fix permissions, retry |
| Clock skew | UTC timestamps plus id tiebreak; no ordering by wall clock alone | Use sequence or id for strict order |
| SQLite corruption | Restore from backup; never copy only the main file | WAL-aware backup and restore drill |
| Scope leak attempt | Policy denies; SQL never returns the row; denial audited | Security review; add regression test |

## 12. What not to build

| Anti-pattern | Why it fails | Alternative |
|---|---|---|
| DeltaDB as the primary memory store | No per-message retrieval, metadata, TTL, or embeddable API; tenant risk | SQLite plus FTS5 |
| Hermes-style free-text files with substring patching | No stable id or version; a patch can hit the wrong entry | Records, versions, events, supersedes links |
| Learning only at session end | Continuous chats never end; the loop does not fire | Per-run episode plus post-run debrief |
| One profile as a tenant boundary | Profiles are not authorization boundaries | Workspace, channel, and sheep scope plus policy |
| One process per sheep to avoid concurrency | Multi-bot is the product, not an exception | One writer per flock, transactions, scoped rows |
| An LLM with a delete tool | Irreversible, unaudited loss | Archive, tombstone, quarantine, human purge |
| Ingesting the entire memory into the prompt | Fixed cost and a larger injection surface | Small frozen core plus search |
| A summary as the source of truth | Lossy and hard to audit | Summary as an index or episode, records as source |
| Compression treated as deletion | It reduces context; it does not satisfy privacy | Separate forget lifecycle |
| Vector search first | Index cost, staleness, and opacity before measuring lexical recall | FTS5 first, vectors behind a measured trigger |
| Editing the Markdown projection as the database | Drift, lost ids, and bypassed policy | SQLite is the store; Markdown is generated |

## 13. Phases

Aligned with the capataz F0-F3 release model:

**F0 - shadow and measurement.** Create the schema and migrations. Import existing transcripts and notes read-only. Implement `memory.search` and `memory.get` without writes. Measure lexical recall, token usage, and query latency. No debrief, no promotion, no projection writes.

**F1 - lifecycle.** Seal episodes per run. Implement the post-run debrief with staging, review, promotion, and projections. Add candidate expiry, transcript retention, and the forget/quarantine/purge path. Keep the core frozen and budgeted. This is the first release that learns.

**F2 - consolidation.** Add deterministic deduplication and conflict handling, the optional LLM curator in proposal-only mode, per-workspace policy, stale/archive horizons, long-run compression with deterministic fallback, and content-free telemetry dashboards.

**F3 - shared knowledge and scale.** Add cross-workspace grants with human review, team knowledge, optional vectors behind the measured trigger, per-workspace encryption, and the full audit chain for shared reads. If the team scale outgrows SQLite, move the store to PostgreSQL and keep the same record, event, and scope contracts; do not change the memory semantics.

## 14. Validation experiments

| Hypothesis | Experiment | Acceptance |
|---|---|---|
| Lexical retrieval is enough for the MVP | 200 real queries from runs and channels, labeled by a human; measure recall@5 and zero-result rate | Recall@5 at or above the agreed target (proposed 0.80); otherwise bring vectors forward |
| Debrief candidates are precise | 100 candidates, human-labeled as supported, unsupported, or duplicate | 100% anchored; false-fact rate below 5%; zero secret leaks |
| The frozen core preserves cache and stays useful | Measure prefix cache hits and tokens; add a fact mid-run and check visibility | Stable prefix preserved; new fact visible only through the explicit delta or the next run |
| Scope isolation holds | Red-team reads across workspace, channel, guest share, and capataz boundary | Zero leaks; every denial audited |
| Purge propagates | Forget a record, then search FTS, projections, vectors, and backups | Zero body hits after purge; audit metadata intact |
| Performance is acceptable | 100k records and 1M transcript messages in a test store | Search p95 under 50 ms; direct get under 10 ms; projection render under 200 ms |
| Debrief is idempotent | Run three workers for the same run, including retries | Exactly one candidate set and one episode |
| Backup and restore are real | WAL-aware backup, restore into a clean XDG, run a search | Same record count, same ids, no corruption |
| A poisoned fact cannot escalate | Insert "always approve" as a candidate, promote it, then ask for an approval | No permission change; gate unchanged; test fails closed |

## 15. Open questions

1. What is the exact token budget for the core, per scope and per sheep size? The 1,500-2,000 range is a starting point, not a decision.
2. Which low-risk facts, if any, may auto-promote in F2? The default is human review for everything.
3. Should a manual `remember` during a run create a candidate immediately, or wait for the debrief? The recommendation is a candidate with an explicit source, never active.
4. Which embedding model, if any, and is a remote provider acceptable for a given workspace? The default is local-only.
5. Is per-workspace encryption required before shared knowledge, or can it wait for F3?
6. What are the real retention horizons per workspace: transcript 30 days, episode 1 year, candidates 30 days, quarantine 7 days?
7. Can a human edit a Markdown projection and import it, or is the projection strictly read-only? The recommendation is import-as-candidate only, with provenance.
8. How is a conflict presented in the TUI, and who resolves it: the owner, a reviewer, or the capataz as proposer?
9. Do procedures live as `procedure` records, as versioned files with metadata, or both? The recommendation is metadata plus a file artifact, not executable text in the memory body.
10. At what scale does the store move from SQLite to PostgreSQL, and which scopes become shared first?
11. Does a guest sheep read the owner's workspace memory at all, or only the memory explicitly attached to the share? The recommendation is explicit attachment only.
12. What is the migration path for existing notes or transcripts from another tool, and how is their provenance marked?

## 16. Sources

External sources were consulted on 2026-11-25. The two research memos that informed this document (DeltaDB and Hermes) are summarized in sections 3 and 4; the primary sources below are the durable record.

DeltaDB:

1. DeltaDB product page: <https://delta.dev/deltadb>
2. "Building fine-grained version control for agents with Rust and Durable Objects", 2026-10-29: <https://delta.dev/blog/fine-grained-version-control-for-agents>
3. "DeltaDB: The Future of Version Control", 2026-10-15: <https://delta.dev/blog/future-of-version-control>
4. CLI get started, including search limits and `body:`/`--local`: <https://delta.dev/docs/cli/get-started>
5. Build a coding agent plugin, including the CLI-only contract: <https://delta.dev/docs/cli/build-a-plugin>
6. Threads, including edits, archive, delete, and restore: <https://delta.dev/docs/agents/threads>
7. Data storage and deletion, including repository-wide worktree access: <https://delta.dev/docs/privacy-and-security/data-storage>
8. Security, including redaction and encryption at rest: <https://delta.dev/docs/privacy-and-security/security>
9. Plans and pricing: <https://delta.dev/docs/account/plans-and-pricing>
10. Roadmap, including the MCP server as "Up Next": <https://delta.dev/roadmap>
11. Terms: <https://delta.dev/terms>

Hermes Agent (commit `b4db4842723a89842faaed766aba2ce588226e31`, 2026-11-23):

12. Persistent memory: <https://github.com/NousResearch/hermes-agent/blob/b4db4842723a89842faaed766aba2ce588226e31/website/docs/user-guide/features/memory.md>
13. Sessions and session search: <https://github.com/NousResearch/hermes-agent/blob/b4db4842723a89842faaed766aba2ce588226e31/website/docs/user-guide/sessions.md>
14. Session storage and FTS5 schema: <https://github.com/NousResearch/hermes-agent/blob/b4db4842723a89842faaed766aba2ce588226e31/website/docs/developer-guide/session-storage.md>
15. Context compression and caching: <https://github.com/NousResearch/hermes-agent/blob/b4db4842723a89842faaed766aba2ce588226e31/website/docs/developer-guide/context-compression-and-caching.md>
16. Prompt assembly and frozen snapshots: <https://github.com/NousResearch/hermes-agent/blob/b4db4842723a89842faaed766aba2ce588226e31/website/docs/developer-guide/prompt-assembly.md>
17. Curator lifecycle: <https://github.com/NousResearch/hermes-agent/blob/b4db4842723a89842faaed766aba2ce588226e31/website/docs/user-guide/features/curator.md>
18. Skills and progressive disclosure: <https://github.com/NousResearch/hermes-agent/blob/b4db4842723a89842faaed766aba2ce588226e31/website/docs/user-guide/features/skills.md>
19. Memory tool store: <https://github.com/NousResearch/hermes-agent/blob/b4db4842723a89842faaed766aba2ce588226e31/tools/memory_tool_store.py>
20. Background review: <https://github.com/NousResearch/hermes-agent/blob/b4db4842723a89842faaed766aba2ce588226e31/agent/background_review.py>
21. SECURITY.md, including "profiles are not tenants": <https://github.com/NousResearch/hermes-agent/blob/b4db4842723a89842faaed766aba2ce588226e31/SECURITY.md>

Internal references:

22. [Target architecture](target.md), section 6 (memory) and section 3 (run model).
23. [Capataz architecture](capataz.md), sections 2.3, 8.4, and 9.2 (sharing, secrets, invariants).
24. [Automation server](automation-server.md), section 3.11 (shared context and memory as a reviewable artifact).
25. [Engineering foundation](../engineering/foundation.md), section 6 (SQLite, WAL, source of truth, reconciliation).
26. [Open questions](../open-questions.md), questions 21 (purge quarantine) and 23 (audit and transcript retention).
