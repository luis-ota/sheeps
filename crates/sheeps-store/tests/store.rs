mod common;

use common::*;
use rusqlite::Connection;
use sheeps_core::ids::{BotId, RunId};
use sheeps_core::model::RunState;
use sheeps_store::backup::{BackupOptions, backup_database, restore_database};
use sheeps_store::migrations::SCHEMA_VERSION;
use sheeps_store::model::EventKind;
use sheeps_store::model::*;
use sheeps_store::{ReaderStore, Store, StoreError};
use ulid::Ulid;

fn open(directory: &tempfile::TempDir) -> Store {
    Store::open(database_path(directory)).expect("abrir store")
}

#[test]
fn writer_e_reader_aplicam_pragmas() {
    let directory = tempfile::tempdir().unwrap();
    let store = open(&directory);
    let writer = store.health().unwrap();
    assert_eq!(writer.journal_mode.to_ascii_lowercase(), "wal");
    assert_eq!(writer.synchronous, 2);
    assert!(writer.foreign_keys);
    assert!(!writer.query_only);
    assert_eq!(writer.wal_autocheckpoint, 1_000);
    assert_eq!(writer.journal_size_limit, 64 * 1024 * 1024);
    assert_eq!(writer.locking_mode.to_ascii_lowercase(), "normal");
    assert_eq!(writer.schema_version, SCHEMA_VERSION);
    assert_eq!(writer.quick_check, "ok");
    assert_eq!(writer.foreign_key_violations, 0);

    let reader = ReaderStore::open(database_path(&directory)).unwrap();
    let read = reader.health().unwrap();
    assert_eq!(read.journal_mode.to_ascii_lowercase(), "wal");
    assert!(read.foreign_keys);
    assert!(read.query_only);
    assert_eq!(read.busy_timeout_ms, 3_000);
}

#[test]
fn lock_impede_segundo_writer_e_liberacao_por_drop() {
    let directory = tempfile::tempdir().unwrap();
    let first = open(&directory);
    let error = Store::open(database_path(&directory)).unwrap_err();
    match error {
        StoreError::WriterAlreadyRunning { path, owner_pid } => {
            assert_eq!(
                path,
                database_path(&directory)
                    .parent()
                    .unwrap()
                    .join("writer.lock")
            );
            assert_eq!(owner_pid, Some(std::process::id()));
        }
        other => panic!("unexpected error: {other:?}"),
    }
    drop(first);
    assert!(Store::open(database_path(&directory)).is_ok());
}

#[test]
fn reader_ve_commit_do_writer_em_wal() {
    let directory = tempfile::tempdir().unwrap();
    let mut writer = open(&directory);
    let reader = ReaderStore::open(database_path(&directory)).unwrap();
    let bot_id = create_bot(&mut writer, 10);
    assert_eq!(reader.get_bot(bot_id).unwrap().bot_id, bot_id);
}

