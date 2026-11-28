//! Legacy automation conversion run atomically by migration 0011.
//!
//! The old edge stored approvals and audit events in legacy tables and domain
//! aggregates in `settings`. This hook validates and converts those records;
//! copies, ID translation, and legacy table removal share the migration
//! transaction.

use rusqlite::{OptionalExtension, Transaction, params};
use sha2::{Digest, Sha256};

/// Canonical 26-character ULID, generated inside SQLite itself.
const NEW_ID: &str = "'0' || substr(upper(hex(randomblob(16))), 1, 25)";

const APPROVALS_SCHEMA: &str = "
CREATE TABLE approvals_next (
    approval_id       TEXT PRIMARY KEY
        CHECK(length(approval_id) = 26 AND approval_id NOT GLOB '*[^0123456789ABCDEFGHJKMNPQRSTVWXYZ]*'),
    run_id            TEXT REFERENCES runs(run_id),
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
    workspace_id      TEXT CHECK(workspace_id IS NULL OR length(workspace_id) > 0),
    work_item_id      TEXT CHECK(work_item_id IS NULL OR length(work_item_id) > 0),
    sequence          INTEGER CHECK(sequence IS NULL OR sequence > 0),
    summary           TEXT CHECK(summary IS NULL OR length(summary) BETWEEN 1 AND 500),
    approval_json     TEXT CHECK(approval_json IS NULL OR json_valid(approval_json)),
    legacy_id         TEXT UNIQUE,
    CHECK(state NOT IN ('approved', 'denied', 'consumed') OR decided_at_ms IS NOT NULL),
    CHECK(state <> 'consumed' OR consumed_at_ms IS NOT NULL),
    CHECK((sequence IS NULL) = (workspace_id IS NULL)),
    CHECK(run_id IS NOT NULL OR workspace_id IS NOT NULL)
);
";

const APPROVALS_INDEXES: &str = "
CREATE UNIQUE INDEX approvals_one_pending_per_run
    ON approvals(run_id) WHERE state = 'pending' AND run_id IS NOT NULL;
CREATE INDEX approvals_state_expiry ON approvals(state, expires_at_ms);
CREATE UNIQUE INDEX approvals_edge_sequence
    ON approvals(workspace_id, requested_by, sequence) WHERE sequence IS NOT NULL;
CREATE INDEX approvals_edge_pending
    ON approvals(workspace_id, state, requested_at_ms) WHERE workspace_id IS NOT NULL;
";

pub(super) fn migrate(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    let legacy_approvals = table_exists(tx, "automation_approvals")?;
    let legacy_audit = table_exists(tx, "automation_audit")?;

    if legacy_audit {
        check_or_capture_legacy_audit_anchor(tx)?;
    }

    tx.execute_batch(
        "CREATE TEMP TABLE legacy_id_map (
             old_id TEXT PRIMARY KEY,
             new_id TEXT NOT NULL UNIQUE
         );",
    )?;

    if legacy_approvals {
        tx.execute_batch(&format!(
            "INSERT INTO legacy_id_map(old_id, new_id)
             SELECT approval_id, {NEW_ID} FROM automation_approvals;"
        ))?;
    }

    rebuild_approvals(tx, legacy_approvals)?;

    if legacy_approvals {
        tx.execute_batch(
            "UPDATE work_items
             SET approval_id = (
                 SELECT new_id FROM legacy_id_map WHERE old_id = work_items.approval_id
             )
             WHERE approval_id IN (SELECT old_id FROM legacy_id_map);",
        )?;
    }

    if !column_exists(tx, "run_attempts", "attempt_json")? {
        tx.execute_batch(
            "ALTER TABLE run_attempts
             ADD COLUMN attempt_json TEXT CHECK(attempt_json IS NULL OR json_valid(attempt_json));",
        )?;
    }

    copy_settings_aggregates(tx)?;

    if legacy_audit {
        copy_legacy_audit(tx)?;
    }

    tx.execute_batch(
        "DROP TABLE IF EXISTS automation_audit;
         DROP TABLE IF EXISTS automation_approvals;
         DROP TABLE IF EXISTS legacy_audit_staging;
         DROP TABLE legacy_id_map;",
    )?;
    Ok(())
}

