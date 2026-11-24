-- 0001: núcleo de execução, timeline e entrega transacional.
PRAGMA foreign_keys = ON;

CREATE TABLE meta (
    key           TEXT PRIMARY KEY CHECK(length(key) > 0),
    value_json    TEXT NOT NULL CHECK(json_valid(value_json)),
    updated_at_ms INTEGER NOT NULL CHECK(updated_at_ms >= 0)
);

CREATE TABLE bots (
    bot_id          TEXT PRIMARY KEY
        CHECK(length(bot_id) = 26 AND bot_id NOT GLOB '*[^0123456789ABCDEFGHJKMNPQRSTVWXYZ]*'),
    name            TEXT NOT NULL UNIQUE CHECK(length(name) BETWEEN 1 AND 200),
    role            TEXT CHECK(role IS NULL OR length(role) <= 200),
    provider        TEXT CHECK(provider IS NULL OR length(provider) <= 200),
    workspace       TEXT CHECK(workspace IS NULL OR length(workspace) <= 1024),
    policy_version  TEXT CHECK(policy_version IS NULL OR length(policy_version) <= 128),
    archived_at_ms  INTEGER CHECK(archived_at_ms IS NULL OR archived_at_ms >= 0),
    created_at_ms   INTEGER NOT NULL CHECK(created_at_ms >= 0),
    updated_at_ms   INTEGER NOT NULL CHECK(updated_at_ms >= created_at_ms)
);

CREATE TABLE bot_versions (
    bot_id               TEXT NOT NULL REFERENCES bots(bot_id),
    version              INTEGER NOT NULL CHECK(version > 0),
    spec_json            TEXT NOT NULL CHECK(json_valid(spec_json)),
    spec_hash            TEXT NOT NULL
        CHECK(length(spec_hash) = 64 AND spec_hash NOT GLOB '*[^0-9a-f]*'),
    policy_snapshot_json TEXT NOT NULL CHECK(json_valid(policy_snapshot_json)),
    policy_hash          TEXT NOT NULL
        CHECK(length(policy_hash) = 64 AND policy_hash NOT GLOB '*[^0-9a-f]*'),
    created_at_ms        INTEGER NOT NULL CHECK(created_at_ms >= 0),
    PRIMARY KEY(bot_id, version)
);

CREATE TABLE threads (
    thread_id    TEXT PRIMARY KEY
        CHECK(length(thread_id) = 26 AND thread_id NOT GLOB '*[^0123456789ABCDEFGHJKMNPQRSTVWXYZ]*'),
    bot_id       TEXT NOT NULL REFERENCES bots(bot_id),
    title        TEXT CHECK(title IS NULL OR length(title) <= 500),
    state        TEXT NOT NULL CHECK(state IN ('active', 'archived')),
    created_at_ms INTEGER NOT NULL CHECK(created_at_ms >= 0),
    updated_at_ms INTEGER NOT NULL CHECK(updated_at_ms >= created_at_ms)
);

CREATE TABLE tasks (
    task_id            TEXT PRIMARY KEY
        CHECK(length(task_id) = 26 AND task_id NOT GLOB '*[^0123456789ABCDEFGHJKMNPQRSTVWXYZ]*'),
    bot_id             TEXT NOT NULL REFERENCES bots(bot_id),
    thread_id          TEXT REFERENCES threads(thread_id),
    source             TEXT NOT NULL CHECK(source IN ('cli', 'schedule', 'event', 'retry', 'plugin')),
    kind               TEXT NOT NULL CHECK(length(kind) BETWEEN 1 AND 128),
    payload_json       TEXT NOT NULL CHECK(json_valid(payload_json)),
    payload_hash       TEXT NOT NULL
        CHECK(length(payload_hash) = 64 AND payload_hash NOT GLOB '*[^0-9a-f]*'),
    idempotency_scope  TEXT,
    idempotency_key    TEXT,
    state              TEXT NOT NULL CHECK(state IN ('queued', 'running', 'succeeded', 'failed', 'cancelled')),
    priority           INTEGER NOT NULL DEFAULT 0,
    attempt_count      INTEGER NOT NULL DEFAULT 0 CHECK(attempt_count >= 0),
    next_attempt_at_ms INTEGER CHECK(next_attempt_at_ms IS NULL OR next_attempt_at_ms >= 0),
    created_at_ms      INTEGER NOT NULL CHECK(created_at_ms >= 0),
    updated_at_ms      INTEGER NOT NULL CHECK(updated_at_ms >= created_at_ms),
    CHECK((idempotency_scope IS NULL) = (idempotency_key IS NULL))
);

