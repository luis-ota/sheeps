-- 0003: durable scoped memory, FTS5 index, run episodes, and projections.
PRAGMA foreign_keys = ON;

CREATE TABLE memory_record (
    id                  TEXT PRIMARY KEY
        CHECK(length(id) = 26 AND id NOT GLOB '*[^0123456789ABCDEFGHJKMNPQRSTVWXYZ]*'),
    workspace_id        TEXT NOT NULL CHECK(length(workspace_id) BETWEEN 1 AND 128),
    channel_id          TEXT CHECK(channel_id IS NULL OR length(channel_id) BETWEEN 1 AND 128),
    sheep_id            TEXT CHECK(sheep_id IS NULL OR length(sheep_id) BETWEEN 1 AND 128),
    scope_kind          TEXT NOT NULL CHECK(scope_kind IN ('workspace', 'channel', 'sheep')),
    kind                TEXT NOT NULL CHECK(kind IN (
        'fact', 'preference', 'decision', 'lesson', 'procedure', 'episode_summary'
    )),
    subject             TEXT NOT NULL,
    body                TEXT NOT NULL,
    tags                TEXT NOT NULL CHECK(json_valid(tags)),
    status              TEXT NOT NULL CHECK(status IN (
        'candidate', 'active', 'stale', 'archived', 'tombstoned', 'purged'
    )),
    trust               TEXT NOT NULL CHECK(trust IN ('trusted', 'untrusted')),
    confidence          INTEGER NOT NULL DEFAULT 50 CHECK(confidence BETWEEN 0 AND 100),
    verification        TEXT NOT NULL CHECK(verification IN ('unverified', 'verified', 'rejected')),
    source_kind         TEXT NOT NULL CHECK(source_kind IN (
        'human', 'sheep', 'run', 'debrief', 'external', 'curator', 'markdown_import'
    )),
    source_id           TEXT CHECK(source_id IS NULL OR length(source_id) <= 256),
    run_id              TEXT,
    episode_id          TEXT,
    observed_at_ms      INTEGER NOT NULL CHECK(observed_at_ms >= 0),
    last_verified_at_ms INTEGER CHECK(last_verified_at_ms IS NULL OR last_verified_at_ms >= 0),
    stale_after_ms      INTEGER CHECK(stale_after_ms IS NULL OR stale_after_ms >= 0),
    expires_at_ms       INTEGER CHECK(expires_at_ms IS NULL OR expires_at_ms >= 0),
    supersedes_id       TEXT REFERENCES memory_record(id),
    content_hash        TEXT NOT NULL
        CHECK(length(content_hash) = 64 AND content_hash NOT GLOB '*[^0-9a-f]*'),
    version             INTEGER NOT NULL DEFAULT 1 CHECK(version > 0),
    pinned              INTEGER NOT NULL DEFAULT 0 CHECK(pinned IN (0, 1)),
    locked              INTEGER NOT NULL DEFAULT 0 CHECK(locked IN (0, 1)),
    created_at_ms       INTEGER NOT NULL CHECK(created_at_ms >= 0),
    updated_at_ms       INTEGER NOT NULL CHECK(updated_at_ms >= created_at_ms),
    CHECK(
        (scope_kind = 'workspace' AND channel_id IS NULL AND sheep_id IS NULL) OR
        (scope_kind = 'channel'   AND channel_id IS NOT NULL AND sheep_id IS NULL) OR
        (scope_kind = 'sheep'     AND sheep_id IS NOT NULL AND channel_id IS NULL)
    ),
    CHECK(status <> 'purged' OR (length(subject) = 0 AND length(body) = 0 AND tags = '[]')),
    CHECK(status = 'purged' OR length(subject) BETWEEN 1 AND 512),
    CHECK(status = 'purged' OR length(body) BETWEEN 1 AND 16384),
    CHECK(stale_after_ms IS NULL OR stale_after_ms >= observed_at_ms),
    CHECK(expires_at_ms IS NULL OR expires_at_ms >= observed_at_ms)
);

CREATE INDEX memory_record_scope_idx
    ON memory_record(workspace_id, scope_kind, channel_id, sheep_id, status);
CREATE INDEX memory_record_kind_idx
    ON memory_record(workspace_id, kind, status, updated_at_ms);