fn rebuild_approvals(tx: &Transaction<'_>, legacy: bool) -> rusqlite::Result<()> {
    tx.execute_batch(APPROVALS_SCHEMA)?;
    if legacy {
        tx.execute_batch(
            "INSERT INTO approvals_next (
                 approval_id, run_id, action, payload_json, payload_hash, policy_version,
                 requested_by, state, requested_at_ms, expires_at_ms, decided_by,
                 decision_reason, decided_at_ms, consumed_at_ms, workspace_id,
                 work_item_id, sequence, summary, approval_json, legacy_id
             )
             SELECT approval_id, run_id, action, payload_json, payload_hash, policy_version,
                    requested_by, state, requested_at_ms, expires_at_ms, decided_by,
                     decision_reason, decided_at_ms, consumed_at_ms, workspace_id,
                     work_item_id, sequence, summary, approval_json, NULL
             FROM approvals;

             INSERT INTO approvals_next (
                 approval_id, run_id, action, payload_json, payload_hash, policy_version,
                 requested_by, state, requested_at_ms, expires_at_ms, decided_by,
                 decision_reason, decided_at_ms, consumed_at_ms, workspace_id,
                 work_item_id, sequence, summary, approval_json, legacy_id
             )
             SELECT m.new_id, NULL, 'sheep.invoke',
                    json_object('work_item_id', a.work_item_id, 'summary', a.summary,
                                'sequence', a.sequence),
                    a.action_digest, 'automation-edge-1', a.requester, a.state,
                    a.requested_at_ms, a.expires_at_ms, a.decided_by, a.decision_reason,
                    a.decided_at_ms, a.consumed_at_ms, a.workspace_id, a.work_item_id,
                    a.sequence, a.summary,
                     (SELECT value_json FROM settings
                      WHERE key = 'automation.domain.approval.' || a.approval_id),
                    a.approval_id
             FROM automation_approvals AS a
             JOIN legacy_id_map AS m ON m.old_id = a.approval_id;",
        )?;
    } else {
        tx.execute_batch(
            "INSERT INTO approvals_next (
                 approval_id, run_id, action, payload_json, payload_hash, policy_version,
                 requested_by, state, requested_at_ms, expires_at_ms, decided_by,
                 decision_reason, decided_at_ms, consumed_at_ms, workspace_id,
                 work_item_id, sequence, summary, approval_json, legacy_id
             )
             SELECT approval_id, run_id, action, payload_json, payload_hash, policy_version,
                    requested_by, state, requested_at_ms, expires_at_ms, decided_by,
                    decision_reason, decided_at_ms, consumed_at_ms, workspace_id,
                    work_item_id, sequence, summary, approval_json, NULL
             FROM approvals;",
        )?;
    }
    tx.execute_batch(
        "DROP TABLE approvals;
         ALTER TABLE approvals_next RENAME TO approvals;",
    )?;
    tx.execute_batch(APPROVALS_INDEXES)?;
    Ok(())
}

fn copy_settings_aggregates(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    let unmatched: i64 = tx.query_row(
        "SELECT COUNT(*) FROM settings s WHERE
           (s.key GLOB 'automation.domain.run.*' AND NOT EXISTS
             (SELECT 1 FROM runs r WHERE s.key = 'automation.domain.run.' || r.run_id)) OR
           (s.key GLOB 'automation.domain.attempt.*' AND NOT EXISTS
             (SELECT 1 FROM run_attempts a WHERE s.key = 'automation.domain.attempt.' || a.attempt_id)) OR
           (s.key GLOB 'automation.domain.approval.*' AND NOT EXISTS
             (SELECT 1 FROM approvals a WHERE s.key = 'automation.domain.approval.' ||
               COALESCE(a.legacy_id, a.approval_id)))",
        [],
        |row| row.get(0),
    )?;
    if unmatched != 0 {
        return Err(rusqlite::Error::InvalidQuery);
    }
    // Snapshot contract: non-null canonical fields win on conflicts; JSON null
    // is the RFC 7396 deletion marker (including properties from `settings`).
    // Keep this explicit because changing merge order changes stored history.
    tx.execute_batch(
        "UPDATE runs
         SET outcome_json = json_patch(COALESCE(json(outcome_json), '{}'),
             json_object('domain_run', json_patch(
                 json((SELECT value_json FROM settings
                       WHERE key = 'automation.domain.run.' || runs.run_id)),
                 COALESCE(json(json_extract(outcome_json, '$.domain_run')), '{}'))))
         WHERE EXISTS (
             SELECT 1 FROM settings WHERE key = 'automation.domain.run.' || runs.run_id
         );

         UPDATE run_attempts
         SET attempt_json = json_patch(
             json((SELECT value_json FROM settings
                   WHERE key = 'automation.domain.attempt.' || run_attempts.attempt_id)),
             COALESCE(json(attempt_json), '{}'))
         WHERE EXISTS (
             SELECT 1 FROM settings
             WHERE key = 'automation.domain.attempt.' || run_attempts.attempt_id
         );

         UPDATE approvals
         SET approval_json = json_patch(
             json((SELECT value_json FROM settings
                   WHERE key = 'automation.domain.approval.' ||
                     COALESCE(approvals.legacy_id, approvals.approval_id))),
             COALESCE(json(approval_json), '{}'))
         WHERE EXISTS (
             SELECT 1 FROM settings
             WHERE key = 'automation.domain.approval.' ||
               COALESCE(approvals.legacy_id, approvals.approval_id)
         );

         DELETE FROM settings
         WHERE (key GLOB 'automation.domain.run.*' AND EXISTS
             (SELECT 1 FROM runs r WHERE key = 'automation.domain.run.' || r.run_id))
            OR (key GLOB 'automation.domain.attempt.*' AND EXISTS
             (SELECT 1 FROM run_attempts a WHERE key = 'automation.domain.attempt.' || a.attempt_id))
            OR (key GLOB 'automation.domain.approval.*' AND EXISTS
             (SELECT 1 FROM approvals a WHERE key = 'automation.domain.approval.' ||
               COALESCE(a.legacy_id, a.approval_id)));",
    )
}

