-- 0004: chat domain — sessions, timeline, turns, durable delivery queue and gates.
--
-- The run-oriented `approvals` and `audit_events` tables already exist and keep
-- their meaning; chat decisions live in `chat_approvals` / `grants` and the
-- hash-chained chat trail lives in `chat_audit`. Nothing here references the
-- terminal screen: `unknown` is a stored, visible state.
PRAGMA foreign_keys = ON;

CREATE TABLE chat_sessions (
    id                   TEXT PRIMARY KEY
        CHECK(length(id) = 31 AND substr(id, 1, 5) = 'sess_'),
    flock_id             TEXT NOT NULL CHECK(length(flock_id) BETWEEN 1 AND 128),
    bot_id               TEXT NOT NULL CHECK(length(bot_id) BETWEEN 1 AND 200),
    title                TEXT NOT NULL CHECK(length(title) BETWEEN 1 AND 200),
    state                TEXT NOT NULL CHECK(state IN (
        'ready', 'working', 'gate', 'queued', 'paused', 'disconnected', 'unknown', 'archived'
    )),
    paused               INTEGER NOT NULL DEFAULT 0 CHECK(paused IN (0, 1)),
    connection           TEXT NOT NULL DEFAULT 'ok' CHECK(connection IN ('ok', 'disconnected', 'unknown')),
    adapter_id           TEXT NOT NULL CHECK(length(adapter_id) BETWEEN 1 AND 200),
    terminal_binding_json TEXT CHECK(terminal_binding_json IS NULL OR json_valid(terminal_binding_json)),
    terminal_generation  INTEGER NOT NULL DEFAULT 0 CHECK(terminal_generation >= 0),
    last_seq             INTEGER NOT NULL DEFAULT 0 CHECK(last_seq >= 0),
    created_at_ms        INTEGER NOT NULL CHECK(created_at_ms >= 0),
    updated_at_ms        INTEGER NOT NULL CHECK(updated_at_ms >= created_at_ms),
    archived_at_ms       INTEGER CHECK(archived_at_ms IS NULL OR archived_at_ms >= created_at_ms)
);

CREATE TABLE messages (
    id           TEXT PRIMARY KEY
        CHECK(length(id) = 30 AND substr(id, 1, 4) = 'msg_'),
    session_id   TEXT NOT NULL REFERENCES chat_sessions(id),
    seq          INTEGER NOT NULL CHECK(seq > 0),
    turn_id      TEXT,
    origin       TEXT NOT NULL CHECK(origin IN ('human', 'sheep', 'system', 'sheep_to_sheep')),
    author_id    TEXT CHECK(author_id IS NULL OR length(author_id) BETWEEN 1 AND 200),
    reply_to     TEXT,
    origin_json  TEXT NOT NULL CHECK(json_valid(origin_json)),
    created_at_ms INTEGER NOT NULL CHECK(created_at_ms >= 0),
    UNIQUE(session_id, seq)
);

CREATE TABLE message_parts (
    id           TEXT PRIMARY KEY
        CHECK(length(id) = 31 AND substr(id, 1, 5) = 'part_'),
    message_id   TEXT NOT NULL REFERENCES messages(id),
    ordinal      INTEGER NOT NULL CHECK(ordinal >= 0),
    kind         TEXT NOT NULL CHECK(kind IN ('text', 'action', 'artifact', 'system', 'reasoning')),
    payload_json TEXT NOT NULL CHECK(json_valid(payload_json)),
    UNIQUE(message_id, ordinal)
);