CREATE INDEX memory_record_hash_idx
    ON memory_record(workspace_id, content_hash);
CREATE INDEX memory_record_run_idx
    ON memory_record(run_id, updated_at_ms);
CREATE INDEX memory_record_episode_idx
    ON memory_record(episode_id, updated_at_ms);

CREATE TABLE memory_record_version (
    record_id    TEXT NOT NULL REFERENCES memory_record(id),
    version      INTEGER NOT NULL CHECK(version > 0),
    subject      TEXT NOT NULL,
    body         TEXT NOT NULL,
    tags         TEXT NOT NULL CHECK(json_valid(tags)),
    content_hash TEXT NOT NULL
        CHECK(length(content_hash) = 64 AND content_hash NOT GLOB '*[^0-9a-f]*'),
    created_at_ms INTEGER NOT NULL CHECK(created_at_ms >= 0),
    created_by   TEXT NOT NULL CHECK(length(created_by) BETWEEN 1 AND 256),
    PRIMARY KEY(record_id, version)
);

CREATE TABLE memory_event (
    event_id       TEXT PRIMARY KEY
        CHECK(length(event_id) = 26 AND event_id NOT GLOB '*[^0123456789ABCDEFGHJKMNPQRSTVWXYZ]*'),
    record_id      TEXT NOT NULL REFERENCES memory_record(id),
    action         TEXT NOT NULL CHECK(action IN (
        'created', 'revised', 'verified', 'status_changed',
        'superseded', 'linked', 'forgotten', 'purged'
    )),
    actor_kind     TEXT NOT NULL CHECK(actor_kind IN (
        'human', 'sheep', 'system', 'curator', 'debrief'
    )),
    actor_id       TEXT CHECK(actor_id IS NULL OR length(actor_id) <= 256),
    before_hash    TEXT CHECK(before_hash IS NULL OR (
        length(before_hash) = 64 AND before_hash NOT GLOB '*[^0-9a-f]*'
    )),
    after_hash     TEXT CHECK(after_hash IS NULL OR (
        length(after_hash) = 64 AND after_hash NOT GLOB '*[^0-9a-f]*'
    )),
    reason         TEXT CHECK(reason IS NULL OR length(reason) <= 4096),
    run_id         TEXT,
    approval_id    TEXT CHECK(approval_id IS NULL OR length(approval_id) <= 256),
    policy_version TEXT NOT NULL CHECK(length(policy_version) BETWEEN 1 AND 128),
    created_at_ms  INTEGER NOT NULL CHECK(created_at_ms >= 0)
);

CREATE INDEX memory_event_record_idx ON memory_event(record_id, created_at_ms, event_id);

CREATE TABLE memory_link (
    from_id    TEXT NOT NULL REFERENCES memory_record(id),
    to_id      TEXT NOT NULL REFERENCES memory_record(id),
    relation   TEXT NOT NULL CHECK(relation IN (
        'derived_from', 'supports', 'contradicts', 'absorbed_into', 'applies_to'
    )),
    created_at_ms INTEGER NOT NULL CHECK(created_at_ms >= 0),
    PRIMARY KEY(from_id, to_id, relation)
);

CREATE VIRTUAL TABLE memory_fts USING fts5(
    subject,
    body,
    tags,
    content = 'memory_record',
    content_rowid = 'rowid',
    tokenize = 'unicode61 remove_diacritics 2'
);

CREATE VIRTUAL TABLE memory_fts_trigram USING fts5(
    subject,
    body,
    content = 'memory_record',
    content_rowid = 'rowid',
    tokenize = 'trigram'
);

CREATE TRIGGER memory_record_fts_insert
AFTER INSERT ON memory_record
WHEN NEW.status NOT IN ('tombstoned', 'purged')
BEGIN
    INSERT INTO memory_fts(rowid, subject, body, tags)
        VALUES (NEW.rowid, NEW.subject, NEW.body, NEW.tags);
    INSERT INTO memory_fts_trigram(rowid, subject, body)
        VALUES (NEW.rowid, NEW.subject, NEW.body);
END;

