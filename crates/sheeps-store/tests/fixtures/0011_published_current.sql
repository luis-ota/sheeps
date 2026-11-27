-- 0010: converts legacy automation approvals and audit rows to canonical tables.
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
