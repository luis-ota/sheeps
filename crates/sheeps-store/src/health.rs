//! Health check without payloads or terminal content.

use rusqlite::Connection;

use crate::StoreError;
use crate::connection::{MIN_SQLITE_VERSION, schema_version};
use crate::migrations::SCHEMA_VERSION;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthReport {
    pub sqlite_version: &'static str,
    pub minimum_sqlite_version: &'static str,
    pub schema_version: i64,
    pub supported_schema_version: i64,
    pub journal_mode: String,
    pub synchronous: i64,
    pub foreign_keys: bool,
    pub busy_timeout_ms: i64,
    pub query_only: bool,
    pub wal_autocheckpoint: i64,
    pub journal_size_limit: i64,
    pub locking_mode: String,
    pub quick_check: String,
    pub foreign_key_violations: usize,
    pub page_count: i64,
    pub freelist_count: i64,
}

pub(crate) fn health(connection: &Connection) -> Result<HealthReport, StoreError> {
    let quick_check: String = connection.query_row("PRAGMA quick_check", [], |row| row.get(0))?;
    let foreign_key_violations = {
        let mut statement = connection.prepare("PRAGMA foreign_key_check")?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        let mut count = 0_usize;
        for row in rows {
            row?;
            count += 1;
        }
        count
    };
    let journal_mode: String =
        connection.pragma_query_value(None, "journal_mode", |row| row.get(0))?;
    let synchronous = connection.pragma_query_value(None, "synchronous", |row| row.get(0))?;
    let foreign_keys =
        connection.pragma_query_value(None, "foreign_keys", |row| row.get::<_, i64>(0))? != 0;
    let busy_timeout_ms = connection.pragma_query_value(None, "busy_timeout", |row| row.get(0))?;
    let query_only =
        connection.pragma_query_value(None, "query_only", |row| row.get::<_, i64>(0))? != 0;
    let wal_autocheckpoint =
        connection.pragma_query_value(None, "wal_autocheckpoint", |row| row.get(0))?;
    let journal_size_limit =
        connection.pragma_query_value(None, "journal_size_limit", |row| row.get(0))?;
    let locking_mode: String =
        connection.pragma_query_value(None, "locking_mode", |row| row.get(0))?;
    let page_count = connection.pragma_query_value(None, "page_count", |row| row.get(0))?;
    let freelist_count = connection.pragma_query_value(None, "freelist_count", |row| row.get(0))?;
    let version = schema_version(connection)?;

    Ok(HealthReport {
        sqlite_version: rusqlite::version(),
        minimum_sqlite_version: MIN_SQLITE_VERSION,
        schema_version: version,
        supported_schema_version: SCHEMA_VERSION,
        journal_mode,
        synchronous,
        foreign_keys,
        busy_timeout_ms,
        query_only,
        wal_autocheckpoint,
        journal_size_limit,
        locking_mode,
        quick_check,
        foreign_key_violations,
        page_count,
        freelist_count,
    })
}