CREATE TRIGGER memory_record_fts_delete
AFTER DELETE ON memory_record
BEGIN
    INSERT INTO memory_fts(memory_fts, rowid, subject, body, tags)
        VALUES ('delete', OLD.rowid, OLD.subject, OLD.body, OLD.tags);
    INSERT INTO memory_fts_trigram(memory_fts_trigram, rowid, subject, body)
        VALUES ('delete', OLD.rowid, OLD.subject, OLD.body);
END;

CREATE TRIGGER memory_record_fts_update
AFTER UPDATE ON memory_record
BEGIN
    INSERT INTO memory_fts(memory_fts, rowid, subject, body, tags)
        SELECT 'delete', OLD.rowid, OLD.subject, OLD.body, OLD.tags
        WHERE OLD.status NOT IN ('tombstoned', 'purged');
    INSERT INTO memory_fts_trigram(memory_fts_trigram, rowid, subject, body)
        SELECT 'delete', OLD.rowid, OLD.subject, OLD.body
        WHERE OLD.status NOT IN ('tombstoned', 'purged');
    INSERT INTO memory_fts(rowid, subject, body, tags)
        SELECT NEW.rowid, NEW.subject, NEW.body, NEW.tags
        WHERE NEW.status NOT IN ('tombstoned', 'purged');
    INSERT INTO memory_fts_trigram(rowid, subject, body)
        SELECT NEW.rowid, NEW.subject, NEW.body
        WHERE NEW.status NOT IN ('tombstoned', 'purged');
END;

CREATE TRIGGER memory_record_no_delete BEFORE DELETE ON memory_record
BEGIN SELECT RAISE(ABORT, 'memory metadata is append-only'); END;

CREATE TRIGGER memory_record_identity_immutable
BEFORE UPDATE OF id, workspace_id, scope_kind, channel_id, sheep_id, kind,
                 source_kind, source_id, created_at_ms
ON memory_record
BEGIN SELECT RAISE(ABORT, 'memory identity is immutable'); END;

CREATE TRIGGER memory_record_version_no_update BEFORE UPDATE ON memory_record_version
BEGIN SELECT RAISE(ABORT, 'memory versions are immutable'); END;
-- Versions may only be removed by purge, after the parent is already 'purged'.
CREATE TRIGGER memory_record_version_no_delete BEFORE DELETE ON memory_record_version
WHEN NOT EXISTS (
    SELECT 1 FROM memory_record WHERE id = OLD.record_id AND status = 'purged'
)
BEGIN SELECT RAISE(ABORT, 'memory versions are immutable'); END;

CREATE TRIGGER memory_event_no_update BEFORE UPDATE ON memory_event
BEGIN SELECT RAISE(ABORT, 'memory events are append-only'); END;
CREATE TRIGGER memory_event_no_delete BEFORE DELETE ON memory_event
BEGIN SELECT RAISE(ABORT, 'memory events are append-only'); END;

CREATE TRIGGER memory_link_no_update BEFORE UPDATE ON memory_link
BEGIN SELECT RAISE(ABORT, 'memory links are append-only'); END;
CREATE TRIGGER memory_link_no_delete BEFORE DELETE ON memory_link
BEGIN SELECT RAISE(ABORT, 'memory links are append-only'); END;

CREATE TABLE memory_projection (
    workspace_id  TEXT NOT NULL CHECK(length(workspace_id) BETWEEN 1 AND 128),
    scope_key     TEXT NOT NULL CHECK(length(scope_key) BETWEEN 1 AND 256),
    path          TEXT NOT NULL CHECK(length(path) BETWEEN 1 AND 4096),
    record_count  INTEGER NOT NULL CHECK(record_count >= 0),
    content_hash  TEXT NOT NULL
        CHECK(length(content_hash) = 64 AND content_hash NOT GLOB '*[^0-9a-f]*'),
    document_hash TEXT NOT NULL
        CHECK(length(document_hash) = 64 AND document_hash NOT GLOB '*[^0-9a-f]*'),
    rendered_at_ms INTEGER NOT NULL CHECK(rendered_at_ms >= 0),
    PRIMARY KEY(workspace_id, scope_key)
);