fn copy_legacy_audit(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(&format!(
        "CREATE TEMP TABLE legacy_audit_staging AS
         SELECT a.seq AS legacy_seq, a.event_id AS legacy_id, a.prev_hash AS legacy_prev_hash,
                a.hash AS legacy_hash, a.decision AS legacy_decision,
                a.object_id AS legacy_object_id, a.workspace_id, a.reason_code, a.detail_json,
                a.occurred_at_ms, a.actor, a.action,
                CASE a.decision WHEN 'accepted' THEN 'allowed' ELSE a.decision END AS decision,
                a.object_kind, COALESCE(m.new_id, a.object_id) AS object_id,
                json_object('workspace_id', a.workspace_id, 'reason_code', a.reason_code,
                            'detail', json(a.detail_json), 'legacy_prev_hash', a.prev_hash,
                            'legacy_hash', a.hash, 'legacy_object_id', a.object_id)
                    AS payload_json
         FROM automation_audit AS a
         LEFT JOIN legacy_id_map AS m ON m.old_id = a.object_id
         ORDER BY a.seq;

         DELETE FROM legacy_id_map;
         INSERT INTO legacy_id_map(old_id, new_id)
         SELECT legacy_id, {NEW_ID} FROM legacy_audit_staging;"
    ))?;

    let mut statement = tx.prepare(
        "SELECT m.new_id, s.legacy_id, s.legacy_seq, s.legacy_prev_hash, s.legacy_hash,
                s.legacy_decision, s.legacy_object_id, s.workspace_id, s.reason_code,
                s.detail_json, s.occurred_at_ms, s.actor, s.action, s.decision,
                s.object_kind, s.object_id, s.payload_json
         FROM legacy_audit_staging AS s
         JOIN legacy_id_map AS m ON m.old_id = s.legacy_id
         ORDER BY s.legacy_seq",
    )?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let payload: String = row.get(16)?;
        let hash = Sha256::digest(payload.as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        tx.execute(
            "INSERT INTO audit_events(event_id, legacy_id, legacy_seq, legacy_prev_hash,
                 legacy_hash, legacy_decision, legacy_object_id, legacy_workspace_id,
                 legacy_reason_code, legacy_detail_json, occurred_at_ms, actor, action,
                 decision, resource_type, resource_id, payload_json, payload_hash)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13,
                     ?14, ?15, ?16, ?17, ?18)",
            params![
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, String>(7)?,
                row.get::<_, Option<String>>(8)?,
                row.get::<_, String>(9)?,
                row.get::<_, i64>(10)?,
                row.get::<_, String>(11)?,
                row.get::<_, String>(12)?,
                row.get::<_, String>(13)?,
                row.get::<_, String>(14)?,
                row.get::<_, String>(15)?,
                payload,
                hash,
            ],
        )?;
    }
    Ok(())
}

