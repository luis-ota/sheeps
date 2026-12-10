-- 0016: chat artifacts keyed by session_id / turn_id.
PRAGMA foreign_keys = ON;

CREATE TABLE chat_artifacts (
    id            TEXT PRIMARY KEY
        CHECK(length(id) = 30 AND substr(id, 1, 4) = 'art_'),
    session_id    TEXT NOT NULL REFERENCES chat_sessions(id),
    turn_id       TEXT REFERENCES turns(id),
    kind          TEXT NOT NULL CHECK(kind IN (
        'diff_turn', 'diff_working', 'diff_branch', 'log', 'checks', 'export', 'review'
    )),
    title         TEXT CHECK(title IS NULL OR length(title) <= 500),
    media_type    TEXT NOT NULL CHECK(length(media_type) BETWEEN 1 AND 255),
    content       TEXT NOT NULL,
    content_hash  TEXT NOT NULL
        CHECK(length(content_hash) = 64 AND content_hash NOT GLOB '*[^0-9a-f]*'),
    size_bytes    INTEGER NOT NULL CHECK(size_bytes >= 0),
    metadata_json TEXT NOT NULL DEFAULT '{}' CHECK(json_valid(metadata_json)),
    created_at_ms INTEGER NOT NULL CHECK(created_at_ms >= 0),
    updated_at_ms INTEGER NOT NULL CHECK(updated_at_ms >= created_at_ms)
);

CREATE INDEX chat_artifacts_session_kind
    ON chat_artifacts(session_id, kind, created_at_ms DESC);
CREATE INDEX chat_artifacts_turn
    ON chat_artifacts(turn_id, kind, created_at_ms DESC)
    WHERE turn_id IS NOT NULL;
