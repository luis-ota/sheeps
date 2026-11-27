-- Ensure the anchor also exists for databases from published v11 layouts.
-- IF NOT EXISTS preserves anchors created by earlier versions.
CREATE TABLE IF NOT EXISTS legacy_audit_anchor (
    singleton INTEGER PRIMARY KEY CHECK(singleton = 1),
    event_count INTEGER NOT NULL CHECK(event_count >= 0),
    head_hash TEXT NOT NULL
        CHECK(length(head_hash) = 64 AND head_hash NOT GLOB '*[^0-9a-f]*')
);
CREATE TRIGGER IF NOT EXISTS legacy_audit_anchor_no_update
BEFORE UPDATE ON legacy_audit_anchor
BEGIN SELECT RAISE(ABORT, 'legacy_audit_anchor is append-only'); END;
CREATE TRIGGER IF NOT EXISTS legacy_audit_anchor_no_delete
BEFORE DELETE ON legacy_audit_anchor
BEGIN SELECT RAISE(ABORT, 'legacy_audit_anchor is append-only'); END;
