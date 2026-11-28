//! Handle of the single writer. The connection is neither cloned nor shared.

use std::path::{Path, PathBuf};

use rusqlite::Connection;

use crate::StoreError;
use crate::connection::{
    acquire_writer_lock, count_expired_inflight, initialize_meta, now_ms, open_writer_connection,
    prepare_database_path, recover_expired_leases, set_private_directory_permissions,
    validate_database,
};
use crate::health::{self, HealthReport};
use crate::model::OpenReport;

/// Owner of the read-write connection and of the herd lock.
///
/// Drop closes the connection before releasing the lock (field order). The handle
/// deliberately does not implement `Clone`; the coordinator must keep this value on a single
/// owning thread that receives commands through a channel.
pub struct Store {
    path: PathBuf,
    connection: Connection,
    _writer_lock: crate::connection::WriterLock,
}

impl std::fmt::Debug for Store {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Store")
            .field("path", &self.path)
            .field("schema_version", &crate::migrations::SCHEMA_VERSION)
            .finish_non_exhaustive()
    }
}

impl Store {
    /// Opens or creates the database, acquires the lock and applies pending migrations.
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, StoreError> {
        Self::open_with_report(path).map(|(store, _)| store)
    }

    /// Opening with recovery counts for coordinator logs/metrics.
    pub fn open_with_report(path: impl Into<PathBuf>) -> Result<(Self, OpenReport), StoreError> {
        let path = prepare_database_path(&path.into())?;
        let directory = path
            .parent()
            .ok_or_else(|| StoreError::InvalidPath("database has no directory".to_owned()))?;
        let writer_lock = acquire_writer_lock(directory)?;
        prepare_herd_subdirectories(directory)?;
        let mut connection = open_writer_connection(&path)?;
        let now = now_ms();
        initialize_meta(&connection, now)?;

        let transaction =
            connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let recovered_leases = recover_expired_leases(&transaction, now)?;
        transaction.commit()?;
        validate_database(&connection)?;
        let expired_inflight_outbox = count_expired_inflight(&connection, now)?;
        tracing::debug!(
            path = %path.display(),
            recovered_leases,
            expired_inflight_outbox,
            "store writer opened"
        );

        Ok((
            Self {
                path,
                connection,
                _writer_lock: writer_lock,
            },
            OpenReport {
                recovered_leases,
                expired_inflight_outbox,
            },
        ))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn health(&self) -> Result<HealthReport, StoreError> {
        health::health(&self.connection)
    }

    pub fn checkpoint(&self) -> Result<(), StoreError> {
        self.connection
            .pragma_query_value(None, "wal_checkpoint(PASSIVE)", |row| row.get::<_, i64>(0))?;
        Ok(())
    }

    /// Read access to the single writer connection.
    ///
    /// Adapters that run inside the coordinator process (the HTTP edge, the
    /// autonomy worker and the `StorePort` adapter) must use this connection.
    /// Opening a second connection to the same file would create a second
    /// writer and defeat the writer lock held by this handle.
    pub fn connection(&self) -> &Connection {
        &self.connection
    }

    /// Mutable access to the single writer connection, for in-process
    /// adapters that own a transaction through it.
    pub fn connection_mut(&mut self) -> &mut Connection {
        &mut self.connection
    }

    pub(crate) fn transaction(&mut self) -> Result<rusqlite::Transaction<'_>, StoreError> {
        Ok(self
            .connection
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?)
    }
}

fn prepare_herd_subdirectories(directory: &Path) -> Result<(), StoreError> {
    for name in ["artifacts", "backups"] {
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder
            .create(directory.join(name))
            .map_err(StoreError::from_io)?;
        set_private_directory_permissions(&directory.join(name))?;
    }
    Ok(())
}
