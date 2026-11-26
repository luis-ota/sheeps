-- 0006: nonsecret account registry, scoped quota observations, reservations,
-- deterministic routes, durable capacity waits, and immutable routing audit.

CREATE TABLE account_identity (
    account_id TEXT PRIMARY KEY,
    engine TEXT NOT NULL,
    provider TEXT NOT NULL,
    label TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('pending_login', 'ready', 'needs_auth', 'disabled', 'removed')),
    priority INTEGER NOT NULL DEFAULT 0,
    generation INTEGER NOT NULL DEFAULT 1 CHECK (generation > 0),
    distinct_subject_status TEXT NOT NULL DEFAULT 'unknown'
        CHECK (distinct_subject_status IN ('confirmed', 'suspected_duplicate', 'unknown')),
    subject_hmac TEXT,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    removed_at_ms INTEGER,
    CHECK ((state = 'removed') = (removed_at_ms IS NOT NULL))
);

CREATE INDEX account_identity_pool ON account_identity(engine, provider, state, priority, account_id);
CREATE INDEX account_identity_subject ON account_identity(engine, provider, subject_hmac);

CREATE TRIGGER account_identity_removal_is_tombstone
BEFORE UPDATE ON account_identity
WHEN OLD.removed_at_ms IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'removed account is a tombstone');
END;

CREATE TRIGGER account_identity_generation_only_increases
BEFORE UPDATE ON account_identity
WHEN NEW.generation < OLD.generation
BEGIN
    SELECT RAISE(ABORT, 'account generation cannot decrease');
END;

