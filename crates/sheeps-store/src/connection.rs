//! Abertura de conexões, pragmas, permissões e lock de writer do rebanho.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use fs2::FileExt;
use rusqlite::{Connection, OpenFlags};
use rusqlite_migration::MigrationDefinitionError;

use crate::migrations::{SCHEMA_VERSION, migrations};
use crate::{StoreError, health, validation};

pub(crate) const MIN_SQLITE_VERSION: &str = "3.51.3";
const MIN_SQLITE_NUMBER: u64 = 3_051_003;
const WRITER_BUSY_TIMEOUT_MS: u64 = 5_000;
const READER_BUSY_TIMEOUT_MS: u64 = 3_000;
const JOURNAL_SIZE_LIMIT: i64 = 64 * 1024 * 1024;

pub(crate) struct WriterLock {
    path: PathBuf,
    file: File,
}

impl std::fmt::Debug for WriterLock {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("WriterLock")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl Drop for WriterLock {
    fn drop(&mut self) {
        // Chamada qualificada: o `unlock` inerente de `std::fs::File` só é
        // estável desde 1.89 e o MSRV do workspace é 1.85. O lock aqui é o do
        // trait `fs2::FileExt`, o mesmo usado em `try_lock_exclusive`.
        let _ = fs2::FileExt::unlock(&self.file);
    }
}

pub(crate) fn acquire_writer_lock(directory: &Path) -> Result<WriterLock, StoreError> {
    let path = directory.join("writer.lock");
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(StoreError::from_io)?;
    set_private_permissions(&path)?;

    if let Err(error) = file.try_lock_exclusive() {
        if error.kind() == std::io::ErrorKind::WouldBlock {
            return Err(StoreError::WriterAlreadyRunning {
                path,
                owner_pid: read_owner_pid(&file),
            });
        }
        return Err(StoreError::from_io(error));
    }

    file.set_len(0).map_err(StoreError::from_io)?;
    writeln!(&file, "pid={}", std::process::id()).map_err(StoreError::from_io)?;
    file.sync_all().map_err(StoreError::from_io)?;

    Ok(WriterLock { path, file })
}

fn read_owner_pid(mut file: &File) -> Option<u32> {
    let mut contents = String::new();
    file.read_to_string(&mut contents).ok()?;
    contents
        .lines()
        .find_map(|line| line.strip_prefix("pid="))
        .and_then(|raw| raw.parse().ok())
}

pub(crate) fn prepare_database_path(path: &Path) -> Result<PathBuf, StoreError> {
    if path.as_os_str().is_empty() {
        return Err(StoreError::InvalidPath("caminho vazio".to_owned()));
    }
    if path == Path::new(":memory:") || path.to_string_lossy().starts_with("file:") {
        return Err(StoreError::InvalidPath(
            "store durável não aceita :memory: ou URI".to_owned(),
        ));
    }
    let file_name = path
        .file_name()
        .ok_or_else(|| StoreError::InvalidPath("caminho não tem arquivo final".to_owned()))?;
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty());
    let parent = parent.unwrap_or_else(|| Path::new("."));

    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(parent).map_err(StoreError::from_io)?;

    let canonical_parent = parent.canonicalize().map_err(StoreError::from_io)?;
    set_private_directory_permissions(&canonical_parent)?;
    Ok(canonical_parent.join(file_name))
}

pub(crate) fn prepare_reader_path(path: &Path) -> Result<PathBuf, StoreError> {
    if path.as_os_str().is_empty() {
        return Err(StoreError::InvalidPath("caminho vazio".to_owned()));
    }
    if !path.exists() {
        return Err(StoreError::NotInitialized(path.to_path_buf()));
    }
    path.canonicalize().map_err(StoreError::from_io)
}

pub(crate) fn check_sqlite_version() -> Result<(), StoreError> {
    let found = rusqlite::version();
    let number = found.split('.').take(3).try_fold(0_u64, |number, part| {
        let part: u64 = part.parse().ok()?;
        number.checked_mul(1_000)?.checked_add(part)
    });
    if number < Some(MIN_SQLITE_NUMBER) {
        return Err(StoreError::UnsupportedSqliteVersion {
            found: found.to_owned(),
            minimum: MIN_SQLITE_VERSION,
        });
    }
    Ok(())
}

pub(crate) fn open_writer_connection(path: &Path) -> Result<Connection, StoreError> {
    check_sqlite_version()?;
    let mut connection = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
    )?;
    set_private_permissions(path)?;
    configure_writer(&connection)?;

    let current = schema_version(&connection)?;
    if current > SCHEMA_VERSION {
        return Err(StoreError::SchemaVersionNewer {
            found: current,
            supported: SCHEMA_VERSION,
        });
    }

    migrations()
        .to_latest(&mut connection)
        .map_err(|error| match error {
            rusqlite_migration::Error::MigrationDefinition(
                MigrationDefinitionError::DatabaseTooFarAhead,
            ) => StoreError::SchemaVersionNewer {
                found: schema_version(&connection).unwrap_or(current),
                supported: SCHEMA_VERSION,
            },
            rusqlite_migration::Error::RusqliteError { err, .. } => StoreError::from_sqlite(err),
            rusqlite_migration::Error::ForeignKeyCheck(_) => {
                StoreError::InvariantViolation("foreign_key_check falhou após migration".to_owned())
            }
            other => StoreError::Migration(other.to_string()),
        })?;
    Ok(connection)
}

