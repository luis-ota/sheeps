-- 0018: Durable browser profile auth, typed browser grants, and append-only browser audit log.
PRAGMA foreign_keys = ON;

CREATE TABLE browser_profile_auth (
    profile_id    TEXT PRIMARY KEY CHECK(length(profile_id) BETWEEN 1 AND 128),
    workspace_id  TEXT NOT NULL CHECK(length(workspace_id) BETWEEN 1 AND 128),
    authenticated INTEGER NOT NULL DEFAULT 0 CHECK(authenticated IN (0, 1)),
    data_class    TEXT NOT NULL CHECK(data_class IN ('public', 'internal', 'confidential', 'restricted')),
    auth_origin   TEXT CHECK(auth_origin IS NULL OR length(auth_origin) <= 1024),
    marked_by     TEXT CHECK(marked_by IS NULL OR length(marked_by) BETWEEN 1 AND 200),
    marked_at_ms  INTEGER CHECK(marked_at_ms IS NULL OR marked_at_ms >= 0),
    expires_at_ms INTEGER CHECK(expires_at_ms IS NULL OR expires_at_ms >= 0),
    updated_at_ms INTEGER NOT NULL CHECK(updated_at_ms >= 0)
);

CREATE TABLE browser_grants (
    grant_id                     TEXT PRIMARY KEY
        CHECK(length(grant_id) = 26 AND grant_id NOT GLOB '*[^0123456789ABCDEFGHJKMNPQRSTVWXYZ]*'),
    workspace_id                 TEXT NOT NULL CHECK(length(workspace_id) BETWEEN 1 AND 128),
    bot_id                       TEXT NOT NULL
        CHECK(length(bot_id) = 26 AND bot_id NOT GLOB '*[^0123456789ABCDEFGHJKMNPQRSTVWXYZ]*'),
    run_id                       TEXT CHECK(run_id IS NULL OR (
        length(run_id) = 26 AND run_id NOT GLOB '*[^0123456789ABCDEFGHJKMNPQRSTVWXYZ]*'
    )),
    tools_json                   TEXT NOT NULL CHECK(json_valid(tools_json)),
    max_class                    TEXT NOT NULL CHECK(max_class IN ('a0', 'a1', 'a2', 'a3')),
    origins_json                 TEXT NOT NULL CHECK(json_valid(origins_json)),
    profiles_json                TEXT NOT NULL CHECK(json_valid(profiles_json)),
    provider_clearance           TEXT NOT NULL CHECK(provider_clearance IN (
        'public', 'internal', 'confidential', 'restricted'
    )),
    allow_new_origins            INTEGER NOT NULL DEFAULT 0 CHECK(allow_new_origins IN (0, 1)),
    upload_clearance             TEXT NOT NULL CHECK(upload_clearance IN (
        'public', 'internal', 'confidential', 'restricted'
    )),
    upload_destinations_json     TEXT NOT NULL DEFAULT '{}' CHECK(json_valid(upload_destinations_json)),
    allow_authenticated_sessions INTEGER NOT NULL DEFAULT 0 CHECK(allow_authenticated_sessions IN (0, 1)),
    version                      INTEGER NOT NULL DEFAULT 1 CHECK(version > 0),
    issued_by                    TEXT NOT NULL CHECK(length(issued_by) BETWEEN 1 AND 200),
    issued_at_ms                 INTEGER NOT NULL CHECK(issued_at_ms >= 0),
    expires_at_ms                INTEGER CHECK(expires_at_ms IS NULL OR expires_at_ms >= issued_at_ms),
    revoked_at_ms                INTEGER CHECK(revoked_at_ms IS NULL OR revoked_at_ms >= issued_at_ms)
);

CREATE TABLE browser_audit_log (
    seq            INTEGER PRIMARY KEY AUTOINCREMENT,
    call_id        TEXT NOT NULL CHECK(length(call_id) BETWEEN 1 AND 128),
    occurred_at_ms INTEGER NOT NULL CHECK(occurred_at_ms >= 0),
    tool           TEXT NOT NULL CHECK(length(tool) BETWEEN 1 AND 128),
    approval_class TEXT NOT NULL CHECK(approval_class IN ('a0', 'a1', 'a2', 'a3')),
    decision       TEXT NOT NULL CHECK(decision IN (
        'pending', 'allowed', 'notified', 'approved', 'needs_approval', 'denied', 'unknown'
    )),
    bot_id         TEXT NOT NULL
        CHECK(length(bot_id) = 26 AND bot_id NOT GLOB '*[^0123456789ABCDEFGHJKMNPQRSTVWXYZ]*'),
    run_id         TEXT NOT NULL
        CHECK(length(run_id) = 26 AND run_id NOT GLOB '*[^0123456789ABCDEFGHJKMNPQRSTVWXYZ]*'),
    workspace_id   TEXT NOT NULL CHECK(length(workspace_id) BETWEEN 1 AND 128),
    profile_id     TEXT CHECK(profile_id IS NULL OR length(profile_id) BETWEEN 1 AND 128),
    tab_handle     TEXT CHECK(tab_handle IS NULL OR length(tab_handle) BETWEEN 1 AND 128),
    origin_digest  TEXT CHECK(origin_digest IS NULL OR (
        length(origin_digest) = 64 AND origin_digest NOT GLOB '*[^0-9a-f]*'
    )),
    page_digest    TEXT CHECK(page_digest IS NULL OR (
        length(page_digest) = 64 AND page_digest NOT GLOB '*[^0-9a-f]*'
    )),
    op_hash        TEXT CHECK(op_hash IS NULL OR (
        length(op_hash) = 64 AND op_hash NOT GLOB '*[^0-9a-f]*'
    )),
    action         TEXT CHECK(action IS NULL OR length(action) <= 256),
    error_code     TEXT CHECK(error_code IS NULL OR length(error_code) <= 128),
    bytes_out      INTEGER NOT NULL DEFAULT 0 CHECK(bytes_out >= 0)
);

CREATE INDEX browser_profile_auth_ws_idx ON browser_profile_auth(workspace_id);
CREATE INDEX browser_grants_bot_ws_idx ON browser_grants(workspace_id, bot_id, revoked_at_ms);
CREATE INDEX browser_audit_log_call_idx ON browser_audit_log(call_id, seq);
CREATE INDEX browser_audit_log_run_idx ON browser_audit_log(run_id, seq);

CREATE TRIGGER browser_audit_log_no_update BEFORE UPDATE ON browser_audit_log
BEGIN SELECT RAISE(ABORT, 'browser audit log is append-only'); END;
CREATE TRIGGER browser_audit_log_no_delete BEFORE DELETE ON browser_audit_log
BEGIN SELECT RAISE(ABORT, 'browser audit log is append-only'); END;
