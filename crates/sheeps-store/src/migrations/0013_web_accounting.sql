-- Web accounting schema, registered as migration 0013 after 0012 in migrations.rs.
-- The StoreAccounting adapter never creates these tables; it refuses a missing schema.
-- All reads, cap checks and writes must run on the canonical Store writer in
-- a single BEGIN IMMEDIATE transaction. This schema alone enforces no caps.

CREATE TABLE web_accounting_reservations (
    workspace_id TEXT NOT NULL,
    operation_id TEXT NOT NULL,
    bot_id TEXT NOT NULL,
    run_id TEXT NOT NULL,
    scope TEXT NOT NULL CHECK (scope IN ('search', 'search_deep')),
    utc_day INTEGER NOT NULL CHECK (utc_day >= 0),
    reserved_micros INTEGER NOT NULL CHECK (reserved_micros >= 0),
    run_limit_micros INTEGER NOT NULL CHECK (run_limit_micros >= 0),
    daily_limit_micros INTEGER NOT NULL CHECK (daily_limit_micros >= 0),
    request_json TEXT NOT NULL CHECK (json_valid(request_json)),
    state TEXT NOT NULL CHECK (state IN ('reserved', 'settled', 'released')),
    actual_micros INTEGER CHECK (actual_micros >= 0),
    PRIMARY KEY (workspace_id, operation_id),
    CHECK ((state = 'reserved' AND actual_micros IS NULL)
        OR (state = 'released' AND actual_micros IS NULL)
        OR (state = 'settled' AND actual_micros IS NOT NULL))
) WITHOUT ROWID;

CREATE INDEX web_accounting_run_totals
    ON web_accounting_reservations (workspace_id, bot_id, run_id, scope);
CREATE INDEX web_accounting_daily_totals
    ON web_accounting_reservations (workspace_id, bot_id, utc_day);

-- An operation may debit multiple quota dimensions. Replay must compare all
-- rows and the full request in the same transaction; a partial replay fails.
CREATE TABLE web_accounting_quota_operations (
    workspace_id TEXT NOT NULL,
    operation_id TEXT NOT NULL,
    bot_id TEXT NOT NULL,
    run_id TEXT NOT NULL,
    request_json TEXT NOT NULL CHECK (json_valid(request_json)),
    PRIMARY KEY (workspace_id, operation_id)
) WITHOUT ROWID;

CREATE TABLE web_accounting_quota_debits (
    workspace_id TEXT NOT NULL,
    operation_id TEXT NOT NULL,
    dimension TEXT NOT NULL,
    bucket_key TEXT NOT NULL,
    occurred_at_ms INTEGER NOT NULL CHECK (occurred_at_ms >= 0),
    amount INTEGER NOT NULL CHECK (amount >= 0),
    PRIMARY KEY (workspace_id, operation_id, dimension, bucket_key),
    FOREIGN KEY (workspace_id, operation_id)
        REFERENCES web_accounting_quota_operations (workspace_id, operation_id)
) WITHOUT ROWID;

CREATE INDEX web_accounting_quota_window
    ON web_accounting_quota_debits (dimension, bucket_key, occurred_at_ms);
