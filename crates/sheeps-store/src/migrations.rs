//! Migrations with `rusqlite_migration` — atomic via `user_version`.
//!
//! Migrations are forward-only. Once published, an old file
//! must never be edited: a fix requires a new migration.

mod automation_canonical;
#[cfg(test)]
#[path = "../tests/fixtures/converter_66007cc.rs"]
mod converter_66007cc;
#[cfg(test)]
#[path = "../tests/fixtures/converter_9b2e6b4.rs"]
mod converter_9b2e6b4;

use rusqlite_migration::{M, Migrations};

/// Number of migrations supported by this binary (0001 to 0018).
pub const SCHEMA_VERSION: i64 = 18;

/// Single source of the migration list: the SQL of each file, in order.
const MIGRATION_FILES: &[&str] = &[
    include_str!("migrations/0001_core.sql"),
    include_str!("migrations/0002_controls.sql"),
    include_str!("migrations/0003_memory.sql"),
    include_str!("migrations/0004_chat.sql"),
    include_str!("migrations/0005_chat_security.sql"),
    include_str!("migrations/0006_accounts.sql"),
    include_str!("migrations/0007_account_reconciliation.sql"),
    include_str!("migrations/0008_gate_display.sql"),
    include_str!("migrations/0009_automation_canonical.sql"),
    include_str!("migrations/0010_automation_edge.sql"),
    include_str!("migrations/0011_automation_canonical.sql"),
    include_str!("migrations/0012_legacy_audit_anchor.sql"),
    include_str!("migrations/0013_web_accounting.sql"),
    include_str!("migrations/0014_chat_sheep_identity.sql"),
    include_str!("migrations/0015_wait_auto_continue.sql"),
    include_str!("migrations/0016_chat_artifacts.sql"),
    include_str!("migrations/0017_capataz_and_memory_purge.sql"),
    include_str!("migrations/0018_browser_state.sql"),
];

/// List of migrations for a herd database, up to [`SCHEMA_VERSION`].
pub fn migrations() -> Migrations<'static> {
    migrations_through(SCHEMA_VERSION as usize)
}

/// Migrations from 0001 up to and including `version`. Used by tests to build
/// databases at an intermediate schema, so the list is never copied.
pub fn migrations_through(version: usize) -> Migrations<'static> {
    assert!(
        version <= SCHEMA_VERSION as usize,
        "migration {version} does not exist"
    );
    Migrations::new((1..=version).map(step).collect())
}

