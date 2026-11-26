//! Backup online pela API SQLite e restore com staging/rollback.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use ulid::Ulid;

use crate::StoreError;
use crate::connection::{
    acquire_writer_lock, check_sqlite_version, now_ms, prepare_database_path, schema_version,
    set_private_directory_permissions, set_private_permissions, sync_directory, sync_file,
    validate_database,
};
use crate::migrations::SCHEMA_VERSION;
use crate::model::RestoreInfo;
use crate::writer::Store;

#[derive(Debug, Clone)]
pub struct BackupOptions {
    pub pages_per_step: i32,
    pub max_busy_retries: usize,
    pub max_steps_without_progress: usize,
    pub pause_between_steps: Duration,
    pub retain_count: Option<usize>,
    pub retain_max_age: Option<Duration>,
}

impl Default for BackupOptions {
    fn default() -> Self {
        Self {
            pages_per_step: 64,
            max_busy_retries: 100,
            max_steps_without_progress: 1_000,
            pause_between_steps: Duration::from_millis(5),
            retain_count: None,
            retain_max_age: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupManifest {
    pub format_version: u32,
    pub created_at_ms: i64,
    pub app_version: String,
    pub schema_version: i64,
    pub sqlite_version: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub quick_check: String,
    pub foreign_key_violations: usize,
    pub run_count: i64,
    pub outbox_pending_count: i64,
    pub artifacts_external: bool,
    pub secrets_exported: bool,
    pub outbox_resume_policy: String,
}

#[derive(Debug, Clone)]
pub struct BackupInfo {
    pub database_path: PathBuf,
    pub manifest_path: PathBuf,
    pub manifest: BackupManifest,
}

fn validate_options(options: &BackupOptions) -> Result<(), StoreError> {
    if options.pages_per_step <= 0 {
        return Err(StoreError::Backup("pages_per_step deve ser > 0".to_owned()));
    }
    if options.max_busy_retries == 0 || options.max_steps_without_progress == 0 {
        return Err(StoreError::Backup(
            "limites de retry/progresso devem ser > 0".to_owned(),
        ));
    }
    if options.retain_count == Some(0) {
        return Err(StoreError::Backup(
            "retain_count não pode ser zero".to_owned(),
        ));
    }
    Ok(())
}

fn prepare_backup_directory(directory: &Path) -> Result<PathBuf, StoreError> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(directory).map_err(StoreError::from_io)?;
    let canonical = directory.canonicalize().map_err(StoreError::from_io)?;
    set_private_directory_permissions(&canonical)?;
    Ok(canonical)
}

fn reserve_private_file(path: &Path) -> Result<(), StoreError> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path).map_err(StoreError::from_io)?;
    set_private_permissions(path)
}

fn sidecar_path(path: &Path, suffix: &str) -> PathBuf {
    let mut raw = path.as_os_str().to_os_string();
    raw.push(suffix);
    PathBuf::from(raw)
}

fn manifest_path(database_path: &Path) -> PathBuf {
    sidecar_path(database_path, ".manifest.json")
}

