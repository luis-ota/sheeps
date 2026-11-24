-- 0002: aprovações, artefatos, leases, agendas e configuração local.
PRAGMA foreign_keys = ON;

CREATE TABLE approvals (
    approval_id       TEXT PRIMARY KEY
        CHECK(length(approval_id) = 26 AND approval_id NOT GLOB '*[^0123456789ABCDEFGHJKMNPQRSTVWXYZ]*'),
    run_id            TEXT NOT NULL REFERENCES runs(run_id),
    action            TEXT NOT NULL CHECK(length(action) BETWEEN 1 AND 200),
    payload_json      TEXT NOT NULL CHECK(json_valid(payload_json)),
    payload_hash      TEXT NOT NULL
        CHECK(length(payload_hash) = 64 AND payload_hash NOT GLOB '*[^0-9a-f]*'),
    policy_version    TEXT NOT NULL CHECK(length(policy_version) BETWEEN 1 AND 128),
    requested_by      TEXT NOT NULL CHECK(length(requested_by) > 0),
    state             TEXT NOT NULL CHECK(state IN ('pending', 'approved', 'denied', 'consumed', 'expired')),
    requested_at_ms   INTEGER NOT NULL CHECK(requested_at_ms >= 0),
    expires_at_ms     INTEGER CHECK(expires_at_ms IS NULL OR expires_at_ms >= requested_at_ms),
    decided_by        TEXT,
    decision_reason   TEXT CHECK(decision_reason IS NULL OR length(decision_reason) <= 4096),
    decided_at_ms     INTEGER CHECK(decided_at_ms IS NULL OR decided_at_ms >= requested_at_ms),
    consumed_at_ms    INTEGER CHECK(consumed_at_ms IS NULL OR consumed_at_ms >= requested_at_ms),
    CHECK(state NOT IN ('approved', 'denied', 'consumed') OR decided_at_ms IS NOT NULL),
    CHECK(state <> 'consumed' OR consumed_at_ms IS NOT NULL)
);

CREATE TABLE artifacts (
    artifact_id       TEXT PRIMARY KEY
        CHECK(length(artifact_id) = 26 AND artifact_id NOT GLOB '*[^0123456789ABCDEFGHJKMNPQRSTVWXYZ]*'),
    run_id            TEXT NOT NULL REFERENCES runs(run_id),
    attempt_id        TEXT REFERENCES run_attempts(attempt_id),
    kind              TEXT NOT NULL CHECK(length(kind) BETWEEN 1 AND 128),
    relative_path     TEXT NOT NULL CHECK(
        length(relative_path) BETWEEN 1 AND 1024
        AND relative_path NOT LIKE '/%'
        AND relative_path NOT LIKE '\\%'
        AND relative_path NOT GLOB '*[\\]*'
        AND relative_path NOT LIKE '../%'
        AND relative_path NOT LIKE '%/../%'
        AND relative_path NOT LIKE '%/..'
    ),
    sha256            TEXT NOT NULL
        CHECK(length(sha256) = 64 AND sha256 NOT GLOB '*[^0-9a-f]*'),
    size_bytes        INTEGER NOT NULL CHECK(size_bytes >= 0),
    media_type        TEXT CHECK(media_type IS NULL OR length(media_type) <= 255),
    verification_state TEXT NOT NULL CHECK(verification_state IN ('pending', 'verified', 'rejected')),
    created_at_ms     INTEGER NOT NULL CHECK(created_at_ms >= 0),
    verified_at_ms    INTEGER CHECK(verified_at_ms IS NULL OR verified_at_ms >= created_at_ms),
    CHECK(verification_state = 'pending' OR verified_at_ms IS NOT NULL)
);

CREATE TABLE leases (
    lease_id          TEXT PRIMARY KEY
        CHECK(length(lease_id) = 26 AND lease_id NOT GLOB '*[^0123456789ABCDEFGHJKMNPQRSTVWXYZ]*'),
    resource_type     TEXT NOT NULL CHECK(length(resource_type) BETWEEN 1 AND 128),
    resource_key      TEXT NOT NULL CHECK(length(resource_key) BETWEEN 1 AND 512),
    owner             TEXT NOT NULL CHECK(length(owner) > 0),
    fencing_token     INTEGER NOT NULL CHECK(fencing_token > 0),
    acquired_at_ms    INTEGER NOT NULL CHECK(acquired_at_ms >= 0),
    expires_at_ms     INTEGER NOT NULL CHECK(expires_at_ms >= acquired_at_ms),
    released_at_ms    INTEGER CHECK(released_at_ms IS NULL OR released_at_ms >= acquired_at_ms)
);

CREATE TABLE secret_refs (
    reference     TEXT PRIMARY KEY CHECK(reference LIKE 'secret://%'),
    scope         TEXT NOT NULL CHECK(length(scope) > 0),
    provider      TEXT NOT NULL CHECK(length(provider) > 0),
    keyring_key   TEXT NOT NULL CHECK(length(keyring_key) > 0),
    created_at_ms INTEGER NOT NULL CHECK(created_at_ms >= 0),
    updated_at_ms INTEGER NOT NULL CHECK(updated_at_ms >= created_at_ms)
);