CREATE TABLE memory_projection_dirty (
    workspace_id  TEXT NOT NULL CHECK(length(workspace_id) BETWEEN 1 AND 128),
    scope_key     TEXT NOT NULL CHECK(length(scope_key) BETWEEN 1 AND 256),
    marked_at_ms  INTEGER NOT NULL CHECK(marked_at_ms >= 0),
    PRIMARY KEY(workspace_id, scope_key)
);

CREATE TABLE episode (
    id                TEXT PRIMARY KEY
        CHECK(length(id) = 26 AND id NOT GLOB '*[^0123456789ABCDEFGHJKMNPQRSTVWXYZ]*'),
    run_id            TEXT NOT NULL UNIQUE,
    attempt           INTEGER NOT NULL CHECK(attempt > 0),
    workspace_id      TEXT NOT NULL CHECK(length(workspace_id) BETWEEN 1 AND 128),
    channel_id        TEXT CHECK(channel_id IS NULL OR length(channel_id) BETWEEN 1 AND 128),
    sheep_id          TEXT NOT NULL CHECK(length(sheep_id) BETWEEN 1 AND 128),
    goal              TEXT NOT NULL CHECK(length(goal) BETWEEN 1 AND 4096),
    plan_hash         TEXT CHECK(plan_hash IS NULL OR (
        length(plan_hash) = 64 AND plan_hash NOT GLOB '*[^0-9a-f]*'
    )),
    outcome           TEXT NOT NULL CHECK(outcome IN ('succeeded', 'failed', 'cancelled', 'unknown')),
    policy_version    TEXT NOT NULL CHECK(length(policy_version) BETWEEN 1 AND 128),
    model             TEXT CHECK(model IS NULL OR length(model) <= 128),
    provider          TEXT CHECK(provider IS NULL OR length(provider) <= 128),
    cost_json         TEXT NOT NULL CHECK(json_valid(cost_json)),
    transcript_ref    TEXT CHECK(transcript_ref IS NULL OR length(transcript_ref) <= 1024),
    transcript_hash   TEXT CHECK(transcript_hash IS NULL OR (
        length(transcript_hash) = 64 AND transcript_hash NOT GLOB '*[^0-9a-f]*'
    )),
    artifacts_json    TEXT NOT NULL CHECK(json_valid(artifacts_json)),
    checks_json       TEXT NOT NULL CHECK(json_valid(checks_json)),
    failures_json     TEXT NOT NULL CHECK(json_valid(failures_json)),
    lessons_json      TEXT NOT NULL CHECK(json_valid(lessons_json)),
    open_threads_json TEXT NOT NULL CHECK(json_valid(open_threads_json)),
    started_at_ms     INTEGER NOT NULL CHECK(started_at_ms >= 0),
    ended_at_ms       INTEGER NOT NULL CHECK(ended_at_ms >= started_at_ms),
    sealed_at_ms      INTEGER CHECK(sealed_at_ms IS NULL OR sealed_at_ms >= ended_at_ms),
    retention_class   TEXT NOT NULL CHECK(length(retention_class) BETWEEN 1 AND 64)
);

CREATE INDEX episode_workspace_idx ON episode(workspace_id, ended_at_ms DESC);
CREATE INDEX episode_sheep_idx ON episode(workspace_id, sheep_id, ended_at_ms DESC);

CREATE TRIGGER episode_no_delete BEFORE DELETE ON episode
BEGIN SELECT RAISE(ABORT, 'episodes are append-only'); END;
CREATE TRIGGER episode_identity_immutable
BEFORE UPDATE OF id, run_id, workspace_id, channel_id, sheep_id, started_at_ms, ended_at_ms
ON episode
BEGIN SELECT RAISE(ABORT, 'episode identity is immutable'); END;
CREATE TRIGGER episode_sealed_immutable
BEFORE UPDATE OF sealed_at_ms ON episode
WHEN OLD.sealed_at_ms IS NOT NULL AND NEW.sealed_at_ms IS NOT OLD.sealed_at_ms
BEGIN SELECT RAISE(ABORT, 'sealed episodes are immutable'); END;
CREATE TRIGGER episode_sealed_content_immutable
BEFORE UPDATE OF failures_json, lessons_json, open_threads_json ON episode
WHEN OLD.sealed_at_ms IS NOT NULL
BEGIN SELECT RAISE(ABORT, 'sealed episodes are immutable'); END;