CREATE TABLE runs (
    run_id                TEXT PRIMARY KEY
        CHECK(length(run_id) = 26 AND run_id NOT GLOB '*[^0123456789ABCDEFGHJKMNPQRSTVWXYZ]*'),
    bot_id                TEXT NOT NULL REFERENCES bots(bot_id),
    bot_version           INTEGER NOT NULL CHECK(bot_version > 0),
    thread_id             TEXT REFERENCES threads(thread_id),
    task_id               TEXT REFERENCES tasks(task_id),
    spec_hash             TEXT NOT NULL
        CHECK(length(spec_hash) = 64 AND spec_hash NOT GLOB '*[^0-9a-f]*'),
    policy_version        TEXT NOT NULL CHECK(length(policy_version) BETWEEN 1 AND 128),
    acceptance_json       TEXT NOT NULL CHECK(json_valid(acceptance_json)),
    desired_state         TEXT NOT NULL CHECK(desired_state IN (
        'queued', 'provisioning', 'starting', 'running', 'waiting_approval',
        'blocked_human', 'needs_review', 'succeeded', 'failed', 'cancelled', 'unknown'
    )),
    observed_state        TEXT NOT NULL CHECK(observed_state IN (
        'queued', 'provisioning', 'starting', 'running', 'waiting_approval',
        'blocked_human', 'needs_review', 'succeeded', 'failed', 'cancelled', 'unknown'
    )),
    attempt_count         INTEGER NOT NULL DEFAULT 0 CHECK(attempt_count >= 0),
    idempotency_scope     TEXT,
    idempotency_key       TEXT,
    request_hash          TEXT NOT NULL
        CHECK(length(request_hash) = 64 AND request_hash NOT GLOB '*[^0-9a-f]*'),
    created_at_ms         INTEGER NOT NULL CHECK(created_at_ms >= 0),
    updated_at_ms         INTEGER NOT NULL CHECK(updated_at_ms >= created_at_ms),
    started_at_ms         INTEGER CHECK(started_at_ms IS NULL OR started_at_ms >= 0),
    finished_at_ms        INTEGER CHECK(finished_at_ms IS NULL OR finished_at_ms >= 0),
    exit_code             INTEGER,
    error_code            TEXT,
    error_message_redacted TEXT CHECK(error_message_redacted IS NULL OR length(error_message_redacted) <= 4096),
    outcome_json          TEXT CHECK(outcome_json IS NULL OR json_valid(outcome_json)),
    FOREIGN KEY(bot_id, bot_version) REFERENCES bot_versions(bot_id, version),
    CHECK((idempotency_scope IS NULL) = (idempotency_key IS NULL)),
    CHECK(finished_at_ms IS NULL OR finished_at_ms >= created_at_ms)
);

CREATE TABLE run_attempts (
    attempt_id       TEXT PRIMARY KEY
        CHECK(length(attempt_id) = 26 AND attempt_id NOT GLOB '*[^0123456789ABCDEFGHJKMNPQRSTVWXYZ]*'),
    run_id           TEXT NOT NULL REFERENCES runs(run_id),
    attempt_no       INTEGER NOT NULL CHECK(attempt_no > 0),
    desired_state    TEXT NOT NULL CHECK(desired_state IN (
        'queued', 'provisioning', 'starting', 'running', 'waiting_approval',
        'blocked_human', 'needs_review', 'succeeded', 'failed', 'cancelled', 'unknown'
    )),
    observed_state   TEXT NOT NULL CHECK(observed_state IN (
        'queued', 'provisioning', 'starting', 'running', 'waiting_approval',
        'blocked_human', 'needs_review', 'succeeded', 'failed', 'cancelled', 'unknown'
    )),
    started_at_ms    INTEGER NOT NULL CHECK(started_at_ms >= 0),
    finished_at_ms   INTEGER CHECK(finished_at_ms IS NULL OR finished_at_ms >= started_at_ms),
    exit_code        INTEGER,
    error_code       TEXT,
    error_message_redacted TEXT CHECK(error_message_redacted IS NULL OR length(error_message_redacted) <= 4096),
    created_at_ms    INTEGER NOT NULL CHECK(created_at_ms >= 0),
    updated_at_ms    INTEGER NOT NULL CHECK(updated_at_ms >= created_at_ms),
    UNIQUE(run_id, attempt_no),
    UNIQUE(run_id, attempt_id)
);

