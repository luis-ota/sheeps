# Legacy audit migration limits

Published version 10 databases exist both with and without an anchor table.
Migration 0011 creates the table if necessary, verifies any existing anchor and
validates the legacy hash chain before conversion. When there is no earlier
anchor, it records the chain head observed during migration; this cannot prove
that events were not deleted before the upgrade. A hash chain alone cannot
detect prior tail truncation. Migration 0012 validates the converted chain and
its anchor but cannot establish retroactive trust. An independently protected
anchor is needed to establish completeness before migration.

Version 11 databases also exist with the anchor table created by either 0010
or 0011. Migration 0012 preserves an existing table and its append-only triggers.
The migrations and hooks execute in the migration transaction: a mismatch
aborts the upgrade without discarding the legacy audit table.

The test fixtures preserve the 0010/0011 SQL and converter source from commits
`9b2e6b4` and `66007cc`. Tests run those historical converters against populated
v8 data to construct v11 databases independently of the current hook. The
anchor captured during conversion is not an independent historical witness.

Migration 0013 (`0013_web_accounting.sql`) creates the web accounting tables on
upgrade. `StoreAccounting` never creates them: it refuses a database where they
are absent.

Migration 0014 (`0014_chat_sheep_identity.sql`) adds the nullable
`chat_sessions.sheep_bot_id` column, a ULID checked by `CHECK`, and a trigger
that forbids changing or clearing a pinned value. The pin is written only by the
chat coordinator, once. No command in this repository creates rows in `bots`
yet, so no session gets a pin until a producer does.

Migration 0015 (`0015_wait_auto_continue.sql`) adds `wait_ticket.auto_continue_once`
(`INTEGER NOT NULL DEFAULT 0`, constrained to `0` or `1`) as a per-wait one-shot
auto-continue opt-in.

Migration 0016 (`0016_chat_artifacts.sql`) adds `chat_artifacts` keyed by
`session_id` and optional `turn_id` for `diff_turn`, `diff_working`,
`diff_branch`, `log`, `checks`, `export`, and `review` artifacts.

Migration 0017 (`0017_capataz_and_memory_purge.sql`) adds the Capataz F0–F3
tables (`workspaces`, `pastures`, `teams`, `channels`, `steward_bindings`,
`sheep_shares`, `routines`, `template_drafts`, `intent_tickets`, `frozen_plans`)
and the durable memory `purge_queue` table.

Migration 0018 (`0018_browser_state.sql`) is the latest (`SCHEMA_VERSION = 18`).
It adds `browser_profile_auth`, typed `browser_grants`, and the append-only
`browser_audit_log`.