CREATE TABLE turns (
    id                  TEXT PRIMARY KEY
        CHECK(length(id) = 31 AND substr(id, 1, 5) = 'turn_'),
    session_id          TEXT NOT NULL REFERENCES chat_sessions(id),
    request_message_id  TEXT NOT NULL REFERENCES messages(id),
    queue_item_id       TEXT NOT NULL,
    attempt             INTEGER NOT NULL DEFAULT 1 CHECK(attempt > 0),
    state               TEXT NOT NULL CHECK(state IN (
        'pending', 'running', 'waiting_human', 'succeeded', 'failed', 'cancelled', 'unknown'
    )),
    nonce               TEXT NOT NULL CHECK(length(nonce) BETWEEN 1 AND 128),
    started_at_ms       INTEGER CHECK(started_at_ms IS NULL OR started_at_ms >= 0),
    ended_at_ms         INTEGER CHECK(ended_at_ms IS NULL OR ended_at_ms >= started_at_ms),
    exit_code           INTEGER,
    error_class         TEXT CHECK(error_class IS NULL OR length(error_class) <= 128),
    ack_evidence_json   TEXT CHECK(ack_evidence_json IS NULL OR json_valid(ack_evidence_json)),
    created_at_ms       INTEGER NOT NULL CHECK(created_at_ms >= 0),
    UNIQUE(queue_item_id)
);

CREATE TABLE queue_items (
    id                  TEXT PRIMARY KEY
        CHECK(length(id) = 29 AND substr(id, 1, 3) = 'qi_'),
    session_id          TEXT NOT NULL REFERENCES chat_sessions(id),
    seq                 INTEGER NOT NULL CHECK(seq > 0),
    state               TEXT NOT NULL CHECK(state IN (
        'created', 'queued', 'dispatching', 'dispatched', 'acked', 'failed', 'unknown', 'cancelled'
    )),
    body                TEXT NOT NULL CHECK(length(body) BETWEEN 1 AND 65536),
    attachments_json    TEXT CHECK(attachments_json IS NULL OR json_valid(attachments_json)),
    created_at_ms       INTEGER NOT NULL CHECK(created_at_ms >= 0),
    updated_at_ms       INTEGER NOT NULL CHECK(updated_at_ms >= created_at_ms),
    dispatch_attempts   INTEGER NOT NULL DEFAULT 0 CHECK(dispatch_attempts >= 0),
    dispatched_at_ms    INTEGER CHECK(dispatched_at_ms IS NULL OR dispatched_at_ms >= 0),
    acked_at_ms         INTEGER CHECK(acked_at_ms IS NULL OR acked_at_ms >= 0),
    ack_deadline_at_ms  INTEGER CHECK(ack_deadline_at_ms IS NULL OR ack_deadline_at_ms >= 0),
    ack_evidence_json   TEXT CHECK(ack_evidence_json IS NULL OR json_valid(ack_evidence_json)),
    cancel_requested_at_ms INTEGER CHECK(cancel_requested_at_ms IS NULL OR cancel_requested_at_ms >= 0),
    retry_of            TEXT REFERENCES queue_items(id),
    nonce               TEXT CHECK(nonce IS NULL OR length(nonce) BETWEEN 1 AND 128),
    UNIQUE(session_id, seq),
    CHECK(state <> 'acked' OR ack_evidence_json IS NOT NULL),
    CHECK(state <> 'queued' OR dispatched_at_ms IS NULL)
);

CREATE TABLE chat_approvals (
    id                  TEXT PRIMARY KEY
        CHECK(length(id) = 31 AND substr(id, 1, 5) = 'appr_'),
    session_id          TEXT NOT NULL REFERENCES chat_sessions(id),
    turn_id             TEXT REFERENCES turns(id),
    action_kind         TEXT NOT NULL CHECK(length(action_kind) BETWEEN 1 AND 64),
    command_json        TEXT NOT NULL CHECK(json_valid(command_json)),
    command_hash        TEXT NOT NULL
        CHECK(length(command_hash) = 64 AND command_hash NOT GLOB '*[^0-9a-f]*'),
    risk_class          TEXT NOT NULL CHECK(risk_class IN (
        'read', 'write', 'network', 'execute', 'destructive'
    )),
    affected_paths_json TEXT NOT NULL CHECK(json_valid(affected_paths_json)),
    reason              TEXT CHECK(reason IS NULL OR length(reason) <= 4096),
    policy_version      TEXT NOT NULL CHECK(length(policy_version) BETWEEN 1 AND 128),
    state               TEXT NOT NULL CHECK(state IN (
        'pending', 'approved', 'denied', 'expired', 'superseded', 'cancelled'
    )),
    scope               TEXT CHECK(scope IS NULL OR scope IN ('once', 'turn', 'flock')),
    requested_at_ms     INTEGER NOT NULL CHECK(requested_at_ms >= 0),
    expires_at_ms       INTEGER NOT NULL CHECK(expires_at_ms >= requested_at_ms),
    decided_at_ms       INTEGER CHECK(decided_at_ms IS NULL OR decided_at_ms >= requested_at_ms),
    decided_by          TEXT CHECK(decided_by IS NULL OR length(decided_by) BETWEEN 1 AND 200),
    decision_note       TEXT CHECK(decision_note IS NULL OR length(decision_note) <= 4096),
    CHECK(state = 'pending' OR decided_at_ms IS NOT NULL),
    CHECK(state <> 'approved' OR scope IS NOT NULL)
);

