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

Migration 0013 (`0013_web_accounting.sql`) is the latest. It is plain SQL that
creates the web accounting tables on upgrade. `StoreAccounting` never creates
them: it refuses a database where they are absent.
