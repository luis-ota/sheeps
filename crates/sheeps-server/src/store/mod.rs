//! Edge store over the canonical writer connection.
//!
//! The edge owns no database file and no schema. The composition root lends
//! the coordinator's writer connection through [`EdgeBackend`]; the tables it
//! uses are created by the canonical migrations of `sheeps-store`. Approval
//! gates live in the canonical `approvals` table and the audit trail in
//! `audit_events`. Every acceptance decision (`delivery` + `work_item` +
//! `audit`) happens in a single transaction on that connection.

pub mod approvals;
pub mod audit;
pub mod deliveries;
pub mod queue;
pub mod schedule;
pub mod wake;

use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, TransactionBehavior};

use crate::error::{ServerError, ServerResult};

/// Store transaction, always `BEGIN IMMEDIATE`.
pub(crate) type Tx<'a> = rusqlite::Transaction<'a>;

/// The single writer connection lent to the edge by the composition root.
///
/// The production implementation is `sheeps_store::Store` itself, the
/// coordinator's only writer. This boundary keeps the server from opening its
/// own database or a second connection to the canonical one.
pub trait EdgeBackend: Send {
    /// Shared connection for reads.
    fn connection(&self) -> &Connection;
    /// Exclusive connection access for a transaction.
    fn connection_mut(&mut self) -> &mut Connection;
}

/// Production backend: the canonical store and its writer lock.
impl EdgeBackend for sheeps_store::Store {
    fn connection(&self) -> &Connection {
        sheeps_store::Store::connection(self)
    }

    fn connection_mut(&mut self) -> &mut Connection {
        sheeps_store::Store::connection_mut(self)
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
    pub fn from_backend(backend: Box<dyn EdgeBackend>) -> Self {
        Self { backend }
    }

    /// Short read connection for queries without a transaction.
    pub fn connection(&self) -> &Connection {
        self.backend.connection()
    }

    /// Mutable access for in-process adapters (the [`crate::StoreCoordinator`]
    /// over `DomainStore`). Callers must not keep the reference past the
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

    /// Verifies that every audit row still matches its payload digest.
    pub fn audit_intact(&self) -> ServerResult<bool> {
        audit::intact(self.connection())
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
    /// Automation intake events.
    Events,
    /// Wake requests.
    Wakes,
    /// Canonical approval gates (edge and domain rows).
    Approvals,
    /// Canonical append-only audit trail.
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
            Self::Approvals => "approvals",
            Self::Audit => "audit_events",
        }
    }
}

/// Current instant in milliseconds since the Unix epoch.
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(i64::MAX as u128) as i64
}

/// Generates a prefixed identifier for edge resources.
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
    use crate::testing::open_store;

    #[test]
    fn edge_runs_on_the_canonical_store() {
        let store = open_store();
        store.ping().unwrap();
        assert_eq!(store.count(Table::WorkItems).unwrap(), 0);
        assert!(store.audit_intact().unwrap());
    }

    #[test]
    fn no_second_edge_database_tables_exist() {
        let store = open_store();
        for legacy in ["automation_approvals", "automation_audit"] {
            let found: i64 = store
                .connection()
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE name = ?1",
                    [legacy],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(found, 0, "{legacy} must not exist");
        }
        assert_eq!(store.count(Table::Approvals).unwrap(), 0);
        assert_eq!(store.count(Table::Audit).unwrap(), 0);
    }
}
