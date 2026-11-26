//! Reparo do edge legado do v8, executado dentro da transação da migration 0009.
//!
//! A migration 0008 foi publicada em dois formatos: bancos antigos guardavam
//! `automation_approvals`/`automation_audit` e agregados de domínio em
//! `settings`; bancos novos já gravam nas colunas canônicas. Este hook detecta
//! o formato e aplica somente o que falta. Cópias, tradução de IDs e remoção das
//! tabelas legadas acontecem na mesma transação da migration.

use rusqlite::{Transaction, params};
use sha2::{Digest, Sha256};

/// ULID canônico de 26 caracteres, gerado no próprio SQLite.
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
                 decision_reason, decided_at_ms, consumed_at_ms
             )
             SELECT approval_id, run_id, action, payload_json, payload_hash, policy_version,
                    requested_by, state, requested_at_ms, expires_at_ms, decided_by,
                    decision_reason, decided_at_ms, consumed_at_ms
             FROM approvals;

             INSERT INTO approvals_next (
                 approval_id, action, payload_json, payload_hash, policy_version,
                 requested_by, state, requested_at_ms, expires_at_ms, decided_by,
                 decision_reason, decided_at_ms, consumed_at_ms, workspace_id,
                 work_item_id, sequence, summary, approval_json, legacy_id
             )
             SELECT m.new_id, 'sheep.invoke',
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
    tx.execute_batch(
        "UPDATE runs
         SET outcome_json = json_object('domain_run', json((
             SELECT value_json FROM settings
             WHERE key = 'automation.domain.run.' || runs.run_id
         )))
         WHERE EXISTS (
             SELECT 1 FROM settings WHERE key = 'automation.domain.run.' || runs.run_id
         );

         UPDATE run_attempts
         SET attempt_json = (
             SELECT value_json FROM settings
             WHERE key = 'automation.domain.attempt.' || run_attempts.attempt_id
         )
         WHERE EXISTS (
             SELECT 1 FROM settings
             WHERE key = 'automation.domain.attempt.' || run_attempts.attempt_id
         );

         UPDATE approvals
         SET approval_json = (
             SELECT value_json FROM settings
             WHERE key = 'automation.domain.approval.' || approvals.approval_id
         )
         WHERE EXISTS (
             SELECT 1 FROM settings
             WHERE key = 'automation.domain.approval.' || approvals.approval_id
         );

         DELETE FROM settings
         WHERE key LIKE 'automation.domain.run.%'
            OR key LIKE 'automation.domain.attempt.%'
            OR key LIKE 'automation.domain.approval.%';",
    )
}

fn copy_legacy_audit(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(&format!(
        "CREATE TEMP TABLE legacy_audit_staging AS
         SELECT a.event_id AS legacy_id, a.occurred_at_ms, a.actor, a.action,
                CASE a.decision WHEN 'accepted' THEN 'allowed' ELSE a.decision END AS decision,
                a.object_kind, COALESCE(m.new_id, a.object_id) AS object_id,
                json_object('workspace_id', a.workspace_id, 'reason_code', a.reason_code,
                            'detail', json(a.detail_json), 'legacy_prev_hash', a.prev_hash,
                            'legacy_hash', a.hash, 'legacy_object_id', a.object_id)
                    AS payload_json
         FROM automation_audit AS a
         LEFT JOIN legacy_id_map AS m ON m.old_id = a.object_id
         ORDER BY a.occurred_at_ms, a.seq;

         DELETE FROM legacy_id_map;
         INSERT INTO legacy_id_map(old_id, new_id)
         SELECT legacy_id, {NEW_ID} FROM legacy_audit_staging;"
    ))?;

    let mut statement = tx.prepare(
        "SELECT m.new_id, s.legacy_id, s.occurred_at_ms, s.actor, s.action,
                s.decision, s.object_kind, s.object_id, s.payload_json
         FROM legacy_audit_staging AS s
         JOIN legacy_id_map AS m ON m.old_id = s.legacy_id
         ORDER BY s.occurred_at_ms, s.rowid",
    )?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let payload: String = row.get(8)?;
        let hash = Sha256::digest(payload.as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        tx.execute(
            "INSERT INTO audit_events(event_id, legacy_id, occurred_at_ms, actor, action,
                 decision, resource_type, resource_id, payload_json, payload_hash)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, String>(7)?,
                payload,
                hash,
            ],
        )?;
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