pub(super) fn validate_legacy_audit(tx: &Transaction<'_>) -> rusqlite::Result<(i64, String)> {
    validate_audit_chain(
        tx,
        "SELECT seq, event_id, occurred_at_ms, workspace_id, actor, action, decision,
                object_kind, object_id, reason_code, detail_json, prev_hash, hash
         FROM automation_audit ORDER BY seq",
    )
}

fn validate_audit_chain(tx: &Transaction<'_>, sql: &str) -> rusqlite::Result<(i64, String)> {
    let mut statement = tx.prepare(sql)?;
    let mut rows = statement.query([])?;
    let mut expected_seq = 1_i64;
    let mut previous = "0".repeat(64);
    while let Some(row) = rows.next()? {
        let seq: i64 = row.get(0)?;
        let event_id: String = row.get(1)?;
        let occurred_at_ms: i64 = row.get(2)?;
        let workspace: String = row.get(3)?;
        let actor: String = row.get(4)?;
        let action: String = row.get(5)?;
        let decision: String = row.get(6)?;
        let kind: String = row.get(7)?;
        let object_id: String = row.get(8)?;
        let reason: Option<String> = row.get(9)?;
        let detail_json: String = row.get(10)?;
        let stored_previous: String = row.get(11)?;
        let stored_hash: String = row.get(12)?;
        let canonical = format!(
            "{previous}\n{event_id}\n{occurred_at_ms}\n{workspace}\n{actor}\n{action}\n{decision}\n{kind}\n{object_id}\n{}\n{detail_json}",
            reason.as_deref().unwrap_or("")
        );
        let computed = Sha256::digest(canonical.as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        if seq != expected_seq || stored_previous != previous || stored_hash != computed {
            return Err(rusqlite::Error::InvalidQuery);
        }
        previous = stored_hash;
        expected_seq += 1;
    }
    Ok((expected_seq - 1, previous))
}

/// Runs inside migration 0011, before any legacy audit row is converted or
/// dropped. With no anchor yet (a v10 database from the 9b2e6b4 layout) the
/// validated head is recorded. This new anchor cannot prove that the chain was
/// complete before migration. An existing anchor (a v10 database from the
/// later layout that captured it in 0010) must still match the chain.
fn check_or_capture_legacy_audit_anchor(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    let (event_count, head_hash) = validate_legacy_audit(tx)?;
    let anchor: Option<(i64, String)> = tx
        .query_row(
            "SELECT event_count, head_hash FROM legacy_audit_anchor WHERE singleton = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    match anchor {
        Some(expected) if expected != (event_count, head_hash.clone()) => {
            Err(rusqlite::Error::InvalidQuery)
        }
        Some(_) => Ok(()),
        None => {
            tx.execute(
                "INSERT INTO legacy_audit_anchor(singleton, event_count, head_hash)
                 VALUES (1, ?1, ?2)",
                params![event_count, head_hash],
            )?;
            Ok(())
        }
    }
}

/// Migration 0012 hook: after 0011 converted the legacy chain, the converted
/// `audit_events` rows must still match the anchor recorded before conversion.
/// A converter bug that drops or alters legacy rows aborts the upgrade.
pub(super) fn verify_legacy_audit_anchor(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    let anchor: Option<(i64, String)> = tx
        .query_row(
            "SELECT event_count, head_hash FROM legacy_audit_anchor WHERE singleton = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let converted = validate_audit_chain(
        tx,
        "SELECT legacy_seq, legacy_id, occurred_at_ms, legacy_workspace_id, actor,
                action, legacy_decision, resource_type, legacy_object_id,
                legacy_reason_code, legacy_detail_json, legacy_prev_hash, legacy_hash
         FROM audit_events WHERE legacy_seq IS NOT NULL ORDER BY legacy_seq",
    )?;
    let expected = anchor.unwrap_or((0, "0".repeat(64)));
    if expected != converted {
        return Err(rusqlite::Error::InvalidQuery);
    }
    Ok(())
}

fn table_exists(tx: &Transaction<'_>, name: &str) -> rusqlite::Result<bool> {
    let count: i64 = tx.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
        [name],
        |row| row.get(0),
    )?;
    Ok(count > 0)
}

fn column_exists(tx: &Transaction<'_>, table: &str, column: &str) -> rusqlite::Result<bool> {
    let count: i64 = tx.query_row(
        "SELECT COUNT(*) FROM pragma_table_info(?1) WHERE name = ?2",
        [table, column],
        |row| row.get(0),
    )?;
    Ok(count > 0)
}
