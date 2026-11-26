use rusqlite::{Connection, OptionalExtension};
use rusqlite_migration::{M, Migrations};
use sheeps_store::migrations::migrations;

#[test]
fn cada_salto_de_versao_e_reabertura_sao_validos() {
    let mut connection = Connection::open_in_memory().unwrap();
    Migrations::new(vec![M::up(include_str!("../src/migrations/0001_core.sql"))])
        .to_latest(&mut connection)
        .unwrap();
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
fn migration_com_falha_nao_deixa_parcial_da_mesma_versao() {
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
fn schema_futuro_e_rejeitado_pela_library() {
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
fn quick_check_e_foreign_key_check_estao_disponiveis() {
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
fn fts5_e_episodios_estao_no_schema() {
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
