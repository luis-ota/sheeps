-- 0017: Capataz F0-F3 topology/plans and durable memory purge_queue.
PRAGMA foreign_keys = ON;

CREATE TABLE workspaces (
    id             TEXT PRIMARY KEY CHECK(length(id) BETWEEN 1 AND 128),
    name           TEXT NOT NULL CHECK(length(name) BETWEEN 1 AND 200),
    root_path      TEXT NOT NULL CHECK(length(root_path) BETWEEN 1 AND 4096),
    phase          TEXT NOT NULL CHECK(phase IN ('f0', 'f1', 'f2', 'f3')),
    metadata_json  TEXT NOT NULL DEFAULT '{}' CHECK(json_valid(metadata_json)),
    created_at_ms  INTEGER NOT NULL CHECK(created_at_ms >= 0),
    updated_at_ms  INTEGER NOT NULL CHECK(updated_at_ms >= created_at_ms),
    archived_at_ms INTEGER CHECK(archived_at_ms IS NULL OR archived_at_ms >= created_at_ms)
);

CREATE TABLE pastures (
    id            TEXT PRIMARY KEY CHECK(length(id) BETWEEN 1 AND 128),
    workspace_id  TEXT NOT NULL REFERENCES workspaces(id),
    name          TEXT NOT NULL CHECK(length(name) BETWEEN 1 AND 200),
    description   TEXT CHECK(description IS NULL OR length(description) <= 2000),
    metadata_json TEXT NOT NULL DEFAULT '{}' CHECK(json_valid(metadata_json)),
    created_at_ms INTEGER NOT NULL CHECK(created_at_ms >= 0),
    updated_at_ms INTEGER NOT NULL CHECK(updated_at_ms >= created_at_ms),
    UNIQUE(workspace_id, name)
);

CREATE TABLE teams (
    id            TEXT PRIMARY KEY CHECK(length(id) BETWEEN 1 AND 128),
    workspace_id  TEXT NOT NULL REFERENCES workspaces(id),
    pasture_id    TEXT REFERENCES pastures(id),
    name          TEXT NOT NULL CHECK(length(name) BETWEEN 1 AND 200),
    lead_sheep_id TEXT CHECK(lead_sheep_id IS NULL OR length(lead_sheep_id) BETWEEN 1 AND 128),
    metadata_json TEXT NOT NULL DEFAULT '{}' CHECK(json_valid(metadata_json)),
    created_at_ms INTEGER NOT NULL CHECK(created_at_ms >= 0),
    updated_at_ms INTEGER NOT NULL CHECK(updated_at_ms >= created_at_ms),
    UNIQUE(workspace_id, name)
);

CREATE TABLE channels (
    id            TEXT PRIMARY KEY CHECK(length(id) BETWEEN 1 AND 128),
    workspace_id  TEXT NOT NULL REFERENCES workspaces(id),
    team_id       TEXT REFERENCES teams(id),
    name          TEXT NOT NULL CHECK(length(name) BETWEEN 1 AND 200),
    kind          TEXT NOT NULL CHECK(kind IN ('direct', 'group', 'broadcast', 'system')),
    metadata_json TEXT NOT NULL DEFAULT '{}' CHECK(json_valid(metadata_json)),
    created_at_ms INTEGER NOT NULL CHECK(created_at_ms >= 0),
    updated_at_ms INTEGER NOT NULL CHECK(updated_at_ms >= created_at_ms),
    UNIQUE(workspace_id, name)
);

CREATE TABLE steward_bindings (
    id                TEXT PRIMARY KEY CHECK(length(id) BETWEEN 1 AND 128),
    workspace_id      TEXT NOT NULL REFERENCES workspaces(id),
    steward_id        TEXT NOT NULL CHECK(length(steward_id) BETWEEN 1 AND 128),
    kind              TEXT NOT NULL CHECK(kind IN ('workspace', 'pasture', 'team', 'channel', 'sheep')),
    target_id         TEXT NOT NULL CHECK(length(target_id) BETWEEN 1 AND 128),
    capabilities_json TEXT NOT NULL CHECK(json_valid(capabilities_json)),
    active            INTEGER NOT NULL DEFAULT 1 CHECK(active IN (0, 1)),
    created_at_ms     INTEGER NOT NULL CHECK(created_at_ms >= 0),
    updated_at_ms     INTEGER NOT NULL CHECK(updated_at_ms >= created_at_ms),
    revoked_at_ms     INTEGER CHECK(revoked_at_ms IS NULL OR revoked_at_ms >= created_at_ms)
);