fn sha256_file(path: &Path) -> Result<String, StoreError> {
    let mut file = File::open(path).map_err(StoreError::from_io)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 128 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(StoreError::from_io)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn run_backup_steps(
    source: &Connection,
    destination: &mut Connection,
    options: &BackupOptions,
) -> Result<(), StoreError> {
    let backup = rusqlite::backup::Backup::new(source, destination)?;
    let mut busy_retries = 0_usize;
    let mut without_progress = 0_usize;
    let mut last_progress = None;
    loop {
        match backup.step(options.pages_per_step)? {
            rusqlite::backup::StepResult::Done => break,
            rusqlite::backup::StepResult::More => {
                busy_retries = 0;
                let progress = backup.progress();
                let current = (progress.pagecount, progress.remaining);
                if last_progress == Some(current) {
                    without_progress += 1;
                } else {
                    without_progress = 0;
                }
                last_progress = Some(current);
                if without_progress >= options.max_steps_without_progress {
                    return Err(StoreError::Backup(
                        "backup não convergiu; escritas concorrentes reiniciaram a cópia"
                            .to_owned(),
                    ));
                }
                if !options.pause_between_steps.is_zero() {
                    std::thread::sleep(options.pause_between_steps);
                }
            }
            rusqlite::backup::StepResult::Busy | rusqlite::backup::StepResult::Locked => {
                busy_retries += 1;
                if busy_retries > options.max_busy_retries {
                    return Err(StoreError::Backup(
                        "backup excedeu o limite de contenção".to_owned(),
                    ));
                }
                if !options.pause_between_steps.is_zero() {
                    std::thread::sleep(options.pause_between_steps);
                }
            }
            _ => {
                return Err(StoreError::Backup(
                    "resultado desconhecido da API de backup".to_owned(),
                ));
            }
        }
    }
    Ok(())
}

fn backup_to_temp(
    source_path: &Path,
    temp_path: &Path,
    options: &BackupOptions,
) -> Result<BackupManifest, StoreError> {
    let source = crate::connection::open_reader_connection(source_path)?;
    reserve_private_file(temp_path)?;
    let mut destination = Connection::open(temp_path)?;
    set_private_permissions(temp_path)?;
    run_backup_steps(&source, &mut destination, options)?;
    destination.pragma_update(None, "journal_mode", "DELETE")?;
    destination.pragma_update(None, "foreign_keys", "ON")?;
    validate_database(&destination)?;
    let version = schema_version(&destination)?;
    if version != SCHEMA_VERSION {
        return Err(StoreError::Backup(format!(
            "schema {version} difere do suportado ({SCHEMA_VERSION})"
        )));
    }
    let run_count: i64 =
        destination.query_row("SELECT count(*) FROM runs", [], |row| row.get(0))?;
    let outbox_pending_count: i64 = destination.query_row(
        "SELECT count(*) FROM outbox WHERE state IN ('pending', 'inflight', 'unknown')",
        [],
        |row| row.get(0),
    )?;
    let health = crate::health::health(&destination)?;
    drop(destination);
    sync_file(temp_path)?;
    let size_bytes = fs::metadata(temp_path).map_err(StoreError::from_io)?.len();
    let digest = sha256_file(temp_path)?;
    Ok(BackupManifest {
        format_version: 1,
        created_at_ms: now_ms(),
        app_version: env!("CARGO_PKG_VERSION").to_owned(),
        schema_version: version,
        sqlite_version: rusqlite::version().to_owned(),
        size_bytes,
        sha256: digest,
        quick_check: health.quick_check,
        foreign_key_violations: health.foreign_key_violations,
        run_count,
        outbox_pending_count,
        artifacts_external: true,
        secrets_exported: false,
        outbox_resume_policy: "reconcile_before_dispatch".to_owned(),
    })
}

fn write_manifest_temp(path: &Path, manifest: &BackupManifest) -> Result<(), StoreError> {
    reserve_private_file(path)?;
    let bytes = serde_json::to_vec_pretty(manifest)
        .map_err(|error| StoreError::Backup(error.to_string()))?;
    let mut file = OpenOptions::new()
        .write(true)
        .open(path)
        .map_err(StoreError::from_io)?;
    file.write_all(&bytes).map_err(StoreError::from_io)?;
    file.write_all(b"\n").map_err(StoreError::from_io)?;
    file.sync_all().map_err(StoreError::from_io)?;
    Ok(())
}

fn read_manifest(path: &Path) -> Result<BackupManifest, StoreError> {
    let bytes = fs::read(path).map_err(StoreError::from_io)?;
    serde_json::from_slice(&bytes).map_err(|error| StoreError::Restore(error.to_string()))
}

/// Cria um snapshot consistente sem copiar o arquivo principal isoladamente.
pub fn backup_database(
    source_path: impl Into<PathBuf>,
    backup_directory: impl Into<PathBuf>,
    options: &BackupOptions,
) -> Result<BackupInfo, StoreError> {
    validate_options(options)?;
    check_sqlite_version()?;
    let source_path = crate::connection::prepare_reader_path(&source_path.into())?;
    let directory = prepare_backup_directory(&backup_directory.into())?;
    let token = Ulid::new().to_string();
    let temp_path = directory.join(format!(".backup-{token}.sqlite3"));
    let manifest = match backup_to_temp(&source_path, &temp_path, options) {
        Ok(manifest) => manifest,
        Err(error) => {
            let _ = fs::remove_file(&temp_path);
            return Err(error);
        }
    };
    let final_path = directory.join(format!("state-{}-{token}.sqlite3", manifest.created_at_ms));
    let final_manifest_path = manifest_path(&final_path);
    let temp_manifest_path = directory.join(format!(".backup-{token}.manifest.json"));
    if let Err(error) = write_manifest_temp(&temp_manifest_path, &manifest) {
        let _ = fs::remove_file(&temp_path);
        return Err(error);
    }
    if let Err(error) = fs::rename(&temp_path, &final_path) {
        let _ = fs::remove_file(&temp_manifest_path);
        return Err(StoreError::from_io(error));
    }
    if let Err(error) = fs::rename(&temp_manifest_path, &final_manifest_path) {
        let _ = fs::remove_file(&final_path);
        let _ = fs::remove_file(&temp_manifest_path);
        return Err(StoreError::from_io(error));
    }
    if let Err(error) = sync_file(&final_path) {
        let _ = fs::remove_file(&final_path);
        let _ = fs::remove_file(&final_manifest_path);
        return Err(error);
    }
    sync_directory(&directory);
    let info = BackupInfo {
        database_path: final_path,
        manifest_path: final_manifest_path,
        manifest,
    };
    apply_retention(&directory, options, &info.database_path)?;
    Ok(info)
}

fn apply_retention(
    directory: &Path,
    options: &BackupOptions,
    current: &Path,
) -> Result<(), StoreError> {
    if options.retain_count.is_none() && options.retain_max_age.is_none() {
        return Ok(());
    }
    let mut backups = Vec::new();
    for entry in fs::read_dir(directory).map_err(StoreError::from_io)? {
        let entry = entry.map_err(StoreError::from_io)?;
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("sqlite3") {
            continue;
        }
        let manifest_file = manifest_path(&path);
        let Ok(manifest) = read_manifest(&manifest_file) else {
            continue;
        };
        if manifest.quick_check != "ok" || manifest.foreign_key_violations != 0 {
            continue;
        }
        backups.push((manifest.created_at_ms, path, manifest_file));
    }
    backups.sort_by_key(|entry| std::cmp::Reverse(entry.0));
    let now = now_ms();
    let max_age_ms = options
        .retain_max_age
        .and_then(|age| i64::try_from(age.as_millis()).ok());
    for (index, (created_at_ms, database, manifest)) in backups.into_iter().enumerate() {
        let beyond_count = options.retain_count.is_some_and(|count| index >= count);
        let too_old = max_age_ms.is_some_and(|age| now.saturating_sub(created_at_ms) > age);
        if database == current || (!beyond_count && !too_old) {
            continue;
        }
        // Nunca remove o último backup válido restante.
        if index == 0 && beyond_count {
            continue;
        }
        fs::remove_file(&manifest).map_err(StoreError::from_io)?;
        if let Err(error) = fs::remove_file(&database) {
            return Err(StoreError::from_io(error));
        }
    }
    Ok(())
}

fn open_backup_source(path: &Path) -> Result<Connection, StoreError> {
    check_sqlite_version()?;
    let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    connection.pragma_update(None, "foreign_keys", "ON")?;
    connection.pragma_update(None, "query_only", "ON")?;
    Ok(connection)
}

fn checkpoint_active(path: &Path) -> Result<(), StoreError> {
    if !path.exists() {
        return Ok(());
    }
    let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    connection.busy_timeout(Duration::from_secs(5))?;
    connection.pragma_update(None, "foreign_keys", "ON")?;
    let (busy, log_frames, checkpointed_frames): (i64, i64, i64) =
        connection.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?;
    drop(connection);
    if busy != 0 || log_frames != checkpointed_frames {
        return Err(StoreError::Restore(
            "não foi possível fazer checkpoint; feche todos os leitores antes do restore"
                .to_owned(),
        ));
    }
    if sidecar_path(path, "-wal").exists() || sidecar_path(path, "-shm").exists() {
        return Err(StoreError::Restore(
            "WAL/SHM ainda existe; feche todos os leitores antes do restore".to_owned(),
        ));
    }
    Ok(())
}

/// Restore exige o coordenador parado. O lock do rebanho é adquirido aqui.
pub fn restore_database(
    active_path: impl Into<PathBuf>,
    backup_path: impl Into<PathBuf>,
    options: &BackupOptions,
) -> Result<RestoreInfo, StoreError> {
    validate_options(options)?;
    let active_path = prepare_database_path(&active_path.into())?;
    let backup_path = backup_path
        .into()
        .canonicalize()
        .map_err(StoreError::from_io)?;
    if active_path == backup_path {
        return Err(StoreError::Restore("backup é o banco ativo".to_owned()));
    }
    let directory = active_path
        .parent()
        .ok_or_else(|| StoreError::InvalidPath("banco ativo sem diretório".to_owned()))?;
    let _lock = acquire_writer_lock(directory)?;
    let manifest_file = manifest_path(&backup_path);
    let manifest = read_manifest(&manifest_file)?;
    if manifest.format_version != 1
        || manifest.schema_version != SCHEMA_VERSION
        || manifest.quick_check != "ok"
        || manifest.foreign_key_violations != 0
    {
        return Err(StoreError::Restore(
            "manifesto de backup inválido".to_owned(),
        ));
    }
    let metadata = fs::metadata(&backup_path).map_err(StoreError::from_io)?;
    if metadata.len() != manifest.size_bytes || sha256_file(&backup_path)? != manifest.sha256 {
        return Err(StoreError::Restore(
            "checksum/tamanho do backup não confere".to_owned(),
        ));
    }

    let source = open_backup_source(&backup_path)?;
    validate_database(&source)?;
    if schema_version(&source)? != SCHEMA_VERSION {
        return Err(StoreError::Restore(
            "schema do backup não é suportado".to_owned(),
        ));
    }
    let token = Ulid::new().to_string();
    let staging_path = directory.join(format!(".restore-{token}.sqlite3"));
    reserve_private_file(&staging_path)?;
    let restore_result = (|| -> Result<usize, StoreError> {
        let mut staging = Connection::open(&staging_path)?;
        set_private_permissions(&staging_path)?;
        run_backup_steps(&source, &mut staging, options)?;
        staging.pragma_update(None, "journal_mode", "DELETE")?;
        staging.pragma_update(None, "synchronous", "FULL")?;
        staging.pragma_update(None, "foreign_keys", "ON")?;
        let quarantined = staging.execute(
            "UPDATE outbox SET state = 'unknown', lease_owner = NULL, lease_until_ms = NULL,
                 last_error_code = 'restore_requires_reconciliation',
                 last_error_message = 'restored outbox requires consumer reconciliation',
                 updated_at_ms = ?1
             WHERE state IN ('pending', 'inflight')",
            [now_ms()],
        )?;
        validate_database(&staging)?;
        if schema_version(&staging)? != SCHEMA_VERSION {
            return Err(StoreError::Restore(
                "staging com schema inesperado".to_owned(),
            ));
        }
        let journal_mode: String =
            staging.pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get(0))?;
        if !journal_mode.eq_ignore_ascii_case("wal") {
            return Err(StoreError::Restore("staging não ativou WAL".to_owned()));
        }
        drop(staging);
        if sidecar_path(&staging_path, "-wal").exists()
            || sidecar_path(&staging_path, "-shm").exists()
        {
            return Err(StoreError::Restore(
                "staging deixou WAL/SHM aberto; restore abortado".to_owned(),
            ));
        }
        sync_file(&staging_path)?;
        Ok(quarantined)
    })();
    drop(source);
    let quarantined_outbox = match restore_result {
        Ok(count) => count,
        Err(error) => {
            let _ = fs::remove_file(&staging_path);
            return Err(error);
        }
    };

    if let Err(error) = checkpoint_active(&active_path) {
        let _ = fs::remove_file(&staging_path);
        return Err(error);
    }
    let rollback_path = if active_path.exists() {
        Some(directory.join(format!("state.sqlite3.rollback-{token}")))
    } else {
        None
    };
    if let Some(rollback) = &rollback_path {
        fs::rename(&active_path, rollback).map_err(StoreError::from_io)?;
    }
    if let Err(error) = fs::rename(&staging_path, &active_path) {
        if let Some(rollback) = &rollback_path {
            let _ = fs::rename(rollback, &active_path);
        }
        return Err(StoreError::from_io(error));
    }
    set_private_permissions(&active_path)?;
    sync_directory(directory);
    Ok(RestoreInfo {
        active_path,
        rollback_path,
        quarantined_outbox,
    })
}

impl Store {
    /// Backup pode rodar enquanto o writer continua atendendo, pois abre uma
    /// conexão de origem separada e não usa a conexão do handle.
    pub fn backup(
        &self,
        backup_directory: impl Into<PathBuf>,
        options: &BackupOptions,
    ) -> Result<BackupInfo, StoreError> {
        backup_database(self.path(), backup_directory, options)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn sqlite_minimo_e_explicito() {
        assert_eq!(crate::connection::MIN_SQLITE_VERSION, "3.51.3");
    }
}