CREATE TABLE grants (
    id           TEXT PRIMARY KEY
        CHECK(length(id) = 30 AND substr(id, 1, 4) = 'grt_'),
    flock_id     TEXT NOT NULL CHECK(length(flock_id) BETWEEN 1 AND 128),
    session_id   TEXT REFERENCES chat_sessions(id),
    approval_id  TEXT NOT NULL REFERENCES chat_approvals(id),
    scope        TEXT NOT NULL CHECK(scope IN ('once', 'turn', 'flock')),
    command_hash TEXT NOT NULL
        CHECK(length(command_hash) = 64 AND command_hash NOT GLOB '*[^0-9a-f]*'),
    paths_json   TEXT NOT NULL CHECK(json_valid(paths_json)),
    issued_by    TEXT NOT NULL CHECK(length(issued_by) BETWEEN 1 AND 200),
    issued_at_ms INTEGER NOT NULL CHECK(issued_at_ms >= 0),
    expires_at_ms INTEGER NOT NULL CHECK(expires_at_ms >= issued_at_ms),
    revoked_at_ms INTEGER CHECK(revoked_at_ms IS NULL OR revoked_at_ms >= issued_at_ms),
    used_at_ms  INTEGER CHECK(used_at_ms IS NULL OR used_at_ms >= issued_at_ms),
    used_turn_id TEXT REFERENCES turns(id),
    CHECK((used_at_ms IS NULL) = (used_turn_id IS NULL))
);

CREATE TABLE session_events (
    id           TEXT PRIMARY KEY
        CHECK(length(id) = 30 AND substr(id, 1, 4) = 'evt_'),
    session_id   TEXT NOT NULL REFERENCES chat_sessions(id),
    seq          INTEGER NOT NULL CHECK(seq > 0),
    kind         TEXT NOT NULL CHECK(length(kind) BETWEEN 1 AND 64),
    payload_json TEXT NOT NULL CHECK(json_valid(payload_json)),
    created_at_ms INTEGER NOT NULL CHECK(created_at_ms >= 0),
    UNIQUE(session_id, seq)
);

-- Chat audit is separate from run audit because it is hash-chained and uses
-- ids-only subjects. Never stores prompt text, file content or terminal output.
CREATE TABLE chat_audit (
    id           TEXT PRIMARY KEY
        CHECK(length(id) = 30 AND substr(id, 1, 4) = 'aud_'),
    at_ms        INTEGER NOT NULL CHECK(at_ms >= 0),
    actor_kind   TEXT NOT NULL CHECK(actor_kind IN ('human', 'system', 'adapter', 'sheep')),
    actor_id     TEXT CHECK(actor_id IS NULL OR length(actor_id) <= 200),
    kind         TEXT NOT NULL CHECK(length(kind) BETWEEN 1 AND 64),
    subject_json TEXT NOT NULL CHECK(json_valid(subject_json)),
    prev_hash    TEXT NOT NULL
        CHECK(length(prev_hash) = 64 AND prev_hash NOT GLOB '*[^0-9a-f]*'),
    hash         TEXT NOT NULL UNIQUE
        CHECK(length(hash) = 64 AND hash NOT GLOB '*[^0-9a-f]*')
);

