use rusqlite::{Connection, OptionalExtension};
use rusqlite_migration::{M, Migrations};
use sheeps_store::migrations::{migrations, migrations_through};

#[test]
fn every_version_jump_and_reopen_are_valid() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrations_through(1).to_latest(&mut connection).unwrap();
    let version: i64 = connection
        .query_row("SELECT user_version FROM pragma_user_version", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(version, 1);
    assert!(connection.table_exists(None, "runs").unwrap());
    assert!(!connection.table_exists(None, "approvals").unwrap());

    migrations().to_latest(&mut connection).unwrap();
    migrations().to_latest(&mut connection).unwrap();
    assert!(connection.table_exists(None, "approvals").unwrap());
    let violations: i64 = connection
        .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(violations, 0);
}

#[test]
fn failed_migration_does_not_leave_partial_same_version() {
    let mut connection = Connection::open_in_memory().unwrap();
    let broken = Migrations::new(vec![
        M::up("CREATE TABLE committed(value INTEGER);"),
        M::up("CREATE TABLE partial(value INTEGER); THIS IS NOT SQL;"),
        M::up("CREATE TABLE never_created(value INTEGER);"),
    ]);
    assert!(broken.to_latest(&mut connection).is_err());
    let version: i64 = connection
        .query_row("SELECT user_version FROM pragma_user_version", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(version, 0);
    assert!(!connection.table_exists(None, "committed").unwrap());
    assert!(!connection.table_exists(None, "partial").unwrap());
    assert!(!connection.table_exists(None, "never_created").unwrap());
}

#[test]
fn future_schema_is_rejected_by_the_library() {
    let mut connection = Connection::open_in_memory().unwrap();
    connection.pragma_update(None, "user_version", 99).unwrap();
    assert!(migrations().to_latest(&mut connection).is_err());
    let version: i64 = connection
        .query_row("SELECT user_version FROM pragma_user_version", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(version, 99);
}

#[test]
fn quick_check_and_foreign_key_check_are_available() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrations().to_latest(&mut connection).unwrap();
    let quick: String = connection
        .query_row("PRAGMA quick_check", [], |row| row.get(0))
        .unwrap();
    assert_eq!(quick, "ok");
    let violation: Option<String> = connection
        .query_row("PRAGMA foreign_key_check", [], |row| row.get(0))
        .optional()
        .unwrap();
    assert!(violation.is_none());
}

#[test]
fn fts5_and_episodes_are_in_schema() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrations().to_latest(&mut connection).unwrap();
    let indexed: i64 = connection
        .query_row("SELECT count(*) FROM memory_fts", [], |row| row.get(0))
        .unwrap();
    assert_eq!(indexed, 0);
    assert!(connection.table_exists(None, "memory_record").unwrap());
    assert!(connection.table_exists(None, "episode").unwrap());
    assert!(connection.table_exists(None, "memory_projection").unwrap());
}

#[test]
fn upgrade_from_v15_to_v18_creates_all_tables_and_is_idempotent() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrations_through(15).to_latest(&mut connection).unwrap();
    let v15: i64 = connection
        .query_row("SELECT user_version FROM pragma_user_version", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(v15, 15);
    assert!(!connection.table_exists(None, "chat_artifacts").unwrap());
    assert!(!connection.table_exists(None, "purge_queue").unwrap());
    assert!(!connection.table_exists(None, "browser_audit_log").unwrap());

    migrations().to_latest(&mut connection).unwrap();
    migrations().to_latest(&mut connection).unwrap();
    let v18: i64 = connection
        .query_row("SELECT user_version FROM pragma_user_version", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(v18, 18);

    for table in [
        "chat_artifacts",
        "workspaces",
        "pastures",
        "teams",
        "channels",
        "steward_bindings",
        "sheep_shares",
        "routines",
        "template_drafts",
        "intent_tickets",
        "frozen_plans",
        "purge_queue",
        "browser_profile_auth",
        "browser_grants",
        "browser_audit_log",
    ] {
        assert!(
            connection.table_exists(None, table).unwrap(),
            "missing table {table}"
        );
    }
}