CREATE TABLE schedules (
    schedule_id       TEXT PRIMARY KEY
        CHECK(length(schedule_id) = 26 AND schedule_id NOT GLOB '*[^0123456789ABCDEFGHJKMNPQRSTVWXYZ]*'),
    bot_id            TEXT NOT NULL REFERENCES bots(bot_id),
    name              TEXT NOT NULL CHECK(length(name) BETWEEN 1 AND 200),
    cron             TEXT NOT NULL CHECK(length(cron) BETWEEN 1 AND 512),
    timezone          TEXT NOT NULL CHECK(length(timezone) BETWEEN 1 AND 128),
    payload_json      TEXT NOT NULL CHECK(json_valid(payload_json)),
    payload_hash      TEXT NOT NULL
        CHECK(length(payload_hash) = 64 AND payload_hash NOT GLOB '*[^0-9a-f]*'),
    state             TEXT NOT NULL CHECK(state IN ('enabled', 'paused')),
    next_fire_at_ms   INTEGER CHECK(next_fire_at_ms IS NULL OR next_fire_at_ms >= 0),
    last_fire_at_ms   INTEGER CHECK(last_fire_at_ms IS NULL OR last_fire_at_ms >= 0),
    missed_policy     TEXT NOT NULL CHECK(missed_policy IN ('skip', 'fire_once', 'backfill')),
    created_at_ms     INTEGER NOT NULL CHECK(created_at_ms >= 0),
    updated_at_ms     INTEGER NOT NULL CHECK(updated_at_ms >= created_at_ms),
    UNIQUE(bot_id, name)
);

CREATE TABLE plugin_installs (
    name             TEXT NOT NULL CHECK(length(name) > 0),
    version          TEXT NOT NULL CHECK(length(version) > 0),
    protocol_version INTEGER NOT NULL CHECK(protocol_version > 0),
    digest           TEXT NOT NULL
        CHECK(length(digest) = 64 AND digest NOT GLOB '*[^0-9a-f]*'),
    executable_path  TEXT NOT NULL CHECK(length(executable_path) > 0),
    enabled          INTEGER NOT NULL CHECK(enabled IN (0, 1)),
    created_at_ms    INTEGER NOT NULL CHECK(created_at_ms >= 0),
    updated_at_ms    INTEGER NOT NULL CHECK(updated_at_ms >= created_at_ms),
    PRIMARY KEY(name, version)
);

CREATE TABLE settings (
    key            TEXT PRIMARY KEY CHECK(length(key) > 0),
    value_json     TEXT NOT NULL CHECK(json_valid(value_json)),
    updated_at_ms  INTEGER NOT NULL CHECK(updated_at_ms >= 0)
);

CREATE UNIQUE INDEX approvals_one_pending_per_run
    ON approvals(run_id) WHERE state = 'pending';
CREATE INDEX approvals_state_expiry ON approvals(state, expires_at_ms);
CREATE INDEX artifacts_run ON artifacts(run_id, created_at_ms);
CREATE UNIQUE INDEX leases_one_active_resource
    ON leases(resource_type, resource_key) WHERE released_at_ms IS NULL;
CREATE INDEX leases_expiry ON leases(released_at_ms, expires_at_ms);
CREATE INDEX schedules_dispatch ON schedules(state, next_fire_at_ms);
CREATE UNIQUE INDEX plugin_installs_one_enabled
    ON plugin_installs(name) WHERE enabled = 1;

CREATE TRIGGER leases_fencing_insert
BEFORE INSERT ON leases
WHEN EXISTS (
    SELECT 1 FROM leases AS previous
    WHERE previous.resource_type = NEW.resource_type
      AND previous.resource_key = NEW.resource_key
      AND previous.fencing_token >= NEW.fencing_token
)
BEGIN SELECT RAISE(ABORT, 'fencing token must increase'); END;

CREATE TRIGGER leases_fencing_update
BEFORE UPDATE OF fencing_token ON leases
WHEN NEW.fencing_token <> OLD.fencing_token
     AND EXISTS (
        SELECT 1 FROM leases AS previous
        WHERE previous.lease_id <> OLD.lease_id
          AND previous.resource_type = NEW.resource_type
          AND previous.resource_key = NEW.resource_key
          AND previous.fencing_token >= NEW.fencing_token
     )
BEGIN SELECT RAISE(ABORT, 'fencing token must increase'); END;

CREATE TRIGGER leases_identity_immutable
BEFORE UPDATE OF resource_type, resource_key ON leases
BEGIN SELECT RAISE(ABORT, 'lease resource identity is immutable'); END;

CREATE TRIGGER artifacts_no_delete BEFORE DELETE ON artifacts
BEGIN SELECT RAISE(ABORT, 'artifact metadata is append-only'); END;
CREATE TRIGGER secret_refs_no_delete BEFORE DELETE ON secret_refs
BEGIN SELECT RAISE(ABORT, 'secret_refs is append-only'); END;
CREATE TRIGGER schedules_no_delete BEFORE DELETE ON schedules
BEGIN SELECT RAISE(ABORT, 'schedule history is append-only'); END;
CREATE TRIGGER plugin_installs_no_delete BEFORE DELETE ON plugin_installs
BEGIN SELECT RAISE(ABORT, 'plugin install history is append-only'); END;