#[test]
fn unicode_path_and_private_permissions() {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("herd ç ç");
    let path = directory.join("state.sqlite3");
    let store = Store::open(&path).unwrap();
    assert!(path.exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&directory).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            std::fs::metadata(directory.join("writer.lock"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
    drop(store);
    assert!(ReaderStore::open(path).is_ok());
}

#[cfg(unix)]
#[test]
fn abertura_restringe_permissoes_de_diretorios_existentes() {
    use std::os::unix::fs::PermissionsExt;

    let root = tempfile::tempdir().unwrap();
    let herd = root.path().join("herd");
    std::fs::create_dir(&herd).unwrap();
    std::fs::set_permissions(&herd, std::fs::Permissions::from_mode(0o755)).unwrap();

    let store = Store::open(herd.join("state.sqlite3")).unwrap();

    assert_eq!(
        std::fs::metadata(&herd).unwrap().permissions().mode() & 0o777,
        0o700
    );
    for name in ["artifacts", "backups"] {
        assert_eq!(
            std::fs::metadata(herd.join(name))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
    }
    drop(store);
}

#[test]
fn migrations_reabrem_idempotentemente_e_reader_rejeita_schema_futuro() {
    let directory = tempfile::tempdir().unwrap();
    let path = database_path(&directory);
    drop(open(&directory));
    drop(open(&directory));
    let connection = Connection::open(&path).unwrap();
    let version: i64 = connection
        .query_row("SELECT user_version FROM pragma_user_version", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(version, SCHEMA_VERSION);
    let future = SCHEMA_VERSION + 1;
    connection
        .pragma_update(None, "user_version", future)
        .unwrap();
    drop(connection);
    assert!(matches!(
        ReaderStore::open(&path),
        Err(StoreError::SchemaVersionNewer {
            found,
            supported
        }) if found == future && supported == SCHEMA_VERSION
    ));
    assert!(matches!(
        Store::open(&path),
        Err(StoreError::SchemaVersionNewer {
            found,
            supported
        }) if found == future && supported == SCHEMA_VERSION
    ));
}

#[test]
fn herd_id_persists_after_renaming_directory() {
    let root = tempfile::tempdir().unwrap();
    let first = root.path().join("herd-a");
    let path = first.join("state.sqlite3");
    {
        let store = Store::open(&path).unwrap();
        assert!(store.path().is_absolute());
    }
    let connection = Connection::open(&path).unwrap();
    let herd_id: String = connection
        .query_row(
            "SELECT value_json FROM meta WHERE key = 'herd_id'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    drop(connection);

    let second = root.path().join("herd-b-renamed");
    std::fs::rename(&first, &second).unwrap();
    let path = second.join("state.sqlite3");
    let connection = Connection::open(&path).unwrap();
    let renamed_herd_id: String = connection
        .query_row(
            "SELECT value_json FROM meta WHERE key = 'herd_id'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(herd_id, renamed_herd_id);
}

#[test]
fn reader_e_read_only_mesmo_com_pragma_defensivo() {
    let directory = tempfile::tempdir().unwrap();
    let path = database_path(&directory);
    drop(open(&directory));
    let connection =
        Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    connection.pragma_update(None, "query_only", "ON").unwrap();
    let error = connection
        .execute(
            "INSERT INTO bots(bot_id, name, created_at_ms, updated_at_ms) VALUES (?1, ?2, ?3, ?3)",
            rusqlite::params![BotId::from_ulid(Ulid::new()).to_string(), "proibido", 1],
        )
        .unwrap_err();
    assert!(matches!(error, rusqlite::Error::SqliteFailure(_, _)));
}

#[test]
fn one_non_terminal_run_per_bot_and_terminal_releases_bot() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let bot_id = create_bot(&mut store, 100);
    let first = run_command(bot_id, 100, None, None);
    let first_id = first.run.run_id;
    store.create_run(first).unwrap();
    let error = store
        .create_run(run_command(bot_id, 101, None, None))
        .unwrap_err();
    assert!(
        matches!(error, StoreError::InvariantViolation(_)),
        "{error:?}"
    );

    let mut event = event(Some(first_id), serde_json::json!({"to": "succeeded"}), 102);
    event.kind = EventKind::RunStateChanged;
    store
        .transition_run(TransitionRunCommand {
            run_id: first_id,
            expected_observed_state: Some(RunState::Unknown),
            desired_state: RunState::Succeeded,
            observed_state: RunState::Succeeded,
            occurred_at_ms: 102,
            started_at_ms: Some(101),
            finished_at_ms: Some(102),
            exit_code: Some(0),
            error_code: None,
            error_message_redacted: None,
            outcome: Some(serde_json::json!({"ok": true})),
            event,
            outbox: None,
            idempotency: None,
        })
        .unwrap();
    assert!(
        store
            .create_run(run_command(bot_id, 103, None, None))
            .is_ok()
    );
}

#[test]
fn idempotencia_repoe_resultado_e_conflita_com_hash_diferente() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let bot_id = create_bot(&mut store, 100);
    let key = IdempotencyKey {
        scope: "cli".to_owned(),
        key: "create-1".to_owned(),
        request_hash: hash("command"),
    };
    let draft = outbox(RunId::from_ulid(Ulid::new()), "effect-1", 100);
    let mut command = run_command(bot_id, 100, Some(key.clone()), Some(draft));
    let run_id = command.run.run_id;
    command.run.request_hash = key.request_hash.clone();
    command.outbox.as_mut().unwrap().aggregate_id = run_id.to_string();
    let first = store.create_run(command.clone()).unwrap();
    let second = store.create_run(command.clone()).unwrap();
    assert_eq!(first, second);
    assert_eq!(
        store
            .timeline(
                run_id,
                &TimelinePage {
                    after_seq: None,
                    limit: 10
                }
            )
            .unwrap()
            .len(),
        1
    );
    let connection = Connection::open(database_path(&directory)).unwrap();
    let count: i64 = connection
        .query_row("SELECT count(*) FROM outbox", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 1);
    drop(connection);

    command.run.request_hash = hash("different");
    command.run.idempotency.as_mut().unwrap().request_hash = hash("different");
    let error = store.create_run(command).unwrap_err();
    assert!(
        matches!(error, StoreError::IdempotencyConflict { .. }),
        "{error:?}"
    );
}

#[test]
fn outbox_failure_rolls_back_run_and_event() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let bot_id = create_bot(&mut store, 100);
    let mut command = run_command(bot_id, 100, None, None);
    let run_id = command.run.run_id;
    let mut conflicting = command
        .outbox
        .clone()
        .unwrap_or_else(|| outbox(run_id, "reserved", 100));
    conflicting.idempotency_key = "reserved".to_owned();
    store
        .enqueue_outbox(NewOutbox {
            draft: conflicting,
            aggregate_seq: 1,
            created_at_ms: 99,
        })
        .unwrap();
    command.outbox = Some(outbox(run_id, "new-effect", 100));
    assert!(store.create_run(command).is_err());
    assert!(matches!(
        store.get_run(run_id),
        Err(StoreError::NotFound("run"))
    ));
    let reader = ReaderStore::open(database_path(&directory)).unwrap();
    assert!(matches!(
        reader.timeline(
            run_id,
            &TimelinePage {
                after_seq: None,
                limit: 10
            }
        ),
        Err(StoreError::NotFound("run"))
    ));
}

#[test]
fn duplicate_events_are_ignored_and_different_content_conflicts() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let bot_id = create_bot(&mut store, 100);
    let run_id = create_run(&mut store, bot_id, 100);
    let mut first = event(Some(run_id), serde_json::json!({"n": 1}), 101);
    first.source_event_id = Some("core-event-1".to_owned());
    first.core_instance_id = Some("instance-1".to_owned());
    first.core_seq = Some(1);
    let one = store
        .record_event(RecordEventCommand {
            event: first.clone(),
            outbox: None,
        })
        .unwrap();
    assert!(one.inserted);

    let mut duplicate = first.clone();
    duplicate.event_id = Ulid::new();
    let two = store
        .record_event(RecordEventCommand {
            event: duplicate,
            outbox: None,
        })
        .unwrap();
    assert!(!two.inserted);
    assert_eq!(one.seq, two.seq);

    let mut changed = first;
    changed.event_id = Ulid::new();
    changed.payload = serde_json::json!({"n": 2});
    assert!(matches!(
        store.record_event(RecordEventCommand {
            event: changed,
            outbox: None
        }),
        Err(StoreError::Conflict(_))
    ));
    assert_eq!(
        store
            .timeline(
                run_id,
                &TimelinePage {
                    after_seq: None,
                    limit: 10
                }
            )
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn timeline_and_audit_are_append_only() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let bot_id = create_bot(&mut store, 100);
    let run_id = create_run(&mut store, bot_id, 100);
    store
        .record_audit(AuditEventInput {
            event_id: Ulid::new(),
            actor: "test".to_owned(),
            action: "run.created".to_owned(),
            resource_type: "run".to_owned(),
            resource_id: run_id.to_string(),
            decision: AuditDecision::Observed,
            policy_version: Some("v1".to_owned()),
            payload: serde_json::json!({}),
            correlation_id: None,
            occurred_at_ms: 100,
        })
        .unwrap();
    let connection = Connection::open(database_path(&directory)).unwrap();
    assert!(
        connection
            .execute("UPDATE run_events SET actor = 'other'", [])
            .is_err()
    );
    assert!(connection.execute("DELETE FROM run_events", []).is_err());
    assert!(
        connection
            .execute("UPDATE audit_events SET actor = 'other'", [])
            .is_err()
    );
    assert!(connection.execute("DELETE FROM audit_events", []).is_err());
    assert!(connection.execute("DELETE FROM bots", []).is_err());
    assert!(connection.execute("DELETE FROM runs", []).is_err());
}

#[test]
fn terminal_binding_has_one_active_per_attempt_and_unique_core_terminal() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let bot_id = create_bot(&mut store, 100);
    let run_id = create_run(&mut store, bot_id, 100);
    let attempt_id = Ulid::new();
    let mut attempt_event = event(Some(run_id), serde_json::json!({"to": "running"}), 101);
    attempt_event.attempt_id = Some(attempt_id);
    let attempt = store
        .start_attempt(StartAttemptCommand {
            attempt_id,
            run_id,
            attempt_no: 1,
            desired_state: RunState::Running,
            observed_state: RunState::Starting,
            started_at_ms: 101,
            event: attempt_event,
            outbox: None,
        })
        .unwrap();
    assert_eq!(attempt.attempt_no, 1);
    assert_eq!(store.get_run(run_id).unwrap().attempt_count, 1);

    let core_id = "core-1".to_owned();
    let terminal_id = "terminal-1".to_owned();
    let binding_id = Ulid::new();
    store
        .bind_terminal(BindTerminalCommand {
            binding_id,
            attempt_id,
            core_id: core_id.clone(),
            core_instance_id: "instance-1".to_owned(),
            machine_id: "machine-1".to_owned(),
            terminal_id: terminal_id.clone(),
            labels: serde_json::json!({"sheeps.herd": "test", "sheeps.run": run_id.to_string()}),
            observed_status: "running".to_owned(),
            bound_at_ms: 102,
        })
        .unwrap();
    assert!(
        store
            .bind_terminal(BindTerminalCommand {
                binding_id: Ulid::new(),
                attempt_id,
                core_id: core_id.clone(),
                core_instance_id: "instance-1".to_owned(),
                machine_id: "machine-1".to_owned(),
                terminal_id: terminal_id.clone(),
                labels: serde_json::json!({}),
                observed_status: "running".to_owned(),
                bound_at_ms: 103,
            })
            .is_err()
    );
    assert_eq!(
        store
            .release_terminal(binding_id, 104)
            .unwrap()
            .released_at_ms,
        Some(104)
    );
}

#[test]
fn outbox_claim_respeita_sequencia_do_agregado() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let draft_2 = OutboxDraft {
        outbox_id: Ulid::new(),
        aggregate_type: "bot".to_owned(),
        aggregate_id: "bot-1".to_owned(),
        kind: "bot.later".to_owned(),
        event_version: 1,
        consumer: "herdr".to_owned(),
        payload: serde_json::json!({"seq": 2}),
        idempotency_key: "bot-2".to_owned(),
        available_at_ms: 100,
    };
    let draft_1 = OutboxDraft {
        outbox_id: Ulid::new(),
        aggregate_type: draft_2.aggregate_type.clone(),
        aggregate_id: draft_2.aggregate_id.clone(),
        kind: "bot.first".to_owned(),
        event_version: 1,
        consumer: draft_2.consumer.clone(),
        payload: serde_json::json!({"seq": 1}),
        idempotency_key: "bot-1".to_owned(),
        available_at_ms: 101,
    };
    let seq_2 = draft_2.outbox_id;
    let seq_1 = draft_1.outbox_id;
    store
        .enqueue_outbox(NewOutbox {
            draft: draft_2,
            aggregate_seq: 2,
            created_at_ms: 100,
        })
        .unwrap();
    store
        .enqueue_outbox(NewOutbox {
            draft: draft_1,
            aggregate_seq: 1,
            created_at_ms: 100,
        })
        .unwrap();
    let claimed = store
        .claim_outbox(ClaimOutbox {
            consumer: "herdr".to_owned(),
            owner: "worker".to_owned(),
            now_ms: 101,
            lease_until_ms: 200,
        })
        .unwrap()
        .unwrap();
    assert_eq!(claimed.outbox_id, seq_1);
    assert_ne!(claimed.outbox_id, seq_2);
}

#[test]
fn outbox_claim_complete_retry_dead_e_unknown() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let bot_id = create_bot(&mut store, 100);
    let draft = outbox(RunId::from_ulid(Ulid::new()), "effect-1", 100);
    let outbox_id = draft.outbox_id;
    let mut command = run_command(bot_id, 100, None, Some(draft));
    command.run.run_id = RunId::from_ulid(Ulid::new());
    let run_id = command.run.run_id;
    command.outbox.as_mut().unwrap().aggregate_id = run_id.to_string();
    command.event.run_id = Some(run_id);
    store.create_run(command).unwrap();

    let claimed = store
        .claim_outbox(ClaimOutbox {
            consumer: "herdr".to_owned(),
            owner: "worker-a".to_owned(),
            now_ms: 100,
            lease_until_ms: 200,
        })
        .unwrap()
        .unwrap();
    assert_eq!(claimed.outbox_id, outbox_id);
    assert_eq!(claimed.state, OutboxState::Inflight);
    assert_eq!(claimed.attempts, 1);
    assert!(
        store
            .claim_outbox(ClaimOutbox {
                consumer: "herdr".to_owned(),
                owner: "worker-b".to_owned(),
                now_ms: 101,
                lease_until_ms: 201,
            })
            .unwrap()
            .is_none()
    );
    let receipt = EffectReceipt {
        consumer: claimed.consumer.clone(),
        key: claimed.idempotency_key.clone(),
        request_hash: claimed.payload_hash.clone(),
        response: serde_json::json!({"accepted": true}),
        completed_at_ms: 102,
    };
    store.complete_outbox(outbox_id, receipt.clone()).unwrap();
    let conflicting_receipt = EffectReceipt {
        consumer: receipt.consumer.clone(),
        key: receipt.key.clone(),
        request_hash: hash("different-effect"),
        response: receipt.response.clone(),
        completed_at_ms: receipt.completed_at_ms + 1,
    };
    assert!(matches!(
        store.complete_outbox(outbox_id, conflicting_receipt),
        Err(StoreError::IdempotencyConflict { .. })
    ));
    store.complete_outbox(outbox_id, receipt).unwrap();
    assert_eq!(
        store.get_outbox(outbox_id).unwrap().state,
        OutboxState::Delivered
    );

    let retry_id = Ulid::new();
    store
        .enqueue_outbox(NewOutbox {
            draft: OutboxDraft {
                outbox_id: retry_id,
                aggregate_type: "test".to_owned(),
                aggregate_id: "retry".to_owned(),
                kind: "test.retry".to_owned(),
                event_version: 1,
                consumer: "herdr".to_owned(),
                payload: serde_json::json!({}),
                idempotency_key: "retry-1".to_owned(),
                available_at_ms: 100,
            },
            aggregate_seq: 10,
            created_at_ms: 100,
        })
        .unwrap();
    store
        .claim_outbox(ClaimOutbox {
            consumer: "herdr".to_owned(),
            owner: "worker".to_owned(),
            now_ms: 100,
            lease_until_ms: 110,
        })
        .unwrap();
    let retried = store
        .retry_outbox(RetryOutbox {
            outbox_id: retry_id,
            now_ms: 101,
            permanent: false,
            error_code: Some("temporary".to_owned()),
            error_message_redacted: Some("try again later".to_owned()),
            policy: RetryPolicy {
                base_delay_ms: 100,
                max_delay_ms: 1_000,
            },
        })
        .unwrap();
    assert_eq!(retried.state, OutboxState::Pending);
    assert_eq!(retried.available_at_ms, 201);
    assert!(
        store
            .claim_outbox(ClaimOutbox {
                consumer: "herdr".to_owned(),
                owner: "worker".to_owned(),
                now_ms: 200,
                lease_until_ms: 300,
            })
            .unwrap()
            .is_none()
    );
    let dead = store
        .retry_outbox(RetryOutbox {
            outbox_id: retry_id,
            now_ms: 201,
            permanent: true,
            error_code: Some("permanent".to_owned()),
            error_message_redacted: None,
            policy: RetryPolicy {
                base_delay_ms: 100,
                max_delay_ms: 1_000,
            },
        })
        .unwrap();
    assert_eq!(dead.state, OutboxState::Dead);

    let unknown_id = Ulid::new();
    store
        .enqueue_outbox(NewOutbox {
            draft: OutboxDraft {
                outbox_id: unknown_id,
                aggregate_type: "test".to_owned(),
                aggregate_id: "unknown".to_owned(),
                kind: "test.unknown".to_owned(),
                event_version: 1,
                consumer: "herdr".to_owned(),
                payload: serde_json::json!({}),
                idempotency_key: "unknown-1".to_owned(),
                available_at_ms: 100,
            },
            aggregate_seq: 11,
            created_at_ms: 100,
        })
        .unwrap();
    let unknown = store
        .mark_outbox_unknown(MarkOutboxUnknown {
            outbox_id: unknown_id,
            now_ms: 201,
            reason_code: "timeout".to_owned(),
            reason_redacted: "ambiguous result".to_owned(),
        })
        .unwrap();
    assert_eq!(unknown.state, OutboxState::Unknown);
    assert!(
        store
            .claim_outbox(ClaimOutbox {
                consumer: "herdr".to_owned(),
                owner: "worker".to_owned(),
                now_ms: 1_000,
                lease_until_ms: 1_100,
            })
            .unwrap()
            .is_none()
    );
}