CREATE TABLE terminal_bindings (
    binding_id       TEXT PRIMARY KEY
        CHECK(length(binding_id) = 26 AND binding_id NOT GLOB '*[^0123456789ABCDEFGHJKMNPQRSTVWXYZ]*'),
    attempt_id       TEXT NOT NULL REFERENCES run_attempts(attempt_id),
    core_id          TEXT NOT NULL CHECK(length(core_id) > 0),
    core_instance_id TEXT NOT NULL CHECK(length(core_instance_id) > 0),
    machine_id       TEXT NOT NULL CHECK(length(machine_id) > 0),
    terminal_id      TEXT NOT NULL CHECK(length(terminal_id) > 0),
    labels_json      TEXT NOT NULL CHECK(json_valid(labels_json)),
    observed_status  TEXT NOT NULL CHECK(length(observed_status) BETWEEN 1 AND 128),
    bound_at_ms      INTEGER NOT NULL CHECK(bound_at_ms >= 0),
    released_at_ms   INTEGER CHECK(released_at_ms IS NULL OR released_at_ms >= bound_at_ms),
    UNIQUE(core_id, terminal_id)
);

CREATE TABLE core_cursors (
    core_id             TEXT PRIMARY KEY CHECK(length(core_id) > 0),
    core_instance_id    TEXT NOT NULL CHECK(length(core_instance_id) > 0),
    protocol_generation INTEGER NOT NULL CHECK(protocol_generation > 0),
    last_seq            INTEGER NOT NULL DEFAULT 0 CHECK(last_seq >= 0),
    snapshot_at_ms      INTEGER NOT NULL CHECK(snapshot_at_ms >= 0),
    retired_at_ms       INTEGER CHECK(retired_at_ms IS NULL OR retired_at_ms >= snapshot_at_ms)
);

CREATE TABLE run_events (
    seq               INTEGER PRIMARY KEY AUTOINCREMENT,
    event_id          TEXT NOT NULL UNIQUE
        CHECK(length(event_id) = 26 AND event_id NOT GLOB '*[^0123456789ABCDEFGHJKMNPQRSTVWXYZ]*'),
    run_id            TEXT REFERENCES runs(run_id),
    attempt_id        TEXT REFERENCES run_attempts(attempt_id),
    kind              TEXT NOT NULL CHECK(kind IN ('run_state_changed', 'approval_requested', 'note')),
    payload_json      TEXT NOT NULL CHECK(json_valid(payload_json)),
    payload_hash      TEXT NOT NULL
        CHECK(length(payload_hash) = 64 AND payload_hash NOT GLOB '*[^0-9a-f]*'),
    occurred_at_ms    INTEGER NOT NULL CHECK(occurred_at_ms >= 0),
    actor             TEXT,
    correlation_id    TEXT,
    source            TEXT,
    source_event_id   TEXT,
    core_instance_id  TEXT,
    core_seq          INTEGER CHECK(core_seq IS NULL OR core_seq >= 0),
    CHECK((core_instance_id IS NULL) = (core_seq IS NULL))
);

CREATE TABLE audit_events (
    seq             INTEGER PRIMARY KEY AUTOINCREMENT,
    event_id        TEXT NOT NULL UNIQUE
        CHECK(length(event_id) = 26 AND event_id NOT GLOB '*[^0123456789ABCDEFGHJKMNPQRSTVWXYZ]*'),
    actor           TEXT NOT NULL CHECK(length(actor) > 0),
    action          TEXT NOT NULL CHECK(length(action) BETWEEN 1 AND 200),
    resource_type   TEXT NOT NULL CHECK(length(resource_type) BETWEEN 1 AND 128),
    resource_id     TEXT NOT NULL CHECK(length(resource_id) > 0),
    decision        TEXT NOT NULL CHECK(decision IN ('allowed', 'denied', 'observed')),
    policy_version  TEXT,
    payload_json    TEXT NOT NULL CHECK(json_valid(payload_json)),
    payload_hash    TEXT NOT NULL
        CHECK(length(payload_hash) = 64 AND payload_hash NOT GLOB '*[^0-9a-f]*'),
    correlation_id  TEXT,
    occurred_at_ms  INTEGER NOT NULL CHECK(occurred_at_ms >= 0)
);

