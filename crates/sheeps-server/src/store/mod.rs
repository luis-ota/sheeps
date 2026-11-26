//! Durable edge store: one isolated writer, immediate transactions.
//!
//! This prototype deliberately does not open the coordinator's `state.sqlite3`
//! and creates no second writer on it. It uses a separate automation database;
//! production integration must replace this store with `StorePort` adapters.
//! Every acceptance decision (`delivery` + `work_item` + `audit`) happens in a
//! single transaction.

pub mod approvals;
pub mod audit;
pub mod deliveries;
pub mod queue;
pub mod schedule;
pub mod schema;
pub mod wake;

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, Transaction, TransactionBehavior};

use crate::error::{ServerError, ServerResult};

/// Store transaction, always `BEGIN IMMEDIATE`.
pub(crate) type Tx<'a> = Transaction<'a>;

/// Edge write handle.
pub struct ServerStore {
    connection: Connection,
    path: PathBuf,
}

impl std::fmt::Debug for ServerStore {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ServerStore")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl ServerStore {
    /// Opens (or creates) the database and applies the idempotent edge schema.
    pub fn open(path: impl Into<PathBuf>) -> ServerResult<Self> {
        let path = path.into();
        if path.as_os_str().is_empty() {
            return Err(ServerError::BadRequest("empty store path"));
        }
        if path
            .file_name()
            .and_then(|value| value.to_str())
            .is_some_and(|value| value == "state.sqlite3")
        {
            return Err(ServerError::BadRequest(
                "isolated prototype must not open the coordinator state.sqlite3",
            ));
        }
        let connection = Connection::open(&path)?;
        configure(&connection, true)?;
        connection.execute_batch(schema::SCHEMA)?;
        Ok(Self { connection, path })
    }

    /// In-memory database for contract tests, without touching real state.
    pub fn open_memory() -> ServerResult<Self> {
        let connection = Connection::open_in_memory()?;
        configure(&connection, false)?;
        connection.execute_batch(schema::SCHEMA)?;
        Ok(Self {
            connection,
            path: PathBuf::from(":memory:"),
        })
    }

    /// Path of the open database.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Opens an immediate transaction. No external effect inside it.
    pub fn transaction(&mut self) -> ServerResult<Tx<'_>> {
        self.connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(ServerError::from)
    }

    /// Readiness probe (`readyz`).
    pub fn ping(&self) -> ServerResult<()> {
        self.connection
            .query_row("SELECT 1", [], |row| row.get::<_, i64>(0))?;
        Ok(())
    }

    /// Short read connection for queries without a transaction.
    pub(crate) fn connection(&self) -> &Connection {
        &self.connection
    }

    /// Verifies the whole audit chain.
    pub fn audit_chain_ok(&self) -> ServerResult<bool> {
        audit::chain_ok(&self.connection)
    }

    /// Verifies the chain and its head against an external anchor.
    pub fn audit_chain_ok_against(&self, anchor: &str) -> ServerResult<bool> {
        audit::chain_ok_against(&self.connection, Some(anchor))
    }

    /// Current audit head to store as an external completeness anchor.
    pub fn audit_head_hash(&self) -> ServerResult<String> {
        audit::head_hash(&self.connection)
    }

    /// Row count of a known table (metrics and tests).
    pub fn count(&self, table: Table) -> ServerResult<i64> {
        let sql = format!("SELECT COUNT(*) FROM {table}", table = table.as_sql());
        let count = self
            .connection
            .query_row(&sql, [], |row| row.get::<_, i64>(0))?;
        Ok(count)
    }

    /// Runs a passive WAL checkpoint (graceful shutdown).
    pub fn checkpoint(&self) -> ServerResult<()> {
        self.connection
            .query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |row| {
                row.get::<_, i64>(0)
            })?;
        Ok(())
    }
}

/// Tables exposed for diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Table {
    /// Accepted webhook deliveries.
    Deliveries,
    /// Durable work item queue.
    WorkItems,
    /// Schedule occurrence ledger.
    Occurrences,
    /// Automation domain events.
    Events,
    /// Wake requests.
    Wakes,
    /// Approval gates.
    Approvals,
    /// Audit chain.
    Audit,
}

impl Table {
    /// Fixed SQL name; never comes from user input.
    pub const fn as_sql(self) -> &'static str {
        match self {
            Self::Deliveries => "webhook_deliveries",
            Self::WorkItems => "work_items",
            Self::Occurrences => "schedule_occurrences",
            Self::Events => "automation_events",
            Self::Wakes => "wake_requests",
            Self::Approvals => "automation_approvals",
            Self::Audit => "automation_audit",
        }
    }
}

fn configure(connection: &Connection, durable: bool) -> ServerResult<()> {
    connection.busy_timeout(Duration::from_millis(5_000))?;
    connection.pragma_update(None, "foreign_keys", "ON")?;
    connection.pragma_update(None, "synchronous", "FULL")?;
    if durable {
        connection.pragma_update(None, "journal_mode", "WAL")?;
    }
    Ok(())
}

/// Current instant in milliseconds since the Unix epoch.
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(i64::MAX as u128) as i64
}

/// Generates a canonical ULID identifier for edge resources.
pub fn new_id(prefix: &str) -> String {
    format!("{prefix}{id}", id = ulid::Ulid::new())
}

/// Parses and validates a simple external id (no `:` or control chars).
pub(crate) fn parse_id<'a>(field: &'static str, value: &'a str) -> ServerResult<&'a str> {
    if value.is_empty() || value.len() > 128 || value.chars().any(char::is_whitespace) {
        return Err(ServerError::BadRequest(field));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_is_idempotent_and_database_survives_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("automation.sqlite3");
        {
            let store = ServerStore::open(&path).unwrap();
            store.ping().unwrap();
            assert_eq!(store.count(Table::WorkItems).unwrap(), 0);
        }
        let reopened = ServerStore::open(&path).unwrap();
        assert!(reopened.audit_chain_ok().unwrap());
    }

    #[test]
    fn in_memory_database_needs_no_directory() {
        let store = ServerStore::open_memory().unwrap();
        assert_eq!(store.count(Table::Audit).unwrap(), 0);
    }

    #[test]
    fn empty_path_is_rejected() {
        assert!(ServerStore::open("").is_err());
    }

    #[test]
    fn coordinator_state_is_rejected() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("state.sqlite3");
        assert!(ServerStore::open(&path).is_err());
        assert!(!path.exists());
    }
}
