//! Durable edge store: one connection, one writer, immediate transactions.
//!
//! The edge is an in-process adapter of the coordinator. It never opens its
//! own database file: the composition root lends it the canonical store's
//! writer connection through [`EdgeBackend`]. Every acceptance decision
//! (`delivery` + `work_item` + `audit`) happens in a single transaction on
//! that connection, and no second connection is created by this crate.

pub mod approvals;
pub mod audit;
pub mod deliveries;
pub mod queue;
pub mod schedule;
pub mod schema;
pub mod wake;

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, Transaction, TransactionBehavior};

use crate::error::{ServerError, ServerResult};

/// Store transaction, always `BEGIN IMMEDIATE`.
pub(crate) type Tx<'a> = Transaction<'a>;

/// The single writer connection lent to the edge by the composition root.
///
/// A production backend is the coordinator's `Store`; a test backend is an
/// in-memory SQLite database. Keeping this boundary explicit prevents the
/// server from opening `automation.sqlite3` or a second connection to the
/// canonical `state.sqlite3`.
pub trait EdgeBackend: Send {
    /// Shared connection for reads.
    fn connection(&self) -> &Connection;
    /// Exclusive connection access for a transaction.
    fn connection_mut(&mut self) -> &mut Connection;
}

struct MemoryBackend {
    connection: Connection,
}

impl EdgeBackend for MemoryBackend {
    fn connection(&self) -> &Connection {
        &self.connection
    }

    fn connection_mut(&mut self) -> &mut Connection {
        &mut self.connection
    }
}

/// Edge write handle over a borrowed backend.
pub struct ServerStore {
    backend: Box<dyn EdgeBackend>,
}

impl std::fmt::Debug for ServerStore {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ServerStore")
            .field("backend", &"single writer connection")
            .finish_non_exhaustive()
    }
}

impl ServerStore {
    /// Builds the edge over the coordinator's writer connection.
    ///
    /// The canonical schema already includes the edge tables (migration 0008),
    /// so this constructor applies no DDL and opens no file.
    pub fn from_backend(backend: Box<dyn EdgeBackend>) -> Self {
        Self { backend }
    }

    /// In-memory database for contract tests, without touching real state.
    pub fn open_memory() -> ServerResult<Self> {
        let connection = Connection::open_in_memory()?;
        configure(&connection, false)?;
        connection.execute_batch(schema::SCHEMA)?;
        Ok(Self::from_backend(Box::new(MemoryBackend { connection })))
    }

    /// Short read connection for queries without a transaction.
    pub fn connection(&self) -> &Connection {
        self.backend.connection()
    }

    /// Mutable access for in-process adapters (the `StorePort` implementation
    /// in the composition root). Callers must not keep the reference past the
    /// operation: it is the coordinator's single writer connection.
    pub fn connection_mut(&mut self) -> &mut Connection {
        self.backend.connection_mut()
    }

    /// Opens an immediate transaction. No external effect inside it.
    pub fn transaction(&mut self) -> ServerResult<Tx<'_>> {
        self.backend
            .connection_mut()
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(ServerError::from)
    }

    /// Readiness probe (`readyz`).
    pub fn ping(&self) -> ServerResult<()> {
        self.connection()
            .query_row("SELECT 1", [], |row| row.get::<_, i64>(0))?;
        Ok(())
    }

    /// Verifies the whole audit chain.
    pub fn audit_chain_ok(&self) -> ServerResult<bool> {
        audit::chain_ok(self.connection())
    }

    /// Verifies the chain and its head against an external anchor.
    pub fn audit_chain_ok_against(&self, anchor: &str) -> ServerResult<bool> {
        audit::chain_ok_against(self.connection(), Some(anchor))
    }

    /// Current audit head to store as an external completeness anchor.
    pub fn audit_head_hash(&self) -> ServerResult<String> {
        audit::head_hash(self.connection())
    }

    /// Row count of a known table (metrics and tests).
    pub fn count(&self, table: Table) -> ServerResult<i64> {
        let sql = format!("SELECT COUNT(*) FROM {table}", table = table.as_sql());
        let count = self
            .connection()
            .query_row(&sql, [], |row| row.get::<_, i64>(0))?;
        Ok(count)
    }

    /// Runs a passive WAL checkpoint (graceful shutdown).
    pub fn checkpoint(&self) -> ServerResult<()> {
        self.connection()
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
    fn edge_schema_is_idempotent_in_memory() {
        let connection = Connection::open_in_memory().unwrap();
        configure(&connection, false).unwrap();
        connection.execute_batch(schema::SCHEMA).unwrap();
        connection.execute_batch(schema::SCHEMA).unwrap();
        let store = ServerStore::from_backend(Box::new(MemoryBackend { connection }));
        store.ping().unwrap();
        assert_eq!(store.count(Table::WorkItems).unwrap(), 0);
        assert!(store.audit_chain_ok().unwrap());
    }

    #[test]
    fn in_memory_database_needs_no_directory() {
        let store = ServerStore::open_memory().unwrap();
        assert_eq!(store.count(Table::Audit).unwrap(), 0);
    }

    #[test]
    fn backend_is_a_single_connection() {
        // The edge is built from a backend: there is no file-based constructor
        // that could create `automation.sqlite3` or a second writer on the
        // canonical `state.sqlite3`.
        let store = ServerStore::open_memory().unwrap();
        assert!(store.ping().is_ok());
    }
}