CREATE TABLE outbox (
    outbox_id             TEXT PRIMARY KEY
        CHECK(length(outbox_id) = 26 AND outbox_id NOT GLOB '*[^0123456789ABCDEFGHJKMNPQRSTVWXYZ]*'),
    aggregate_type        TEXT NOT NULL CHECK(length(aggregate_type) BETWEEN 1 AND 128),
    aggregate_id          TEXT NOT NULL CHECK(length(aggregate_id) > 0),
    aggregate_seq         INTEGER NOT NULL CHECK(aggregate_seq > 0),
    kind                  TEXT NOT NULL CHECK(length(kind) BETWEEN 1 AND 200),
    event_version         INTEGER NOT NULL CHECK(event_version > 0),
    consumer              TEXT NOT NULL CHECK(length(consumer) BETWEEN 1 AND 128),
    payload_json          TEXT NOT NULL CHECK(json_valid(payload_json)),
    payload_hash          TEXT NOT NULL
        CHECK(length(payload_hash) = 64 AND payload_hash NOT GLOB '*[^0-9a-f]*'),
    idempotency_key       TEXT NOT NULL CHECK(length(idempotency_key) BETWEEN 1 AND 512),
    state                 TEXT NOT NULL CHECK(state IN ('pending', 'inflight', 'unknown', 'delivered', 'dead')),
    attempts              INTEGER NOT NULL DEFAULT 0 CHECK(attempts >= 0),
    available_at_ms       INTEGER NOT NULL CHECK(available_at_ms >= 0),
    lease_owner           TEXT,
    lease_until_ms        INTEGER CHECK(lease_until_ms IS NULL OR lease_until_ms >= 0),
    last_error_code       TEXT,
    last_error_message    TEXT CHECK(last_error_message IS NULL OR length(last_error_message) <= 4096),
    created_at_ms         INTEGER NOT NULL CHECK(created_at_ms >= 0),
    updated_at_ms         INTEGER NOT NULL CHECK(updated_at_ms >= created_at_ms),
    delivered_at_ms       INTEGER CHECK(delivered_at_ms IS NULL OR delivered_at_ms >= created_at_ms),
    UNIQUE(consumer, idempotency_key),
    UNIQUE(aggregate_type, aggregate_id, aggregate_seq),
    CHECK((state = 'delivered') = (delivered_at_ms IS NOT NULL)),
    CHECK(state <> 'inflight' OR (lease_owner IS NOT NULL AND lease_until_ms IS NOT NULL))
);

CREATE TABLE command_receipts (
    scope          TEXT NOT NULL CHECK(length(scope) > 0),
    key            TEXT NOT NULL CHECK(length(key) > 0),
    request_hash   TEXT NOT NULL
        CHECK(length(request_hash) = 64 AND request_hash NOT GLOB '*[^0-9a-f]*'),
    resource_type  TEXT NOT NULL CHECK(length(resource_type) > 0),
    resource_id    TEXT NOT NULL CHECK(length(resource_id) > 0),
    result_json    TEXT NOT NULL CHECK(json_valid(result_json)),
    created_at_ms  INTEGER NOT NULL CHECK(created_at_ms >= 0),
    PRIMARY KEY(scope, key)
);

CREATE TABLE effect_receipts (
    consumer       TEXT NOT NULL CHECK(length(consumer) > 0),
    key            TEXT NOT NULL CHECK(length(key) > 0),
    request_hash   TEXT NOT NULL
        CHECK(length(request_hash) = 64 AND request_hash NOT GLOB '*[^0-9a-f]*'),
    response_json  TEXT NOT NULL CHECK(json_valid(response_json)),
    completed_at_ms INTEGER NOT NULL CHECK(completed_at_ms >= 0),
    PRIMARY KEY(consumer, key)
);

CREATE UNIQUE INDEX runs_one_nonterminal_per_bot
    ON runs(bot_id)
    WHERE desired_state NOT IN ('succeeded', 'failed', 'cancelled');
