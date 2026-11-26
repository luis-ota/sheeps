//! Durable schema of the automation edge.
//!
//! The tables use the domain prefix (`webhook_deliveries`, `work_items`,
//! `schedule_occurrences`, `wake_requests`, `automation_*`) and live in the
//! canonical coordinator database through migration 0008 of `sheeps-store`.
//! This in-memory copy is used only by the edge's contract tests; production
//! startup applies the migration once on the single writer connection. The
//! domain tables (`runs`, `approvals`, `outbox`, `audit_events`) are never
//! duplicated here.

pub(crate) const SCHEMA: &str = r#"
PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS webhook_deliveries (
    delivery_id      TEXT PRIMARY KEY CHECK(length(delivery_id) > 0),
    hook_id          TEXT NOT NULL CHECK(length(hook_id) > 0),
    workspace_id     TEXT NOT NULL CHECK(length(workspace_id) > 0),
    event            TEXT NOT NULL CHECK(length(event) > 0),
    idempotency_key  TEXT NOT NULL CHECK(length(idempotency_key) BETWEEN 1 AND 200),
    body_sha256      TEXT NOT NULL
        CHECK(length(body_sha256) = 64 AND body_sha256 NOT GLOB '*[^0-9a-f]*'),
    body_len         INTEGER NOT NULL CHECK(body_len >= 0),
    received_at_ms   INTEGER NOT NULL CHECK(received_at_ms >= 0),
    expires_at_ms    INTEGER NOT NULL CHECK(expires_at_ms >= received_at_ms),
    status           TEXT NOT NULL CHECK(status IN (
        'accepted', 'queued', 'running', 'succeeded', 'failed',
        'filtered_out', 'rejected'
    )),
    work_item_id     TEXT,
    run_id           TEXT,
    UNIQUE(hook_id, idempotency_key)
);

CREATE TABLE IF NOT EXISTS work_items (
    work_item_id        TEXT PRIMARY KEY CHECK(length(work_item_id) > 0),
    workspace_id        TEXT NOT NULL CHECK(length(workspace_id) > 0),
    automation_id       TEXT NOT NULL CHECK(length(automation_id) > 0),
    kind                TEXT NOT NULL CHECK(length(kind) > 0),
    priority            INTEGER NOT NULL CHECK(priority BETWEEN 0 AND 2),
    dedupe_key          TEXT NOT NULL CHECK(length(dedupe_key) BETWEEN 1 AND 512),
    state               TEXT NOT NULL CHECK(state IN (
        'queued', 'claimed', 'running', 'blocked',
        'succeeded', 'failed', 'cancelled'
    )),
    available_at_ms     INTEGER NOT NULL CHECK(available_at_ms >= 0),
    start_deadline_at_ms INTEGER CHECK(start_deadline_at_ms IS NULL OR start_deadline_at_ms >= 0),
    deadline_at_ms      INTEGER CHECK(deadline_at_ms IS NULL OR deadline_at_ms >= 0),
    attempt             INTEGER NOT NULL DEFAULT 0 CHECK(attempt >= 0),
    max_attempts        INTEGER NOT NULL DEFAULT 3 CHECK(max_attempts > 0),
    lease_owner         TEXT,
    lease_until_ms      INTEGER CHECK(lease_until_ms IS NULL OR lease_until_ms >= 0),
    fencing_token       INTEGER NOT NULL DEFAULT 0 CHECK(fencing_token >= 0),
    payload_json        TEXT NOT NULL CHECK(json_valid(payload_json)),
    approval_id         TEXT,
    last_error          TEXT CHECK(last_error IS NULL OR length(last_error) <= 500),
    created_at_ms       INTEGER NOT NULL CHECK(created_at_ms >= 0),
    updated_at_ms       INTEGER NOT NULL CHECK(updated_at_ms >= created_at_ms),
    CHECK(state NOT IN ('claimed', 'running')
          OR (lease_owner IS NOT NULL AND lease_until_ms IS NOT NULL))
);

CREATE UNIQUE INDEX IF NOT EXISTS work_items_active_dedupe
    ON work_items(workspace_id, dedupe_key)
    WHERE state IN ('queued', 'claimed', 'running', 'blocked');

CREATE INDEX IF NOT EXISTS work_items_claimable
    ON work_items(workspace_id, priority DESC, available_at_ms, work_item_id)
    WHERE state = 'queued';

CREATE INDEX IF NOT EXISTS work_items_automation
    ON work_items(workspace_id, automation_id, state);

