use thiserror::Error;

/// Sheeps persistence errors.
///
/// The public variant carries no command/event payload. SQLite errors are
/// converted by category to avoid leaking driver messages into the data.
#[derive(Debug, Error)]
pub enum StoreError {
    #[error("invalid database path: {0}")]
    InvalidPath(String),

    #[error("writer is already active for {path} (PID {owner_pid})", owner_pid = owner_pid.map(|pid| pid.to_string()).unwrap_or_else(|| "unknown".to_owned()))]
    WriterAlreadyRunning {
        path: std::path::PathBuf,
        owner_pid: Option<u32>,
    },

    #[error("database not initialized yet: {0}")]
    NotInitialized(std::path::PathBuf),

    #[error("schema {found} is newer than supported ({supported}); update the coordinator")]
    SchemaVersionNewer { found: i64, supported: i64 },

    #[error(
        "schema {found} is older than supported ({supported}); open it with the coordinator to migrate"
    )]
    SchemaVersionOlder { found: i64, supported: i64 },

    #[error("SQLite {found} is older than the minimum supported ({minimum})")]
    UnsupportedSqliteVersion {
        found: String,
        minimum: &'static str,
    },

    #[error("SQLite could not enable WAL on this path")]
    WalUnavailable,

    #[error("operation requires a read-write writer")]
    ReadOnly,

    #[error("SQLite busy; try again")]
    Busy,

    #[error("disk full while persisting state")]
    DiskFull,

    #[error("permission denied when accessing the state")]
    PermissionDenied,

    #[error("SQLite database corrupted or invalid")]
    Corrupt,

    #[error("resource not found: {0}")]
    NotFound(&'static str),

    #[error("persistence conflict: {0}")]
    Conflict(String),

    #[error("invariant violated: {0}")]
    InvariantViolation(String),

    #[error("idempotency key reused with a different request in {scope}/{key}")]
    IdempotencyConflict { scope: String, key: String },

    #[error("invalid value: {0}")]
    InvalidValue(String),

    #[error("invalid JSON: {0}")]
    InvalidJson(String),

    #[error("I/O failure: {0}")]
    Io(String),

    #[error("SQLite failure: {0}")]
    Sqlite(String),

    #[error("migration failed: {0}")]
    Migration(String),

    #[error("backup failed: {0}")]
    Backup(String),

    #[error("restore failed: {0}")]
    Restore(String),
}

impl StoreError {
    pub(crate) fn from_sqlite(error: rusqlite::Error) -> Self {
        use rusqlite::ErrorCode;

        if matches!(
            error,
            rusqlite::Error::FromSqlConversionFailure(_, _, _)
                | rusqlite::Error::InvalidColumnType(_, _, _)
        ) {
            return Self::Corrupt;
        }

        let Some(code) = error.sqlite_error_code() else {
            return Self::Sqlite("SQLite error without a code".to_owned());
        };

        match code {
            ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked => Self::Busy,
            ErrorCode::SystemIoFailure | ErrorCode::DiskFull => Self::DiskFull,
            ErrorCode::PermissionDenied | ErrorCode::ReadOnly => Self::PermissionDenied,
            ErrorCode::NotADatabase | ErrorCode::DatabaseCorrupt => Self::Corrupt,
            ErrorCode::ConstraintViolation => {
                Self::InvariantViolation("schema constraint violated".to_owned())
            }
            _ => Self::Sqlite(format!("SQLite code {code:?}")),
        }
    }

    pub(crate) fn from_io(error: std::io::Error) -> Self {
        match error.kind() {
            std::io::ErrorKind::PermissionDenied => Self::PermissionDenied,
            std::io::ErrorKind::StorageFull => Self::DiskFull,
            std::io::ErrorKind::NotFound => Self::Io("file or directory not found".to_owned()),
            std::io::ErrorKind::AlreadyExists => Self::Conflict("file already exists".to_owned()),
            _ => Self::Io(error.to_string()),
        }
    }
}

impl From<rusqlite::Error> for StoreError {
    fn from(error: rusqlite::Error) -> Self {
        Self::from_sqlite(error)
    }
}

impl From<std::io::Error> for StoreError {
    fn from(error: std::io::Error) -> Self {
        Self::from_io(error)
    }
}

/// Wraps a row-level parse or validation failure as `FromSqlConversionFailure`
/// so `StoreError::from_sqlite` surfaces it as `StoreError::Corrupt`.
pub(crate) fn corrupt_row<E>(error: E) -> rusqlite::Error
where
    E: std::error::Error + Send + Sync + 'static,
{
    rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(error))
}
