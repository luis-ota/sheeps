//! SQLite home for the run budget and quota ledgers.
//!
//! Each ledger keeps its complete state as one JSON document in one row. A
//! save replaces that row inside a transaction, so a reader sees either the
//! previous state or the new one. The ledgers decide when to save and roll
//! back on failure; this module only moves bytes.

use std::fmt;
#[cfg(test)]
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

#[cfg(test)]
use rusqlite::OptionalExtension;

use crate::error::{ToolError, ToolResult};

#[cfg(test)]
const LIMIT_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS limit_state (
    name TEXT PRIMARY KEY NOT NULL,
    body TEXT NOT NULL CHECK(json_valid(body))
);
";

/// One private SQLite file holding named ledger states.
pub(crate) struct LimitStore {
    connection: Mutex<rusqlite::Connection>,
}

impl LimitStore {
    /// Open or create the store at `path`. The path follows the same rules as
    /// every other production SQLite file: absolute, private, and not a URI.
    #[cfg(test)]
    pub(crate) fn open(path: &Path) -> ToolResult<Self> {
        let path = crate::sqlite_path::private_file(path)?;
        let connection =
            rusqlite::Connection::open(path).map_err(|_| ToolError::Internal("limit_store"))?;
        connection
            .execute_batch(LIMIT_SCHEMA)
            .map_err(|_| ToolError::Internal("limit_store"))?;
        Ok(Self {
            connection: Mutex::new(connection),
        })
    }

    /// Stored body for `name`, if any.
    #[cfg(test)]
    pub(crate) fn load(&self, name: &str) -> ToolResult<Option<String>> {
        let connection = self.locked()?;
        connection
            .query_row(
                "SELECT body FROM limit_state WHERE name = ?1",
                [name],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(|_| ToolError::Internal("limit_store"))
    }

    /// Replace the body for `name` in one committed transaction.
    pub(crate) fn save(&self, name: &str, body: &str) -> ToolResult<()> {
        let mut connection = self.locked()?;
        let transaction = connection
            .transaction()
            .map_err(|_| ToolError::Internal("limit_store"))?;
        transaction
            .execute(
                "INSERT INTO limit_state (name, body) VALUES (?1, ?2) \
                 ON CONFLICT(name) DO UPDATE SET body = excluded.body",
                rusqlite::params![name, body],
            )
            .map_err(|_| ToolError::Internal("limit_store"))?;
        transaction
            .commit()
            .map_err(|_| ToolError::Internal("limit_store"))
    }

    fn locked(&self) -> ToolResult<MutexGuard<'_, rusqlite::Connection>> {
        self.connection
            .lock()
            .map_err(|_| ToolError::Internal("limit_store"))
    }
}

impl fmt::Debug for LimitStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LimitStore").finish_non_exhaustive()
    }
}