CREATE TABLE sheep_shares (
    id                  TEXT PRIMARY KEY CHECK(length(id) BETWEEN 1 AND 128),
    source_workspace_id TEXT NOT NULL REFERENCES workspaces(id),
    target_workspace_id TEXT NOT NULL REFERENCES workspaces(id),
    sheep_id            TEXT NOT NULL CHECK(length(sheep_id) BETWEEN 1 AND 128),
    granted_by          TEXT NOT NULL CHECK(length(granted_by) BETWEEN 1 AND 200),
    scope_json          TEXT NOT NULL CHECK(json_valid(scope_json)),
    approval_class      TEXT NOT NULL CHECK(approval_class IN ('a0', 'a1', 'a2', 'a3')),
    state               TEXT NOT NULL CHECK(state IN ('pending', 'active', 'revoked', 'expired')),
    created_at_ms       INTEGER NOT NULL CHECK(created_at_ms >= 0),
    expires_at_ms       INTEGER CHECK(expires_at_ms IS NULL OR expires_at_ms >= created_at_ms),
    revoked_at_ms       INTEGER CHECK(revoked_at_ms IS NULL OR revoked_at_ms >= created_at_ms),
    CHECK(source_workspace_id <> target_workspace_id)
);

CREATE TABLE routines (
    id            TEXT PRIMARY KEY CHECK(length(id) BETWEEN 1 AND 128),
    workspace_id  TEXT NOT NULL REFERENCES workspaces(id),
    sheep_id      TEXT NOT NULL CHECK(length(sheep_id) BETWEEN 1 AND 128),
    name          TEXT NOT NULL CHECK(length(name) BETWEEN 1 AND 200),
    cron          TEXT NOT NULL CHECK(length(cron) BETWEEN 1 AND 512),
    timezone      TEXT NOT NULL CHECK(length(timezone) BETWEEN 1 AND 128),
    payload_json  TEXT NOT NULL CHECK(json_valid(payload_json)),
    state         TEXT NOT NULL CHECK(state IN ('enabled', 'paused')),
    created_at_ms INTEGER NOT NULL CHECK(created_at_ms >= 0),
    updated_at_ms INTEGER NOT NULL CHECK(updated_at_ms >= created_at_ms),
    UNIQUE(workspace_id, name)
);

CREATE TABLE template_drafts (
    id            TEXT PRIMARY KEY CHECK(length(id) BETWEEN 1 AND 128),
    workspace_id  TEXT NOT NULL REFERENCES workspaces(id),
    name          TEXT NOT NULL CHECK(length(name) BETWEEN 1 AND 200),
    kind          TEXT NOT NULL CHECK(length(kind) BETWEEN 1 AND 128),
    spec_json     TEXT NOT NULL CHECK(json_valid(spec_json)),
    author        TEXT NOT NULL CHECK(length(author) BETWEEN 1 AND 200),
    created_at_ms INTEGER NOT NULL CHECK(created_at_ms >= 0),
    updated_at_ms INTEGER NOT NULL CHECK(updated_at_ms >= created_at_ms),
    UNIQUE(workspace_id, name)
);

CREATE TABLE intent_tickets (
    id                 TEXT PRIMARY KEY CHECK(length(id) BETWEEN 1 AND 128),
    workspace_id       TEXT NOT NULL REFERENCES workspaces(id),
    requester          TEXT NOT NULL CHECK(length(requester) BETWEEN 1 AND 200),
    intent             TEXT NOT NULL CHECK(length(intent) BETWEEN 1 AND 4096),
    confirmation_class TEXT NOT NULL CHECK(confirmation_class IN ('a0', 'a1', 'a2', 'a3')),
    state              TEXT NOT NULL CHECK(state IN (
        'open', 'planned', 'approved', 'denied', 'executed', 'cancelled', 'expired'
    )),
    payload_json       TEXT NOT NULL CHECK(json_valid(payload_json)),
    created_at_ms      INTEGER NOT NULL CHECK(created_at_ms >= 0),
    updated_at_ms      INTEGER NOT NULL CHECK(updated_at_ms >= created_at_ms),
    expires_at_ms      INTEGER CHECK(expires_at_ms IS NULL OR expires_at_ms >= created_at_ms)
);

