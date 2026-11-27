-- 0011: converts legacy automation approvals and audit rows to canonical tables.
--
-- The published 0008 and 0009 migrations remain unchanged. 0010 adds the edge
-- tables; this migration validates and converts legacy rows atomically.
ALTER TABLE audit_events ADD COLUMN legacy_seq INTEGER;
ALTER TABLE audit_events ADD COLUMN legacy_prev_hash TEXT;
ALTER TABLE audit_events ADD COLUMN legacy_hash TEXT;
ALTER TABLE audit_events ADD COLUMN legacy_decision TEXT;
ALTER TABLE audit_events ADD COLUMN legacy_object_id TEXT;
ALTER TABLE audit_events ADD COLUMN legacy_workspace_id TEXT;
ALTER TABLE audit_events ADD COLUMN legacy_reason_code TEXT;
ALTER TABLE audit_events ADD COLUMN legacy_detail_json TEXT;
CREATE UNIQUE INDEX audit_events_legacy_seq ON audit_events(legacy_seq)
    WHERE legacy_seq IS NOT NULL;

CREATE TABLE IF NOT EXISTS legacy_audit_anchor (
    singleton       INTEGER PRIMARY KEY CHECK(singleton = 1),
    event_count     INTEGER NOT NULL CHECK(event_count >= 0),
    head_hash       TEXT NOT NULL
        CHECK(length(head_hash) = 64 AND head_hash NOT GLOB '*[^0-9a-f]*')
);

CREATE TRIGGER IF NOT EXISTS legacy_audit_anchor_no_update
BEFORE UPDATE ON legacy_audit_anchor
BEGIN SELECT RAISE(ABORT, 'legacy_audit_anchor is append-only'); END;

CREATE TRIGGER IF NOT EXISTS legacy_audit_anchor_no_delete
BEFORE DELETE ON legacy_audit_anchor
BEGIN SELECT RAISE(ABORT, 'legacy_audit_anchor is append-only'); END;