pub(crate) fn open_reader_connection(path: &Path) -> Result<Connection, StoreError> {
    check_sqlite_version()?;
    let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    configure_reader(&connection)?;
    let current = schema_version(&connection)?;
    if current == 0 {
        return Err(StoreError::NotInitialized(path.to_path_buf()));
    }
    if current > SCHEMA_VERSION {
        return Err(StoreError::SchemaVersionNewer {
            found: current,
            supported: SCHEMA_VERSION,
        });
    }
    if current < SCHEMA_VERSION {
        return Err(StoreError::SchemaVersionOlder {
            found: current,
            supported: SCHEMA_VERSION,
        });
    }
    Ok(connection)
}

fn configure_writer(connection: &Connection) -> Result<(), StoreError> {
    connection.busy_timeout(Duration::from_millis(WRITER_BUSY_TIMEOUT_MS))?;
    connection.pragma_update(None, "foreign_keys", "ON")?;
    connection.pragma_update(None, "locking_mode", "NORMAL")?;
    let journal_mode: String =
        connection.pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get(0))?;
    if !journal_mode.eq_ignore_ascii_case("wal") {
        return Err(StoreError::WalUnavailable);
    }
    connection.pragma_update(None, "synchronous", "FULL")?;
    connection.pragma_update(None, "wal_autocheckpoint", 1_000)?;
    connection.pragma_update(None, "journal_size_limit", JOURNAL_SIZE_LIMIT)?;

    if connection.pragma_query_value(None, "foreign_keys", |row| row.get::<_, i64>(0))? != 1 {
        return Err(StoreError::InvariantViolation(
            "foreign_keys não foi ativado".to_owned(),
        ));
    }
    if connection.pragma_query_value(None, "synchronous", |row| row.get::<_, i64>(0))? != 2 {
        return Err(StoreError::InvariantViolation(
            "synchronous não é FULL".to_owned(),
        ));
    }
    Ok(())
}

fn configure_reader(connection: &Connection) -> Result<(), StoreError> {
    connection.busy_timeout(Duration::from_millis(READER_BUSY_TIMEOUT_MS))?;
    connection.pragma_update(None, "foreign_keys", "ON")?;
    connection.pragma_update(None, "query_only", "ON")?;

    let journal_mode: String =
        connection.pragma_query_value(None, "journal_mode", |row| row.get(0))?;
    if !journal_mode.eq_ignore_ascii_case("wal") {
        return Err(StoreError::WalUnavailable);
    }
    if connection.pragma_query_value(None, "foreign_keys", |row| row.get::<_, i64>(0))? != 1 {
        return Err(StoreError::InvariantViolation(
            "foreign_keys não foi ativado".to_owned(),
        ));
    }
    if connection.pragma_query_value(None, "query_only", |row| row.get::<_, i64>(0))? != 1 {
        return Err(StoreError::ReadOnly);
    }
    Ok(())
}

pub(crate) fn schema_version(connection: &Connection) -> Result<i64, StoreError> {
    connection
        .query_row("SELECT user_version FROM pragma_user_version", [], |row| {
            row.get(0)
        })
        .map_err(StoreError::from_sqlite)
}

pub(crate) fn set_private_permissions(path: &Path) -> Result<(), StoreError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .map_err(StoreError::from_io)?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

pub(crate) fn set_private_directory_permissions(path: &Path) -> Result<(), StoreError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
            .map_err(StoreError::from_io)?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

pub(crate) fn sync_file(path: &Path) -> Result<(), StoreError> {
    File::open(path)
        .and_then(|file| file.sync_all())
        .map_err(StoreError::from_io)
}

pub(crate) fn sync_directory(path: &Path) {
    #[cfg(unix)]
    {
        if let Ok(directory) = File::open(path) {
            let _ = directory.sync_all();
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

pub(crate) fn recover_expired_leases(
    connection: &Connection,
    now_ms: i64,
) -> Result<usize, StoreError> {
    validation::validate_timestamp(now_ms, "now_ms")?;
    connection.execute(
        "UPDATE leases SET released_at_ms = ?1
         WHERE released_at_ms IS NULL AND expires_at_ms <= ?1",
        [now_ms],
    )?;
    Ok(connection.changes() as usize)
}

pub(crate) fn count_expired_inflight(
    connection: &Connection,
    now_ms: i64,
) -> Result<usize, StoreError> {
    let count = connection.query_row(
        "SELECT count(*) FROM outbox
         WHERE state = 'inflight' AND lease_until_ms <= ?1",
        [now_ms],
        |row| row.get::<_, i64>(0),
    )?;
    Ok(count as usize)
}

pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(i64::MAX as u128) as i64
}

pub(crate) fn initialize_meta(connection: &Connection, now_ms: i64) -> Result<(), StoreError> {
    let transaction = connection.unchecked_transaction()?;
    let herd_id = ulid::Ulid::new().to_string();
    transaction.execute(
        "INSERT OR IGNORE INTO meta(key, value_json, updated_at_ms) VALUES
         ('herd_id', ?1, ?2), ('created_at_ms', ?3, ?2)",
        rusqlite::params![validation::json_text(&herd_id)?, now_ms, now_ms],
    )?;
    for (key, value) in [
        ("schema_version", validation::json_text(&SCHEMA_VERSION)?),
        (
            "app_version",
            validation::json_text(&env!("CARGO_PKG_VERSION"))?,
        ),
    ] {
        transaction.execute(
            "INSERT INTO meta(key, value_json, updated_at_ms) VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json,
                 updated_at_ms = excluded.updated_at_ms",
            rusqlite::params![key, value, now_ms],
        )?;
    }
    transaction.commit()?;
    Ok(())
}

pub(crate) fn validate_database(connection: &Connection) -> Result<(), StoreError> {
    let report = health::health(connection)?;
    if report.quick_check != "ok" {
        return Err(StoreError::Corrupt);
    }
    if report.foreign_key_violations != 0 {
        return Err(StoreError::InvariantViolation(
            "foreign_key_check encontrou violações".to_owned(),
        ));
    }
    Ok(())
}