CREATE TABLE engine_binding (
    account_id TEXT PRIMARY KEY REFERENCES account_identity(account_id),
    cli_version TEXT NOT NULL,
    protocol_version TEXT NOT NULL,
    credential_ref TEXT NOT NULL UNIQUE,
    engine_home TEXT NOT NULL UNIQUE,
    endpoint_scope TEXT NOT NULL,
    credential_generation INTEGER NOT NULL DEFAULT 1 CHECK (credential_generation > 0),
    capabilities_json TEXT NOT NULL,
    continuity_mode TEXT NOT NULL DEFAULT 'opaque_cli'
        CHECK (continuity_mode IN ('opaque_cli', 'native_resume', 'portable_checkpoint', 'new_thread')),
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE account_pool (
    pool_id TEXT PRIMARY KEY,
    engine TEXT NOT NULL,
    provider TEXT NOT NULL,
    policy_version TEXT NOT NULL,
    selection_cycle INTEGER NOT NULL DEFAULT 0 CHECK (selection_cycle >= 0),
    generation INTEGER NOT NULL DEFAULT 1 CHECK (generation > 0),
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    UNIQUE (engine, provider)
);

CREATE TABLE pool_membership (
    pool_id TEXT NOT NULL REFERENCES account_pool(pool_id),
    account_id TEXT NOT NULL REFERENCES account_identity(account_id),
    priority INTEGER NOT NULL DEFAULT 0,
    max_concurrency INTEGER NOT NULL DEFAULT 1 CHECK (max_concurrency > 0),
    workspace_scopes_json TEXT NOT NULL,
    quota_scopes_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (pool_id, account_id)
);

CREATE INDEX pool_membership_account ON pool_membership(account_id);

CREATE TABLE quota_window (
    window_id TEXT PRIMARY KEY,
    account_id TEXT NOT NULL REFERENCES account_identity(account_id),
    scope_key TEXT NOT NULL,
    limit_id TEXT NOT NULL,
    dimension TEXT NOT NULL,
    model_family TEXT,
    used_percent REAL,
    reset_at_ms INTEGER,
    not_before_ms INTEGER,
    source TEXT NOT NULL,
    confidence TEXT NOT NULL,
    blocking INTEGER NOT NULL DEFAULT 0 CHECK (blocking IN (0, 1)),
    observed_at_ms INTEGER NOT NULL,
    expires_at_ms INTEGER,
    revision INTEGER NOT NULL DEFAULT 1 CHECK (revision > 0),
    UNIQUE (account_id, scope_key, limit_id, dimension)
);

CREATE INDEX quota_window_account ON quota_window(account_id, observed_at_ms DESC);
CREATE INDEX quota_window_scope ON quota_window(scope_key, model_family, blocking);

CREATE TABLE account_lease (
    lease_id TEXT PRIMARY KEY,
    account_id TEXT NOT NULL REFERENCES account_identity(account_id),
    run_id TEXT NOT NULL,
    attempt_id TEXT,
    owner TEXT NOT NULL,
    fencing_token INTEGER NOT NULL CHECK (fencing_token > 0),
    reserved_concurrency INTEGER NOT NULL DEFAULT 1 CHECK (reserved_concurrency > 0),
    reserved_tokens INTEGER NOT NULL DEFAULT 0 CHECK (reserved_tokens >= 0),
    reserved_spend_micros INTEGER NOT NULL DEFAULT 0 CHECK (reserved_spend_micros >= 0),
    acquired_at_ms INTEGER NOT NULL,
    expires_at_ms INTEGER NOT NULL,
    heartbeat_at_ms INTEGER NOT NULL,
    released_at_ms INTEGER
);

CREATE INDEX account_lease_active ON account_lease(account_id, acquired_at_ms)
WHERE released_at_ms IS NULL;
CREATE UNIQUE INDEX account_lease_one_active_run ON account_lease(run_id)
WHERE released_at_ms IS NULL;

CREATE TABLE route_selection (
    route_id TEXT PRIMARY KEY,
    run_id TEXT NOT NULL,
    attempt_id TEXT,
    pool_id TEXT NOT NULL REFERENCES account_pool(pool_id),
    account_id TEXT NOT NULL REFERENCES account_identity(account_id),
    lease_id TEXT NOT NULL REFERENCES account_lease(lease_id),
    model TEXT NOT NULL,
    model_family TEXT,
    tier TEXT,
    workspace TEXT NOT NULL,
    continuity_mode TEXT NOT NULL,
    route_generation INTEGER NOT NULL,
    selection_cycle INTEGER NOT NULL,
    created_at_ms INTEGER NOT NULL
);

CREATE INDEX route_selection_run ON route_selection(run_id, created_at_ms DESC);

CREATE TABLE wait_ticket (
    ticket_id TEXT PRIMARY KEY,
    run_id TEXT NOT NULL,
    step_id TEXT NOT NULL,
    pool_id TEXT NOT NULL REFERENCES account_pool(pool_id),
    reason TEXT NOT NULL CHECK (reason IN ('capacity', 'authentication', 'billing', 'blocked_resume', 'required_account', 'configuration')),
    state TEXT NOT NULL CHECK (state IN ('waiting', 'paused', 'cancelled', 'admitted', 'blocked')),
    candidate_accounts_json TEXT NOT NULL,
    request_json TEXT NOT NULL,
    wake_at_ms INTEGER,
    queue_priority INTEGER NOT NULL DEFAULT 0,
    queued_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    generation INTEGER NOT NULL DEFAULT 1 CHECK (generation > 0),
    probe_count INTEGER NOT NULL DEFAULT 0 CHECK (probe_count >= 0),
    admitted_route_id TEXT REFERENCES route_selection(route_id),
    UNIQUE (run_id, step_id)
);

CREATE INDEX wait_ticket_due ON wait_ticket(state, wake_at_ms, queued_at_ms, ticket_id);
CREATE INDEX wait_ticket_pool ON wait_ticket(pool_id, state, queued_at_ms);

CREATE TABLE pool_wait_state (
    pool_id TEXT PRIMARY KEY REFERENCES account_pool(pool_id),
    eligibility_class TEXT NOT NULL,
    generation INTEGER NOT NULL DEFAULT 1 CHECK (generation > 0),
    next_check_at_ms INTEGER,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE routing_probe_lease (
    scope_key TEXT PRIMARY KEY,
    owner TEXT NOT NULL,
    generation INTEGER NOT NULL CHECK (generation > 0),
    acquired_at_ms INTEGER NOT NULL,
    expires_at_ms INTEGER NOT NULL
);

CREATE TABLE routing_event (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    routing_event_id TEXT NOT NULL UNIQUE,
    account_id TEXT REFERENCES account_identity(account_id),
    pool_id TEXT REFERENCES account_pool(pool_id),
    run_id TEXT,
    ticket_id TEXT REFERENCES wait_ticket(ticket_id),
    kind TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    payload_hash TEXT NOT NULL,
    occurred_at_ms INTEGER NOT NULL
);

CREATE INDEX routing_event_account ON routing_event(account_id, seq DESC);
CREATE INDEX routing_event_pool ON routing_event(pool_id, seq DESC);
CREATE INDEX routing_event_run ON routing_event(run_id, seq DESC);

CREATE TRIGGER routing_event_is_append_only
BEFORE UPDATE ON routing_event
BEGIN
    SELECT RAISE(ABORT, 'routing audit is append-only');
END;

CREATE TRIGGER routing_event_cannot_be_deleted
BEFORE DELETE ON routing_event
BEGIN
    SELECT RAISE(ABORT, 'routing audit is append-only');
END;