CREATE TABLE IF NOT EXISTS automation_schedules (
    schedule_id          TEXT PRIMARY KEY CHECK(length(schedule_id) > 0),
    workspace_id         TEXT NOT NULL CHECK(length(workspace_id) > 0),
    automation_id        TEXT NOT NULL CHECK(length(automation_id) > 0),
    cron                 TEXT NOT NULL CHECK(length(cron) BETWEEN 1 AND 512),
    timezone             TEXT NOT NULL CHECK(timezone = 'UTC'),
    next_fire_at_ms      INTEGER NOT NULL CHECK(next_fire_at_ms >= 0),
    last_fire_at_ms      INTEGER CHECK(last_fire_at_ms IS NULL OR last_fire_at_ms >= 0),
    catch_up             TEXT NOT NULL CHECK(catch_up IN ('skip', 'run_once')),
    overlap_policy       TEXT NOT NULL CHECK(overlap_policy IN ('skip', 'queue', 'coalesce')),
    max_catch_up_age_ms  INTEGER NOT NULL CHECK(max_catch_up_age_ms >= 0),
    enabled              INTEGER NOT NULL CHECK(enabled IN (0, 1)),
    created_at_ms        INTEGER NOT NULL CHECK(created_at_ms >= 0),
    updated_at_ms        INTEGER NOT NULL CHECK(updated_at_ms >= created_at_ms),
    UNIQUE(workspace_id, automation_id)
);

CREATE TABLE IF NOT EXISTS schedule_occurrences (
    schedule_id         TEXT NOT NULL REFERENCES automation_schedules(schedule_id),
    scheduled_for_ms    INTEGER NOT NULL CHECK(scheduled_for_ms >= 0),
    state               TEXT NOT NULL CHECK(state IN (
        'queued', 'running', 'blocked',
        'ran', 'failed', 'missed', 'skipped', 'superseded'
    )),
    reason_code         TEXT,
    starts              INTEGER NOT NULL DEFAULT 0 CHECK(starts >= 0),
    first_started_at_ms INTEGER CHECK(first_started_at_ms IS NULL OR first_started_at_ms >= 0),
    work_item_id        TEXT,
    lease_owner         TEXT,
    lease_until_ms      INTEGER CHECK(lease_until_ms IS NULL OR lease_until_ms >= 0),
    updated_at_ms       INTEGER NOT NULL CHECK(updated_at_ms >= 0),
    PRIMARY KEY(schedule_id, scheduled_for_ms)
);

CREATE INDEX IF NOT EXISTS schedule_occurrences_state
    ON schedule_occurrences(state, scheduled_for_ms);

CREATE TABLE IF NOT EXISTS schedule_ledger_marks (
    ledger_id       TEXT PRIMARY KEY CHECK(length(ledger_id) > 0),
    sequence        INTEGER NOT NULL CHECK(sequence >= 0),
    marked_at_ms    INTEGER NOT NULL CHECK(marked_at_ms >= 0)
);

CREATE TABLE IF NOT EXISTS automation_events (
    seq             INTEGER PRIMARY KEY AUTOINCREMENT,
    workspace_id    TEXT NOT NULL CHECK(length(workspace_id) > 0),
    workspace_seq   INTEGER NOT NULL CHECK(workspace_seq > 0),
    event_id        TEXT NOT NULL UNIQUE CHECK(length(event_id) > 0),
    kind            TEXT NOT NULL CHECK(length(kind) > 0),
    aggregate_id    TEXT NOT NULL CHECK(length(aggregate_id) > 0),
    payload_json    TEXT NOT NULL CHECK(json_valid(payload_json)),
    occurred_at_ms  INTEGER NOT NULL CHECK(occurred_at_ms >= 0),
    UNIQUE(workspace_id, workspace_seq)
);

CREATE INDEX IF NOT EXISTS automation_events_workspace
    ON automation_events(workspace_id, workspace_seq);

CREATE TABLE IF NOT EXISTS wake_requests (
    wake_id          TEXT PRIMARY KEY CHECK(length(wake_id) > 0),
    workspace_id     TEXT NOT NULL CHECK(length(workspace_id) > 0),
    automation_id    TEXT NOT NULL CHECK(length(automation_id) > 0),
    wake_key         TEXT NOT NULL CHECK(length(wake_key) BETWEEN 1 AND 512),
    cursor_seq       INTEGER NOT NULL CHECK(cursor_seq >= 0),
    count            INTEGER NOT NULL DEFAULT 1 CHECK(count >= 1),
    state            TEXT NOT NULL CHECK(state IN ('pending', 'claimed', 'done')),
    available_at_ms  INTEGER NOT NULL CHECK(available_at_ms >= 0),
    created_at_ms    INTEGER NOT NULL CHECK(created_at_ms >= 0),
    updated_at_ms    INTEGER NOT NULL CHECK(updated_at_ms >= created_at_ms)
);

CREATE UNIQUE INDEX IF NOT EXISTS wake_requests_pending_key
    ON wake_requests(workspace_id, automation_id, wake_key)
    WHERE state = 'pending';