CREATE TABLE frozen_plans (
    id                 TEXT PRIMARY KEY CHECK(length(id) BETWEEN 1 AND 128),
    ticket_id          TEXT NOT NULL REFERENCES intent_tickets(id),
    workspace_id       TEXT NOT NULL REFERENCES workspaces(id),
    plan_hash          TEXT NOT NULL
        CHECK(length(plan_hash) = 64 AND plan_hash NOT GLOB '*[^0-9a-f]*'),
    steps_json         TEXT NOT NULL CHECK(json_valid(steps_json)),
    confirmation_class TEXT NOT NULL CHECK(confirmation_class IN ('a0', 'a1', 'a2', 'a3')),
    state              TEXT NOT NULL CHECK(state IN (
        'frozen', 'approved', 'denied', 'executed', 'superseded'
    )),
    approved_by        TEXT CHECK(approved_by IS NULL OR length(approved_by) BETWEEN 1 AND 200),
    approved_at_ms     INTEGER CHECK(approved_at_ms IS NULL OR approved_at_ms >= 0),
    created_at_ms      INTEGER NOT NULL CHECK(created_at_ms >= 0),
    updated_at_ms      INTEGER NOT NULL CHECK(updated_at_ms >= created_at_ms),
    CHECK(state <> 'approved' OR (approved_by IS NOT NULL AND approved_at_ms IS NOT NULL))
);

CREATE TABLE purge_queue (
    record_id        TEXT PRIMARY KEY REFERENCES memory_record(id),
    requested_by     TEXT NOT NULL CHECK(length(requested_by) BETWEEN 1 AND 200),
    approved_by      TEXT CHECK(approved_by IS NULL OR length(approved_by) BETWEEN 1 AND 200),
    reason           TEXT NOT NULL CHECK(length(reason) BETWEEN 1 AND 4096),
    execute_after_ms INTEGER NOT NULL CHECK(execute_after_ms >= 0),
    created_at_ms    INTEGER NOT NULL CHECK(created_at_ms >= 0),
    cancelled_at_ms  INTEGER CHECK(cancelled_at_ms IS NULL OR cancelled_at_ms >= created_at_ms),
    purged_at_ms     INTEGER CHECK(purged_at_ms IS NULL OR purged_at_ms >= created_at_ms),
    CHECK(NOT (cancelled_at_ms IS NOT NULL AND purged_at_ms IS NOT NULL))
);

CREATE INDEX pastures_workspace_idx ON pastures(workspace_id, name);
CREATE INDEX teams_workspace_idx ON teams(workspace_id, name);
CREATE INDEX channels_workspace_idx ON channels(workspace_id, name);
CREATE INDEX steward_bindings_workspace_idx ON steward_bindings(workspace_id, kind, target_id);
CREATE INDEX sheep_shares_target_idx ON sheep_shares(target_workspace_id, sheep_id, state);
CREATE INDEX routines_workspace_idx ON routines(workspace_id, state);
CREATE INDEX intent_tickets_workspace_idx ON intent_tickets(workspace_id, state, created_at_ms DESC);
CREATE INDEX frozen_plans_ticket_idx ON frozen_plans(ticket_id, created_at_ms DESC);
CREATE INDEX purge_queue_due_idx ON purge_queue(execute_after_ms)
    WHERE cancelled_at_ms IS NULL AND purged_at_ms IS NULL;

CREATE TRIGGER frozen_plans_steps_immutable
BEFORE UPDATE OF steps_json, plan_hash ON frozen_plans
BEGIN SELECT RAISE(ABORT, 'frozen plan steps are immutable'); END;
