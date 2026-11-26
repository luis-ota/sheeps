# Bot chat plan

## Status

The M0–M3 slice was approved for merge with reservations. The items below are
the M4 blockers from that audit. They are recorded here as scope, not fixed in
this document: no behavior changes in this commit.

**Integration condition.** Until M4-1..M4-6 are fixed, `feat/sheeps-integration`
does not wire action mediation: the coordinator tick never calls
`ChatAdapter::take_requested_actions`, and the live policy is
`FencePolicy::restrictive`, so its allowlist is empty. The gate vocabulary stays
inert rather than opening a path that the audit has not certified.

Baseline: `1a4773a` (`feat/sheeps-chat`), validated by
`sheeps-chat-check-15` with `FMT_RC=0`, `CLIPPY_RC=0` and `TEST_RC=0`.
Implementation notes for the accepted slice are in
`docs/engineering/bot-chat-m0-m3-notes.md`.

Each blocker is done only when the fix and its regression test are in the same
change and the workspace is green through the shared instabox queue.

## M4 security blockers

### M4-1. A `once` grant outlives its turn

**Finding.** `ChatApproval::approve` only writes `Grant.turn_id` when the
decision scope is `DecisionScope::Turn`. A `once` grant keeps `turn_id = None`,
and `Store::consume_grant_for` only adds the turn condition
(`scope <> 'turn' OR turn_id = ?5`) for `turn` grants. A `once` approval issued
for turn A therefore remains consumable by any later turn of the same session
until it expires (`DecisionScope::Once` allows up to ten minutes).

**Why it matters.** "Once" is supposed to mean one execution for the action the
human saw in that turn. After the turn ends, the human's context is gone, but
the grant still authorizes a command in a new turn.

**Required fix.** Bind every grant to the approval turn, not only `turn`
grants, and enforce the binding in the domain and in the consumption SQL.
Alternatively, revoke unused grants when their turn closes. Whichever mechanism
wins, turn end must leave no consumable grant behind.

**Acceptance.** Approve `once` in turn A, finish A, open turn B in the same
session, and `consume_grant_for` in B returns `None` without changing the row.
A second test proves the grant that shares the approval turn can still be
consumed once.

### M4-2. `rg --pre` and `rg --hostname-bin` are classified as read

**Finding.** `rg` is in `READ_TOKENS`, so `literal_risk` starts at
`RiskClass::Read`. The rest of the derivation only looks at literal tokens; it
does not know that `rg --pre <command>` runs an arbitrary program per file and
that `--hostname-bin <path>` executes a named binary. Both are allowed as
`read_scope` when the fence is inside.

**Why it matters.** A "read-only" classification silently reaches execution,
so the gate that should protect an executable action never appears.

**Required fix.** Treat executable-bearing options of read programs as an
escalation. At minimum `rg --pre` and `rg --hostname-bin` must raise the risk to
`Execute` (or `Destructive` when the carried payload is destructive) and must
never match `read_scope`. Audit the other `READ_TOKENS` entry points for the
same pattern instead of patching only `rg`.

**Acceptance.** A table-driven test covers `rg --pre 'rm -rf x'`,
`rg --pre=...`, `rg --hostname-bin ...`, and a plain `rg pattern file` that
stays read. The escalated cases must produce a gate, not an allow.

### M4-3. The fence misses shell strings, concatenated short options and dangling symlinks

**Finding.** `Fence::check` resolves only tokens it recognizes as paths.

- **Shell string.** `sh -c 'cat /etc/passwd'` puts the whole script in one argv
  token. No token looks like a path, so the verdict is `Inside` even though the
  script reads outside the fence.
- **Concatenated short options.** `argv_path` handles `--flag=value` but not an
  attached short-option value such as `-o/tmp/out` or `-I/etc`. The token starts
  with `-` and carries no standalone path shape, so it is skipped.
- **Dangling symlink.** `resolve_from` canonicalizes the deepest existing
  ancestor and appends the missing suffix lexically. A symlink inside the root
  whose target does not exist yet is not resolved as a link, so
  `root/link/new-file` is reported inside while a write through it lands
  outside the root.