CREATE INDEX IF NOT EXISTS wake_requests_due
    ON wake_requests(state, available_at_ms);

CREATE TABLE IF NOT EXISTS automation_approvals (
    approval_id      TEXT PRIMARY KEY CHECK(length(approval_id) > 0),
    workspace_id     TEXT NOT NULL CHECK(length(workspace_id) > 0),
    work_item_id     TEXT NOT NULL,
    requester        TEXT NOT NULL CHECK(length(requester) > 0),
    action_digest    TEXT NOT NULL
        CHECK(length(action_digest) = 64 AND action_digest NOT GLOB '*[^0-9a-f]*'),
    summary          TEXT NOT NULL CHECK(length(summary) BETWEEN 1 AND 500),
    sequence         INTEGER NOT NULL CHECK(sequence > 0),
    state            TEXT NOT NULL CHECK(state IN (
        'pending', 'approved', 'denied', 'expired', 'consumed'
    )),
    requested_at_ms  INTEGER NOT NULL CHECK(requested_at_ms >= 0),
    expires_at_ms    INTEGER NOT NULL CHECK(expires_at_ms >= requested_at_ms),
    decided_at_ms    INTEGER CHECK(decided_at_ms IS NULL OR decided_at_ms >= requested_at_ms),
    decided_by       TEXT,
    decision_reason  TEXT CHECK(decision_reason IS NULL OR length(decision_reason) <= 4096),
    consumed_at_ms   INTEGER CHECK(consumed_at_ms IS NULL OR consumed_at_ms >= requested_at_ms),
    UNIQUE(workspace_id, requester, sequence),
    CHECK(state NOT IN ('approved', 'denied', 'consumed') OR decided_at_ms IS NOT NULL),
    CHECK(state <> 'consumed' OR consumed_at_ms IS NOT NULL)
);

CREATE INDEX IF NOT EXISTS automation_approvals_line
    ON automation_approvals(workspace_id, requester, sequence);

CREATE INDEX IF NOT EXISTS automation_approvals_expiry
    ON automation_approvals(state, expires_at_ms);

CREATE TABLE IF NOT EXISTS automation_audit (
    seq             INTEGER PRIMARY KEY AUTOINCREMENT,
    event_id        TEXT NOT NULL UNIQUE CHECK(length(event_id) > 0),
    occurred_at_ms  INTEGER NOT NULL CHECK(occurred_at_ms >= 0),
    workspace_id    TEXT NOT NULL CHECK(length(workspace_id) > 0),
    actor           TEXT NOT NULL CHECK(length(actor) > 0),
    action          TEXT NOT NULL CHECK(length(action) BETWEEN 1 AND 200),
    decision        TEXT NOT NULL CHECK(decision IN ('accepted', 'denied', 'observed')),
    object_kind     TEXT NOT NULL CHECK(length(object_kind) BETWEEN 1 AND 128),
    object_id       TEXT NOT NULL CHECK(length(object_id) > 0),
    reason_code     TEXT,
    detail_json     TEXT NOT NULL CHECK(json_valid(detail_json)),
    prev_hash       TEXT NOT NULL
        CHECK(length(prev_hash) = 64 AND prev_hash NOT GLOB '*[^0-9a-f]*'),
    hash            TEXT NOT NULL UNIQUE
        CHECK(length(hash) = 64 AND hash NOT GLOB '*[^0-9a-f]*')
);

CREATE INDEX IF NOT EXISTS automation_audit_workspace
    ON automation_audit(workspace_id, seq);

CREATE TRIGGER IF NOT EXISTS automation_audit_no_update
BEFORE UPDATE ON automation_audit
BEGIN SELECT RAISE(ABORT, 'automation_audit is append-only'); END;

CREATE TRIGGER IF NOT EXISTS automation_audit_no_delete
BEFORE DELETE ON automation_audit
BEGIN SELECT RAISE(ABORT, 'automation_audit is append-only'); END;

CREATE TRIGGER IF NOT EXISTS automation_events_no_update
BEFORE UPDATE ON automation_events
BEGIN SELECT RAISE(ABORT, 'automation_events is append-only'); END;

CREATE TRIGGER IF NOT EXISTS automation_events_no_delete
BEFORE DELETE ON automation_events
BEGIN SELECT RAISE(ABORT, 'automation_events is append-only'); END;

CREATE TRIGGER IF NOT EXISTS schedule_occurrences_no_delete
BEFORE DELETE ON schedule_occurrences
BEGIN SELECT RAISE(ABORT, 'schedule occurrence ledger is append-only'); END;
"#;

/// Genesis hash of the audit chain.
pub(crate) const GENESIS_HASH: &str =
    "0000000000000000000000000000000000000000000000000000000000000000";