CREATE UNIQUE INDEX runs_idempotency
    ON runs(idempotency_scope, idempotency_key)
    WHERE idempotency_scope IS NOT NULL;
CREATE INDEX runs_bot_created ON runs(bot_id, created_at_ms DESC);
CREATE INDEX runs_state_created ON runs(desired_state, created_at_ms DESC);
CREATE INDEX run_events_run_seq ON run_events(run_id, seq);
CREATE INDEX run_events_occurred ON run_events(occurred_at_ms, seq);
CREATE UNIQUE INDEX run_events_source_event
    ON run_events(source_event_id) WHERE source_event_id IS NOT NULL;
CREATE UNIQUE INDEX run_events_core_seq
    ON run_events(core_instance_id, core_seq) WHERE core_instance_id IS NOT NULL;
CREATE INDEX audit_events_resource ON audit_events(resource_type, resource_id, seq);
CREATE INDEX outbox_dispatch ON outbox(state, available_at_ms, created_at_ms);
CREATE INDEX outbox_aggregate ON outbox(aggregate_type, aggregate_id, aggregate_seq);
CREATE INDEX tasks_dispatch ON tasks(state, priority DESC, created_at_ms);
CREATE INDEX terminal_bindings_attempt ON terminal_bindings(attempt_id, bound_at_ms);
CREATE UNIQUE INDEX terminal_bindings_one_active_attempt
    ON terminal_bindings(attempt_id) WHERE released_at_ms IS NULL;
CREATE UNIQUE INDEX core_cursors_one_active
    ON core_cursors(core_id) WHERE retired_at_ms IS NULL;

CREATE TRIGGER bots_no_delete BEFORE DELETE ON bots
BEGIN SELECT RAISE(ABORT, 'bots is append-only'); END;
CREATE TRIGGER bot_versions_no_update BEFORE UPDATE ON bot_versions
BEGIN SELECT RAISE(ABORT, 'bot_versions is immutable'); END;
CREATE TRIGGER bot_versions_no_delete BEFORE DELETE ON bot_versions
BEGIN SELECT RAISE(ABORT, 'bot_versions is immutable'); END;
CREATE TRIGGER runs_no_delete BEFORE DELETE ON runs
BEGIN SELECT RAISE(ABORT, 'runs is append-only'); END;
CREATE TRIGGER runs_terminal_state_immutable
BEFORE UPDATE OF desired_state ON runs
WHEN OLD.desired_state IN ('succeeded', 'failed', 'cancelled')
     AND NEW.desired_state <> OLD.desired_state
BEGIN SELECT RAISE(ABORT, 'terminal run state is immutable'); END;
CREATE TRIGGER run_events_no_update BEFORE UPDATE ON run_events
BEGIN SELECT RAISE(ABORT, 'run_events is append-only'); END;
CREATE TRIGGER run_events_no_delete BEFORE DELETE ON run_events
BEGIN SELECT RAISE(ABORT, 'run_events is append-only'); END;
CREATE TRIGGER audit_events_no_update BEFORE UPDATE ON audit_events
BEGIN SELECT RAISE(ABORT, 'audit_events is append-only'); END;
CREATE TRIGGER audit_events_no_delete BEFORE DELETE ON audit_events
BEGIN SELECT RAISE(ABORT, 'audit_events is append-only'); END;
CREATE TRIGGER command_receipts_no_update BEFORE UPDATE ON command_receipts
BEGIN SELECT RAISE(ABORT, 'command_receipts is immutable'); END;
CREATE TRIGGER command_receipts_no_delete BEFORE DELETE ON command_receipts
BEGIN SELECT RAISE(ABORT, 'command_receipts is immutable'); END;
CREATE TRIGGER effect_receipts_no_update BEFORE UPDATE ON effect_receipts
BEGIN SELECT RAISE(ABORT, 'effect_receipts is immutable'); END;
CREATE TRIGGER effect_receipts_no_delete BEFORE DELETE ON effect_receipts
BEGIN SELECT RAISE(ABORT, 'effect_receipts is immutable'); END;
CREATE TRIGGER outbox_no_delete BEFORE DELETE ON outbox
BEGIN SELECT RAISE(ABORT, 'outbox history is append-only'); END;