#[test]
fn lease_expirado_e_recuperado_e_fencing_token_cresce() {
    let directory = tempfile::tempdir().unwrap();
    let path = database_path(&directory);
    let mut store = Store::open(&path).unwrap();
    let first = NewLease {
        lease_id: Ulid::new(),
        resource_type: "workspace".to_owned(),
        resource_key: "repo".to_owned(),
        owner: "worker-a".to_owned(),
        fencing_token: 1,
        acquired_at_ms: 1,
        expires_at_ms: 2,
    };
    let lease_id = first.lease_id;
    store.acquire_lease(first.clone()).unwrap();
    assert!(matches!(
        store.acquire_lease(first),
        Err(StoreError::Conflict(_))
    ));
    drop(store);

    let mut store = Store::open(&path).unwrap();
    assert!(
        store
            .get_active_lease("workspace", "repo", 10)
            .unwrap()
            .is_none()
    );
    let connection = Connection::open(&path).unwrap();
    let released: Option<i64> = connection
        .query_row(
            "SELECT released_at_ms FROM leases WHERE lease_id = ?1",
            [lease_id.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert!(released.is_some());
    drop(connection);
    let mut stale = NewLease {
        lease_id: Ulid::new(),
        resource_type: "workspace".to_owned(),
        resource_key: "repo".to_owned(),
        owner: "worker-b".to_owned(),
        fencing_token: 1,
        acquired_at_ms: 10,
        expires_at_ms: 20,
    };
    assert!(matches!(
        store.acquire_lease(stale.clone()),
        Err(StoreError::InvariantViolation(_))
    ));
    stale.fencing_token = 2;
    assert!(store.acquire_lease(stale).is_ok());
}

#[test]
fn approvals_artifacts_schedules_e_settings() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let bot_id = create_bot(&mut store, 100);
    let run_id = create_run(&mut store, bot_id, 100);
    let approval_id = Ulid::new();
    let mut approval_event = event(Some(run_id), serde_json::json!({"action": "deploy"}), 101);
    approval_event.kind = EventKind::ApprovalRequested;
    let approval = store
        .request_approval(NewApproval {
            approval_id,
            run_id,
            action: "deploy".to_owned(),
            payload: serde_json::json!({"target": "staging"}),
            policy_version: "v1".to_owned(),
            requested_by: "worker".to_owned(),
            requested_at_ms: 101,
            expires_at_ms: Some(200),
            event: approval_event,
            outbox: None,
        })
        .unwrap();
    assert_eq!(approval.state, ApprovalState::Pending);
    let decided = store
        .decide_approval(DecideApprovalCommand {
            approval_id,
            expected_state: ApprovalState::Pending,
            approved: true,
            decided_by: "human".to_owned(),
            decision_reason: Some("ok".to_owned()),
            decided_at_ms: 102,
        })
        .unwrap();
    assert_eq!(decided.state, ApprovalState::Approved);
    assert_eq!(
        store.consume_approval(approval_id, 103).unwrap().state,
        ApprovalState::Consumed
    );

    let artifact_id = Ulid::new();
    let artifact = store
        .record_artifact(NewArtifact {
            artifact_id,
            run_id,
            attempt_id: None,
            kind: "report".to_owned(),
            relative_path: "reports/result.json".to_owned(),
            sha256: hash("artifact"),
            size_bytes: 42,
            media_type: Some("application/json".to_owned()),
            created_at_ms: 103,
        })
        .unwrap();
    assert_eq!(
        artifact.verification_state,
        ArtifactVerificationState::Pending
    );
    assert_eq!(
        store
            .verify_artifact(artifact_id, true, 104)
            .unwrap()
            .verification_state,
        ArtifactVerificationState::Verified
    );
    assert!(
        store
            .record_artifact(NewArtifact {
                artifact_id: Ulid::new(),
                run_id,
                attempt_id: None,
                kind: "report".to_owned(),
                relative_path: "../escape".to_owned(),
                sha256: hash("artifact"),
                size_bytes: 1,
                media_type: None,
                created_at_ms: 104,
            })
            .is_err()
    );

    let schedule_id = Ulid::new();
    let schedule = store
        .create_schedule(NewSchedule {
            schedule_id,
            bot_id,
            name: "daily".to_owned(),
            cron: "0 9 * * *".to_owned(),
            timezone: "UTC".to_owned(),
            payload: serde_json::json!({"task": "review"}),
            state: ScheduleState::Enabled,
            next_fire_at_ms: Some(150),
            missed_policy: MissedPolicy::Skip,
            created_at_ms: 100,
        })
        .unwrap();
    assert_eq!(store.list_due_schedules(150, 10).unwrap().len(), 1);
    assert_eq!(
        store
            .mark_schedule_fired(MarkScheduleFired {
                schedule_id,
                expected_next_fire_at_ms: 150,
                fired_at_ms: 150,
                next_fire_at_ms: Some(250),
            })
            .unwrap()
            .last_fire_at_ms,
        Some(150)
    );
    assert!(matches!(
        store.mark_schedule_fired(MarkScheduleFired {
            schedule_id,
            expected_next_fire_at_ms: 150,
            fired_at_ms: 151,
            next_fire_at_ms: None,
        }),
        Err(StoreError::Conflict(_))
    ));
    assert_eq!(schedule.state, ScheduleState::Enabled);

    store
        .set_setting(SetSetting {
            key: "ui.theme".to_owned(),
            value: serde_json::json!("dark"),
            updated_at_ms: 110,
        })
        .unwrap();
    assert_eq!(
        store.get_setting("ui.theme").unwrap().unwrap().value,
        serde_json::json!("dark")
    );
}

#[test]
fn backup_online_e_restore_validado_com_rollback() {
    let directory = tempfile::tempdir().unwrap();
    let path = database_path(&directory);
    let backups = directory.path().join("backups");
    let mut store = Store::open(&path).unwrap();
    let bot_id = create_bot(&mut store, 100);
    let run_id = RunId::from_ulid(Ulid::new());
    let draft = outbox(run_id, "backup-effect", 100);
    let mut command = run_command(bot_id, 101, None, Some(draft));
    let run_id = command.run.run_id;
    command.outbox.as_mut().unwrap().aggregate_id = run_id.to_string();
    store.create_run(command).unwrap();
    let backup = backup_database(&path, &backups, &BackupOptions::default()).unwrap();
    assert!(backup.database_path.exists());
    assert!(backup.manifest_path.exists());
    assert_eq!(backup.manifest.run_count, 1);
    assert_eq!(backup.manifest.outbox_pending_count, 1);
    assert!(backup.manifest.artifacts_external);
    assert!(!backup.manifest.secrets_exported);
    // The writer remains usable after the backup.
    store
        .set_setting(SetSetting {
            key: "after.backup".to_owned(),
            value: serde_json::json!(true),
            updated_at_ms: 102,
        })
        .unwrap();
    drop(store);

    let restored =
        restore_database(&path, &backup.database_path, &BackupOptions::default()).unwrap();
    assert!(restored.rollback_path.as_ref().unwrap().exists());
    assert_eq!(restored.quarantined_outbox, 1);
    let reader = ReaderStore::open(&path).unwrap();
    assert_eq!(reader.get_run(run_id).unwrap().run_id, run_id);
    let connection = Connection::open(&path).unwrap();
    let state: String = connection
        .query_row(
            "SELECT state FROM outbox WHERE idempotency_key = 'backup-effect'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(state, "unknown");
}

#[test]
fn restore_rejeita_backup_adulterado() {
    let directory = tempfile::tempdir().unwrap();
    let path = database_path(&directory);
    let backups = directory.path().join("backups");
    let store = Store::open(&path).unwrap();
    let backup = store.backup(&backups, &BackupOptions::default()).unwrap();
    drop(store);

    let tampered = directory.path().join("tampered.sqlite3");
    let mut bytes = std::fs::read(&backup.database_path).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0xff;
    std::fs::write(&tampered, bytes).unwrap();
    std::fs::copy(
        &backup.manifest_path,
        format!("{}.manifest.json", tampered.display()),
    )
    .unwrap();
    let target = directory.path().join("restored").join("state.sqlite3");
    assert!(matches!(
        restore_database(&target, &tampered, &BackupOptions::default()),
        Err(StoreError::Restore(_))
    ));
}

#[test]
fn backoff_property_does_not_overflow_and_respects_cap() {
    proptest::proptest!(|(base in 1_i64..100_000, cap in 1_i64..1_000_000, attempt in 1_u32..100)| {
        let result = sheeps_store::validation::exponential_backoff(attempt, base, cap);
        proptest::prop_assert!(result >= 0);
        proptest::prop_assert!(result <= cap);
    });
}