CREATE TABLE adapter_manifests (
    adapter_id      TEXT NOT NULL,
    adapter_version TEXT NOT NULL,
    manifest_json   TEXT NOT NULL CHECK(json_valid(manifest_json)),
    manifest_hash   TEXT NOT NULL
        CHECK(length(manifest_hash) = 64 AND manifest_hash NOT GLOB '*[^0-9a-f]*'),
    fetched_at_ms   INTEGER NOT NULL CHECK(fetched_at_ms >= 0),
    PRIMARY KEY(adapter_id, adapter_version)
);

CREATE TABLE event_cursors (
    session_id     TEXT PRIMARY KEY REFERENCES chat_sessions(id),
    core_id        TEXT NOT NULL,
    last_core_seq  INTEGER NOT NULL DEFAULT 0 CHECK(last_core_seq >= 0)
);

CREATE TABLE drafts (
    session_id   TEXT PRIMARY KEY REFERENCES chat_sessions(id),
    body         TEXT NOT NULL CHECK(length(body) <= 65536),
    cursor       INTEGER NOT NULL DEFAULT 0 CHECK(cursor >= 0),
    updated_at_ms INTEGER NOT NULL CHECK(updated_at_ms >= 0)
);

CREATE INDEX chat_sessions_list ON chat_sessions(flock_id, updated_at_ms DESC);
CREATE INDEX messages_page ON messages(session_id, seq);
CREATE INDEX message_parts_message ON message_parts(message_id, ordinal);
CREATE INDEX turns_session ON turns(session_id, created_at_ms);
CREATE UNIQUE INDEX turns_one_open_per_session
    ON turns(session_id) WHERE state IN ('pending', 'running', 'waiting_human');
CREATE INDEX queue_page ON queue_items(session_id, seq);
CREATE UNIQUE INDEX queue_one_inflight_per_session
    ON queue_items(session_id) WHERE state IN ('dispatching', 'dispatched');
CREATE INDEX queue_dispatch ON queue_items(state, seq);
CREATE INDEX chat_approvals_expiry ON chat_approvals(state, expires_at_ms);
CREATE INDEX grants_active ON grants(session_id, command_hash, expires_at_ms);
CREATE INDEX session_events_page ON session_events(session_id, seq);
CREATE INDEX chat_audit_time ON chat_audit(at_ms);
CREATE INDEX drafts_updated ON drafts(updated_at_ms);

CREATE TRIGGER messages_immutable
BEFORE UPDATE OF session_id, seq, origin, created_at_ms ON messages
BEGIN SELECT RAISE(ABORT, 'message identity is immutable'); END;

CREATE TRIGGER messages_no_delete BEFORE DELETE ON messages
BEGIN SELECT RAISE(ABORT, 'messages are append-only'); END;

CREATE TRIGGER queue_terminal_immutable
BEFORE UPDATE OF state ON queue_items
WHEN OLD.state IN ('acked', 'failed', 'cancelled') AND NEW.state <> OLD.state
BEGIN SELECT RAISE(ABORT, 'terminal delivery state is final'); END;

CREATE TRIGGER queue_unknown_monotonic
BEFORE UPDATE OF state ON queue_items
WHEN OLD.state = 'unknown' AND NEW.state NOT IN ('unknown', 'acked', 'failed')
BEGIN SELECT RAISE(ABORT, 'unknown can only become acked or failed'); END;

CREATE TRIGGER chat_approvals_decision_monotonic
BEFORE UPDATE OF state ON chat_approvals
WHEN OLD.state <> 'pending' AND NEW.state <> OLD.state
BEGIN SELECT RAISE(ABORT, 'approval decisions never return to pending'); END;

CREATE TRIGGER grants_no_delete BEFORE DELETE ON grants
BEGIN SELECT RAISE(ABORT, 'grant history is append-only'); END;

CREATE TRIGGER chat_audit_no_delete BEFORE DELETE ON chat_audit
BEGIN SELECT RAISE(ABORT, 'chat audit is append-only'); END;

CREATE TRIGGER chat_audit_no_update BEFORE UPDATE ON chat_audit
BEGIN SELECT RAISE(ABORT, 'chat audit is append-only'); END;

CREATE TRIGGER session_events_no_delete BEFORE DELETE ON session_events
BEGIN SELECT RAISE(ABORT, 'session events are append-only'); END;