fn step(version: usize) -> M<'static> {
    match version {
        11 => M::up_with_hook(MIGRATION_FILES[10], |tx: &rusqlite::Transaction<'_>| {
            automation_canonical::migrate(tx)?;
            Ok(())
        }),
        12 => M::up_with_hook(MIGRATION_FILES[11], |tx: &rusqlite::Transaction<'_>| {
            automation_canonical::verify_legacy_audit_anchor(tx)?;
            Ok(())
        }),
        _ => M::up(MIGRATION_FILES[version - 1]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Store;
    use rusqlite::{Connection, params};
    use sha2::{Digest, Sha256};

    /// Legacy tables created by the v8 edge schema; the base migrations below
    /// are the exact immutable migrations from commit 085a28a.
    const LEGACY_V8_SQL: &str = "
    CREATE TABLE automation_approvals (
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
    CREATE TABLE automation_audit (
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
    ";

    fn ulid() -> String {
        ulid::Ulid::new().to_string()
    }

    fn count(connection: &Connection, sql: &str) -> i64 {
        connection
            .query_row(sql, [], |row| row.get(0))
            .expect("count query")
    }

    fn text(connection: &Connection, sql: &str) -> String {
        connection
            .query_row(sql, [], |row| row.get(0))
            .expect("text query")
    }

    #[test]
    fn migrations_are_valid() {
        migrations()
            .validate()
            .expect("migrations must run in order");
    }

    #[test]
    fn legacy_audit_validation_rejects_tamper_deletion_and_reordering() {
        for corruption in ["tamper", "delete", "reorder"] {
            let connection = Connection::open_in_memory().unwrap();
            connection
                .execute_batch(
                    "CREATE TABLE automation_audit (
                    seq INTEGER PRIMARY KEY AUTOINCREMENT, event_id TEXT, occurred_at_ms INTEGER,
                    workspace_id TEXT, actor TEXT, action TEXT, decision TEXT,
                    object_kind TEXT, object_id TEXT, reason_code TEXT,
                    detail_json TEXT, prev_hash TEXT, hash TEXT
                );",
                )
                .unwrap();
            let mut previous = "0".repeat(64);
            for seq in 1..=3_i64 {
                let event_id = format!("event-{seq}");
                let detail = format!("{{\"n\":{seq}}}");
                let canonical = format!(
                    "{previous}\n{event_id}\n{seq}\nws\nactor\naction\nobserved\nkind\nobject-{seq}\n\n{detail}"
                );
                let hash = Sha256::digest(canonical.as_bytes())
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect::<String>();
                connection
                    .execute(
                        "INSERT INTO automation_audit VALUES (?1, ?2, ?1, 'ws', 'actor',
                     'action', 'observed', 'kind', ?3, NULL, ?4, ?5, ?6)",
                        params![
                            seq,
                            event_id,
                            format!("object-{seq}"),
                            detail,
                            previous,
                            hash
                        ],
                    )
                    .unwrap();
                previous = hash;
            }
            match corruption {
                "tamper" => {
                    connection
                        .execute(
                            "UPDATE automation_audit SET action = 'forged' WHERE seq = 2",
                            [],
                        )
                        .unwrap();
                }
                "delete" => {
                    connection
                        .execute("DELETE FROM automation_audit WHERE seq = 2", [])
                        .unwrap();
                }
                "reorder" => {
                    connection
                        .execute("UPDATE automation_audit SET seq = seq + 10", [])
                        .unwrap();
                    connection
                        .execute("UPDATE automation_audit SET seq = 14 - seq", [])
                        .unwrap();
                }
                "tail" => {
                    connection
                        .execute("DELETE FROM automation_audit WHERE seq = 3", [])
                        .unwrap();
                }
                "all" => {
                    connection
                        .execute("DELETE FROM automation_audit", [])
                        .unwrap();
                }
                _ => unreachable!(),
            };
            let tx = connection.unchecked_transaction().unwrap();
            assert!(
                automation_canonical::validate_legacy_audit(&tx).is_err(),
                "corrupt legacy audit ({corruption}) must abort migration"
            );
        }
    }

    /// Builds a v10 database in the 9b2e6b4 layout (no anchor table yet) with
    /// a legacy `automation_audit` hash chain of `rows` entries. Returns the
    /// chain head that 0011 is expected to anchor.
    fn seed_v10_legacy_audit(connection: &mut Connection, rows: i64) -> String {
        migrations_through(10).to_latest(connection).unwrap();
        seed_legacy_audit(connection, rows)
    }

    fn seed_legacy_audit(connection: &Connection, rows: i64) -> String {
        connection.execute_batch(LEGACY_V8_SQL).unwrap();
        let mut previous = "0".repeat(64);
        for seq in 1..=rows {
            let event_id = format!("legacy-event-{seq}");
            let detail = "{}";
            let canonical = format!(
                "{previous}\n{event_id}\n{seq}\nws\nactor\naction\nobserved\nkind\nobject-{seq}\n\n{detail}"
            );
            let hash = Sha256::digest(canonical.as_bytes())
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>();
            connection
                .execute(
                    "INSERT INTO automation_audit VALUES (?1, ?2, ?1, 'ws', 'actor',
                     'action', 'observed', 'kind', ?3, NULL, ?4, ?5, ?6)",
                    params![
                        seq,
                        event_id,
                        format!("object-{seq}"),
                        detail,
                        previous,
                        hash
                    ],
                )
                .unwrap();
            previous = hash;
        }
        previous
    }

    /// Upgrading a v10 database from the 9b2e6b4 layout records the anchor in
    /// 0011, converts the chain, and 0012 verifies the converted rows; 0013 and
    /// 0014 then leave the schema at the latest version.
    #[test]
    fn legacy_v10_upgrades_to_latest_with_verified_anchor() {
        let mut connection = Connection::open_in_memory().unwrap();
        let head = seed_v10_legacy_audit(&mut connection, 3);

        migrations().to_latest(&mut connection).unwrap();

        assert_eq!(
            count(&connection, "SELECT user_version FROM pragma_user_version"),
            SCHEMA_VERSION
        );
        assert_eq!(
            count(
                &connection,
                "SELECT event_count FROM legacy_audit_anchor WHERE singleton = 1"
            ),
            3
        );
        assert_eq!(
            text(
                &connection,
                "SELECT head_hash FROM legacy_audit_anchor WHERE singleton = 1"
            ),
            head
        );
        assert_eq!(
            count(
                &connection,
                "SELECT COUNT(*) FROM audit_events WHERE legacy_seq IS NOT NULL"
            ),
            3
        );
        assert_eq!(
            count(
                &connection,
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'automation_audit'"
            ),
            0,
            "legacy audit table is removed in the same upgrade"
        );
    }

    fn insert_legacy_approval(connection: &Connection) {
        connection
            .execute(
                "INSERT INTO automation_approvals
             (approval_id, workspace_id, work_item_id, requester, action_digest,
              summary, sequence, state, requested_at_ms, expires_at_ms)
             VALUES ('object-1', 'ws', 'wi-1', 'human', ?1, 'review', 1, 'pending', 1, 10)",
                ["a".repeat(64)],
            )
            .unwrap();
    }

    fn insert_edge_work_item(connection: &Connection) {
        connection
            .execute_batch(
                "INSERT INTO work_items(work_item_id, workspace_id, automation_id, kind,
                priority, dedupe_key, state, available_at_ms, payload_json,
                approval_id, created_at_ms, updated_at_ms)
             VALUES ('wi-1', 'ws', 'auto', 'invoke', 1, 'key', 'blocked', 1,
                     '{}', 'object-1', 1, 1);",
            )
            .unwrap();
    }

    #[test]
    fn populated_v8_crosses_0009_and_0010_before_conversion() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("v8.sqlite3");
        let mut connection = Connection::open(&path).unwrap();
        migrations_through(8).to_latest(&mut connection).unwrap();
        let head = seed_legacy_audit(&connection, 2);
        insert_legacy_approval(&connection);
        migrations_through(10).to_latest(&mut connection).unwrap();
        insert_edge_work_item(&connection);
        migrations().to_latest(&mut connection).unwrap();
        assert_eq!(
            text(&connection, "SELECT head_hash FROM legacy_audit_anchor"),
            head
        );
        let approval = text(
            &connection,
            "SELECT approval_id FROM approvals WHERE legacy_id = 'object-1'",
        );
        assert_eq!(
            text(
                &connection,
                "SELECT approval_id FROM work_items WHERE work_item_id = 'wi-1'"
            ),
            approval
        );
        assert_eq!(
            text(
                &connection,
                "SELECT resource_id FROM audit_events WHERE legacy_id = 'legacy-event-1'"
            ),
            approval
        );
        drop(connection);
        let store = Store::open(&path).unwrap();
        assert_eq!(
            count(
                store.connection(),
                "SELECT COUNT(*) FROM audit_events WHERE legacy_seq IS NOT NULL"
            ),
            2
        );
    }

    #[test]
    fn populated_published_v11_layouts_upgrade_and_reopen() {
        for original in [true, false] {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("v11.sqlite3");
            let mut connection = Connection::open(&path).unwrap();
            migrations_through(8).to_latest(&mut connection).unwrap();
            let head = seed_legacy_audit(&connection, 2);
            insert_legacy_approval(&connection);
            migrations_through(9).to_latest(&mut connection).unwrap();
            let sql10 = if original {
                include_str!("../tests/fixtures/0010_published_original.sql")
            } else {
                include_str!("../tests/fixtures/0010_published_current.sql")
            };
            connection.execute_batch(sql10).unwrap();
            insert_edge_work_item(&connection);
            if !original {
                let tx = connection.unchecked_transaction().unwrap();
                converter_66007cc::capture_legacy_audit_anchor(&tx).unwrap();
                tx.commit().unwrap();
            }
            let sql11 = if original {
                include_str!("../tests/fixtures/0011_published_original.sql")
            } else {
                include_str!("../tests/fixtures/0011_published_current.sql")
            };
            connection.execute_batch(sql11).unwrap();
            {
                let tx = connection.unchecked_transaction().unwrap();
                if original {
                    converter_9b2e6b4::migrate(&tx).unwrap();
                } else {
                    converter_66007cc::migrate(&tx).unwrap();
                }
                tx.commit().unwrap();
            }
            connection.pragma_update(None, "user_version", 11).unwrap();
            let approval = text(
                &connection,
                "SELECT approval_id FROM approvals WHERE legacy_id = 'object-1'",
            );
            let event = text(
                &connection,
                "SELECT event_id FROM audit_events WHERE legacy_id = 'legacy-event-1'",
            );
            assert_eq!(
                text(&connection, "SELECT head_hash FROM legacy_audit_anchor"),
                head
            );
            assert_eq!(
                count(&connection, "SELECT event_count FROM legacy_audit_anchor"),
                2
            );
            connection
                .execute_batch("DROP TRIGGER legacy_audit_anchor_no_update;")
                .unwrap();
            connection
                .execute(
                    "UPDATE legacy_audit_anchor SET head_hash = ?1",
                    ["f".repeat(64)],
                )
                .unwrap();
            assert!(migrations().to_latest(&mut connection).is_err());
            assert_eq!(
                count(&connection, "SELECT user_version FROM pragma_user_version"),
                11
            );
            assert_eq!(
                text(
                    &connection,
                    "SELECT event_id FROM audit_events WHERE legacy_id = 'legacy-event-1'"
                ),
                event
            );
            connection
                .execute("UPDATE legacy_audit_anchor SET head_hash = ?1", [&head])
                .unwrap();
            connection
                .execute_batch(include_str!("migrations/0012_legacy_audit_anchor.sql"))
                .unwrap();
            migrations().to_latest(&mut connection).unwrap();
            assert_eq!(
                text(
                    &connection,
                    "SELECT approval_id FROM work_items WHERE work_item_id = 'wi-1'"
                ),
                approval
            );
            assert_eq!(
                text(
                    &connection,
                    "SELECT resource_id FROM audit_events WHERE legacy_id = 'legacy-event-1'"
                ),
                approval
            );
            assert_eq!(
                text(
                    &connection,
                    "SELECT event_id FROM audit_events WHERE legacy_id = 'legacy-event-1'"
                ),
                event
            );
            assert_eq!(
                text(
                    &connection,
                    "SELECT legacy_detail_json FROM audit_events WHERE legacy_id = 'legacy-event-1'"
                ),
                "{}"
            );
            assert_eq!(
                text(&connection, "SELECT head_hash FROM legacy_audit_anchor"),
                head
            );
            drop(connection);
            let store = Store::open(&path).unwrap();
            assert_eq!(
                count(
                    store.connection(),
                    "SELECT user_version FROM pragma_user_version"
                ),
                SCHEMA_VERSION
            );
            assert_eq!(
                count(
                    store.connection(),
                    "SELECT COUNT(*) FROM audit_events WHERE legacy_seq IS NOT NULL"
                ),
                2
            );
        }
    }

    #[test]
    fn published_v10_anchor_mismatch_rolls_back_upgrade() {
        let mut connection = Connection::open_in_memory().unwrap();
        seed_v10_legacy_audit(&mut connection, 2);
        connection
            .execute_batch(include_str!("migrations/0012_legacy_audit_anchor.sql"))
            .unwrap();
        connection
            .execute(
                "INSERT INTO legacy_audit_anchor VALUES (1, 3, ?1)",
                ["0".repeat(64)],
            )
            .unwrap();
        assert!(migrations().to_latest(&mut connection).is_err());
        assert_eq!(
            count(&connection, "SELECT user_version FROM pragma_user_version"),
            10
        );
        assert_eq!(
            count(&connection, "SELECT COUNT(*) FROM automation_audit"),
            2
        );
        assert_eq!(
            count(
                &connection,
                "SELECT COUNT(*) FROM pragma_table_info('audit_events') WHERE name = 'legacy_seq'"
            ),
            0
        );
    }

    /// 0012 aborts when the converted legacy rows no longer match the anchor
    /// recorded by 0011, and the failed step leaves the database at v11.
    #[test]
    fn migration_0012_rejects_converted_audit_that_does_not_match_anchor() {
        let mut connection = Connection::open_in_memory().unwrap();
        seed_v10_legacy_audit(&mut connection, 3);
        migrations_through(11).to_latest(&mut connection).unwrap();
        connection
            .execute_batch("DROP TRIGGER audit_events_no_update;")
            .unwrap();
        let tampered = "f".repeat(64);
        connection
            .execute(
                "UPDATE audit_events SET legacy_hash = ?1 WHERE legacy_seq = 3",
                [&tampered],
            )
            .unwrap();

        assert!(migrations().to_latest(&mut connection).is_err());
        assert_eq!(
            connection
                .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            11
        );
        assert_eq!(
            count(&connection, "SELECT COUNT(*) FROM legacy_audit_anchor"),
            1
        );
    }

    /// A real base v8 upgrades to the latest version: aggregates and IDs are translated
    /// legacy tables are removed in the same transaction.
    #[test]
    fn legacy_v8_edge_migrates_to_canonical_tables() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("state.sqlite3");
        let mut connection = Connection::open(&path).unwrap();
        migrations_through(8).to_latest(&mut connection).unwrap();
        migrations_through(10).to_latest(&mut connection).unwrap();
        connection.execute_batch(LEGACY_V8_SQL).unwrap();
        let bot = ulid();
        let run = ulid();
        let attempt = ulid();
        let hash = "a".repeat(64);
        let now = 1_700_000_000_000_i64;
        let run_json = serde_json::json!({"run_id": &run, "state": "succeeded"}).to_string();
        let attempt_json =
            serde_json::json!({"attempt_id": &attempt, "state": "finished"}).to_string();
        let canonical_approval_id = ulid();
        let canonical_snapshot =
            r#"{"conflict":"canonical","canonical_null":null,"both_null":null}"#;
        let legacy_snapshot = r#"{"conflict":"legacy","legacy_only":true,"both_null":null}"#;
        let approval_json =
            serde_json::json!({"approval_id": "gate-1", "status": "approved"}).to_string();

        connection
            .execute(
                "INSERT INTO bots(bot_id, name, created_at_ms, updated_at_ms)
                 VALUES (?1, 'migration-bot', ?2, ?2)",
                params![&bot, now],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO bot_versions(bot_id, version, spec_json, spec_hash,
                     policy_snapshot_json, policy_hash, created_at_ms)
                 VALUES (?1, 1, '{}', ?2, '{}', ?2, ?3)",
                params![&bot, &hash, now],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO runs(run_id, bot_id, bot_version, spec_hash, policy_version,
                     acceptance_json, desired_state, observed_state, request_hash,
                     created_at_ms, updated_at_ms)
                 VALUES (?1, ?2, 1, ?3, 'v1', '{}', 'succeeded', 'succeeded', ?3, ?4, ?4)",
                params![&run, &bot, &hash, now],
            )
            .unwrap();
        connection
            .execute(
                "UPDATE runs SET outcome_json = '{\"canonical_extra\":true,\"domain_run\":{\"canonical_field\":\"keep\"}}' WHERE run_id = ?1",
                [&run],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO run_attempts(attempt_id, run_id, attempt_no, desired_state,
                     observed_state, started_at_ms, created_at_ms, updated_at_ms)
                 VALUES (?1, ?2, 1, 'succeeded', 'succeeded', ?3, ?3, ?3)",
                params![&attempt, &run, now],
            )
            .unwrap();
        connection
            .execute(
                "UPDATE run_attempts SET attempt_json = '{\"canonical_attempt\":\"keep\"}' WHERE attempt_id = ?1",
                [&attempt],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO work_items(work_item_id, workspace_id, automation_id, kind,
                     priority, dedupe_key, state, available_at_ms, attempt, max_attempts,
                     fencing_token, payload_json, approval_id, created_at_ms, updated_at_ms)
                 VALUES ('wi-1', 'ws-1', 'auto-1', 'invoke', 1, 'dedupe-1', 'blocked',
                         ?1, 0, 3, 0, '{}', 'gate-1', ?1, ?1)",
                params![now],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO automation_approvals(approval_id, workspace_id, work_item_id,
                     requester, action_digest, summary, sequence, state, requested_at_ms,
                     expires_at_ms, decided_at_ms, decided_by)
                 VALUES ('gate-1', 'ws-1', 'wi-1', 'human', ?1, 'approve deploy', 1,
                         'approved', ?2, ?2 + 1000, ?2, 'human')",
                params![&hash, now],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO approvals(approval_id, run_id, action, payload_json, payload_hash,
                     policy_version, requested_by, state, requested_at_ms, expires_at_ms,
                     workspace_id, work_item_id, sequence, summary, approval_json)
                 VALUES (?1, NULL, 'canonical.action', '{}', ?2, 'v1', 'canonical-user',
                         'pending', ?3, ?3 + 1000, 'ws-canonical', 'wi-canonical', 7,
                         'canonical summary', ?4)",
                params![&canonical_approval_id, &hash, now, canonical_snapshot],
            )
            .unwrap();
        let legacy_prev = "0".repeat(64);
        let detail_json = r#"{"ok":true}"#;
        let legacy_canonical = format!(
            "{legacy_prev}\nevent-1\n{now}\nws-1\nautomation:human\napproval.decided\naccepted\napproval\ngate-1\nhuman_gate\n{detail_json}"
        );
        let legacy_hash = Sha256::digest(legacy_canonical.as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        connection
            .execute(
                "INSERT INTO automation_audit(event_id, occurred_at_ms, workspace_id, actor,
                     action, decision, object_kind, object_id, reason_code, detail_json,
                     prev_hash, hash)
                 VALUES ('event-1', ?1, 'ws-1', 'automation:human', 'approval.decided',
                         'accepted', 'approval', 'gate-1', 'human_gate', ?2, ?3, ?4)",
                params![now, detail_json, legacy_prev, legacy_hash],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO settings(key, value_json, updated_at_ms) VALUES
                 ('automation.domain.run.' || ?1, ?2, ?3),
                 ('automation.domain.attempt.' || ?4, ?5, ?3),
                 ('automation.domain.approval.gate-1', ?6, ?3),
                 ('automation.domain.approval.' || ?7, ?8, ?3)",
                params![
                    &run,
                    &run_json,
                    now,
                    &attempt,
                    &attempt_json,
                    &approval_json,
                    &canonical_approval_id,
                    legacy_snapshot
                ],
            )
            .unwrap();
        migrations().to_latest(&mut connection).unwrap();
        drop(connection);

        let store = Store::open(&path).expect("base v8 database upgrades to latest");
        assert_eq!(SCHEMA_VERSION, 18);
        let connection = store.connection();
        assert_eq!(count(connection, "SELECT COUNT(*) FROM approvals"), 2);
        assert_eq!(count(connection, "SELECT COUNT(*) FROM audit_events"), 1);
        assert_eq!(count(connection, "SELECT COUNT(*) FROM work_items"), 1);
        assert_eq!(
            count(
                connection,
                "SELECT COUNT(*) FROM settings WHERE key LIKE 'automation.domain.%'"
            ),
            0
        );

        let new_approval = text(
            connection,
            "SELECT approval_id FROM approvals WHERE legacy_id = 'gate-1'",
        );
        assert_ne!(new_approval, "gate-1");
        assert_eq!(new_approval.len(), 26);
        assert!(new_approval.starts_with('0'));
        assert_eq!(
            text(
                connection,
                "SELECT approval_id FROM work_items WHERE work_item_id = 'wi-1'"
            ),
            new_approval
        );
        assert_eq!(
            text(
                connection,
                &format!("SELECT workspace_id FROM approvals WHERE approval_id = '{new_approval}'")
            ),
            "ws-1"
        );
        assert_eq!(
            text(
                connection,
                &format!("SELECT summary FROM approvals WHERE approval_id = '{new_approval}'")
            ),
            "approve deploy"
        );
        assert_eq!(
            text(
                connection,
                &format!("SELECT payload_hash FROM approvals WHERE approval_id = '{new_approval}'")
            ),
            hash
        );
        assert_eq!(
            text(
                connection,
                &format!(
                    "SELECT approval_json FROM approvals WHERE approval_id = '{new_approval}'"
                )
            ),
            approval_json
        );
        assert_eq!(
            count(
                connection,
                &format!(
                    "SELECT COUNT(*) FROM approvals WHERE approval_id = '{canonical_approval_id}' AND run_id IS NULL AND workspace_id = 'ws-canonical' AND work_item_id = 'wi-canonical' AND sequence = 7 AND summary = 'canonical summary'"
                )
            ),
            1
        );
        let merged: serde_json::Value = serde_json::from_str(&text(
            connection,
            &format!(
                "SELECT approval_json FROM approvals WHERE approval_id = '{canonical_approval_id}'"
            ),
        ))
        .unwrap();
        assert_eq!(merged["conflict"], "canonical");
        assert_eq!(merged["legacy_only"], true);
        assert!(merged.get("canonical_null").is_none());
        assert!(merged.get("both_null").is_none());

        let outcome = text(
            connection,
            &format!("SELECT outcome_json FROM runs WHERE run_id = '{run}'"),
        );
        assert!(outcome.contains("\"domain_run\""));
        assert!(outcome.contains(&run));
        assert!(outcome.contains("canonical_extra"));
        assert!(outcome.contains("canonical_field"));
        let migrated_attempt = text(
            connection,
            &format!("SELECT attempt_json FROM run_attempts WHERE attempt_id = '{attempt}'"),
        );
        assert!(migrated_attempt.contains("canonical_attempt"));
        assert!(migrated_attempt.contains(&attempt));

        let event_id = text(
            connection,
            "SELECT event_id FROM audit_events WHERE legacy_id = 'event-1'",
        );
        assert_eq!(event_id.len(), 26);
        assert_eq!(
            text(
                connection,
                &format!("SELECT resource_id FROM audit_events WHERE event_id = '{event_id}'")
            ),
            new_approval
        );
        assert_eq!(
            text(
                connection,
                "SELECT decision FROM audit_events WHERE legacy_id = 'event-1'"
            ),
            "allowed"
        );
        let payload = text(
            connection,
            "SELECT payload_json FROM audit_events WHERE legacy_id = 'event-1'",
        );
        assert!(payload.contains("workspace_id"));
        assert_eq!(
            text(
                connection,
                "SELECT legacy_hash FROM audit_events WHERE legacy_id = 'event-1'"
            ),
            legacy_hash
        );
        assert_eq!(
            count(
                connection,
                "SELECT event_count FROM legacy_audit_anchor WHERE singleton = 1"
            ),
            1
        );
        let expected_hash = Sha256::digest(payload.as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        assert_eq!(
            text(
                connection,
                "SELECT payload_hash FROM audit_events WHERE legacy_id = 'event-1'"
            ),
            expected_hash
        );

        for table in ["automation_approvals", "automation_audit"] {
            assert_eq!(
                count(
                    connection,
                    &format!(
                        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = '{table}'"
                    )
                ),
                0,
                "{table} must be gone after migration"
            );
        }
        assert_eq!(
            connection
                .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            SCHEMA_VERSION
        );
    }
}