**Why it matters.** The fence is the write-scope proof behind the policy. Each
gap lets an action be certified inside while its effect is outside.

**Required fix.** Refuse to certify argv it cannot parse (shell indirection,
unknown short-option arity) instead of assuming inside. Give short options an
explicit arity table or reject attached values. Resolve the final component and
every ancestor with `symlink_metadata`/`read_link`, and reject or resolve a
dangling symlink before appending the suffix.

**Acceptance.** Regression tests under a real temp root for the three cases:
`sh -c` with an outside path is `Outside`; an attached short-option value that
escapes is `Outside`; a dangling symlink out of the root is `Outside`, while a
plain new file inside the root stays `Inside`.

### M4-4. The allowlist denylist is incomplete

**Finding.** Destructive detection is split across three different lists:
`CommandRule::validate` (`SHELLS`/`MULTI_VERB`), `FencePolicy::new`
(`DESTRUCTIVE`) and `derive_risk` (`DESTRUCTIVE_TOKENS`). They disagree, and
all of them are finite denylists. Common destructive or execution-bearing
forms are absent, for example `mv`, `dd`, `tee`, `install`, `shred`,
`wipefs`, `find ... -delete`, `sed -i`, `perl -pi`, `python -c`, `git clean
-fdx`, `rsync --delete`, `docker rm`, `kubectl delete` and `xargs`.

**Why it matters.** A denylist that misses a verb turns a destructive action
into `Execute` or even `Read`, and a rule can then cover it. The policy fails
open exactly where it should fail closed.

**Required fix.** Make one authoritative table of destructive verbs and
executable-bearing programs, shared by rule validation and risk derivation.
Anything not positively recognized goes to `Execute`/gate, never `Read`.
Ensure a rule cannot cover any entry in that table, including through
subcommands and attached option values.

**Acceptance.** A table-driven test proves each example above gates or is
rejected on rule load; a test asserts the lists cannot drift (one source of
truth). Unknown argv stays a gate.

### M4-5. `CommandEvidence::shown` is public and `env_refs` is invisible

**Finding.** Two separate holes in the proof:

- **Public constructor.** `CommandEvidence::shown` is `pub`, so any caller can
  fabricate a proof for an approval without `draw` having rendered it. The
  removed `from_approval`/`evidence_for` paths closed the accidental use, but
  the API still permits a deliberate one.
- **Invisible env refs.** `ActionCommand::env_refs` is part of the command hash
  and of `CommandEvidence::matches`, but the gate screen and the `draw` fit
  check only cover argv, cwd, risk and paths. A proof can therefore claim the
  human saw a command whose environment references were never on screen, and
  changing only `env_refs` invalidates a grant invisibly.

**Why it matters.** The proof is the only barrier between "the human saw this
exact command" and a decision. It must not be constructible outside the view,
and every field it covers must be visible.

**Required fix.** Move evidence creation into the UI module (`pub(crate)` or a
sealed token only `draw` can produce). Render `env_refs` in the gate and include
that line in the fit check, or remove `env_refs` from the command and the proof
until it can be shown. Do not leave a field in the equality/hash that the
screen never shows.

**Acceptance.** No public constructor outside the view (compile-fail or API
surface test). A gate with env refs renders them; a long env-ref line yields no
evidence; a changed env ref invalidates the proof exactly like a changed argv.

### M4-6. `real_actor` still has a fallback identity

**Finding.** `real_actor()` reads the effective uid from `/proc/self/status`.
When that read fails it returns `uid:unavailable`. `require_decidable` only
rejects an empty actor id, so a decision can be recorded under that synthetic
identity and a grant issued.

**Why it matters.** A fallback identity is still an identity. It removes the
spoofable `$USER` path but keeps a decision path with no real human behind it.

**Required fix.** Obtain the effective uid from a non-spoofable syscall
(`geteuid`) and fail closed when it is unavailable: refuse the decision, show
an explicit reason, write no grant, and audit the refusal. Do not substitute a
placeholder actor.

**Acceptance.** With the uid source unavailable, `approve`/`deny` return an
error, the gate stays pending or is cancelled by the turn, and no grant row is
created. The audit record names the refusal reason, not a fake actor.
