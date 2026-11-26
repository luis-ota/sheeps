use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};

use fs2::FileExt;
use sha2::{Digest, Sha256};
use sheeps_core::accounts::{ENGINE_CODEX, PROVIDER_OPENAI};
use sheeps_store::ReaderStore;

use crate::service::AppContext;

use super::AccountCliError;

pub(crate) fn resolve_default_pool() -> Result<String, AccountCliError> {
    let pools = open_reader_if_present()?
        .ok_or_else(|| AccountCliError::new(3, "account store is not initialized"))?
        .list_pools()?;
    pools
        .into_iter()
        .find(|pool| pool.engine == ENGINE_CODEX && pool.provider == PROVIDER_OPENAI)
        .map(|pool| pool.pool_id)
        .ok_or_else(|| AccountCliError::new(3, "codex/openai pool is not configured"))
}

pub(crate) fn open_reader_if_present() -> Result<Option<ReaderStore>, AccountCliError> {
    let path = AppContext::default().state_path;
    if !path.exists() {
        return Ok(None);
    }
    ReaderStore::open(path)
        .map(Some)
        .map_err(AccountCliError::from)
}

pub(crate) fn canonical_workspace(workspace: Option<PathBuf>) -> Result<String, AccountCliError> {
    let path =
        workspace.unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let canonical = path
        .canonicalize()
        .map_err(|_| AccountCliError::new(2, "workspace path does not exist"))?;
    Ok(canonical.to_string_lossy().into_owned())
}

pub(crate) fn engine_root(context: &AppContext) -> PathBuf {
    context
        .state_path
        .parent()
        .unwrap_or(Path::new("."))
        .join("engines")
        .join(ENGINE_CODEX)
}

pub(crate) fn ensure_private_directory(path: &Path) -> Result<(), AccountCliError> {
    if let Ok(metadata) = std::fs::symlink_metadata(path) {
        if metadata.file_type().is_symlink() {
            return Err(AccountCliError::new(
                3,
                "codex engine directory must not be a symlink",
            ));
        }
    }
    std::fs::create_dir_all(path)
        .map_err(|_| AccountCliError::new(3, "could not create the codex engine directory"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
            .map_err(|_| AccountCliError::new(3, "could not protect the codex engine directory"))?;
    }
    Ok(())
}

/// Serializes login and probes for one account across cooperating processes.
pub(crate) struct AccountRuntimeLock {
    _file: File,
}

impl AccountRuntimeLock {
    pub(crate) fn acquire(engine_root: &Path, account_id: &str) -> Result<Self, AccountCliError> {
        let digest = Sha256::digest(account_id.as_bytes());
        let name = format!("runtime-{:x}.lock", digest);
        Ok(Self {
            _file: acquire_lock_file(
                engine_root,
                &name,
                "an account login or probe is already in progress",
            )?,
        })
    }
}

pub(crate) struct CoordinatorLock {
    _file: File,
}

impl CoordinatorLock {
    pub(crate) fn acquire(engine_root: &Path) -> Result<Self, AccountCliError> {
        Ok(Self {
            _file: acquire_lock_file(
                engine_root,
                "coordinator.lock",
                "another account coordinator is already running",
            )?,
        })
    }
}

fn acquire_lock_file(
    engine_root: &Path,
    name: &str,
    busy_message: &'static str,
) -> Result<File, AccountCliError> {
    ensure_private_directory(engine_root)?;
    let path = engine_root.join(name);
    if let Ok(metadata) = std::fs::symlink_metadata(&path) {
        if !metadata.file_type().is_file() || metadata.file_type().is_symlink() {
            return Err(AccountCliError::new(
                3,
                "account runtime lock has an unsafe file type",
            ));
        }
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(|_| AccountCliError::new(3, "could not open the account runtime lock"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .map_err(|_| AccountCliError::new(3, "could not protect the account runtime lock"))?;
    }
    file.try_lock_exclusive()
        .map_err(|_| AccountCliError::new(6, busy_message))?;
    Ok(file)
}

pub(crate) fn actor() -> String {
    if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
        if let Some(line) = status.lines().find(|line| line.starts_with("Uid:")) {
            if let Some(uid) = line.split_whitespace().nth(1) {
                return format!("uid:{uid}");
            }
        }
    }
    "uid:unavailable".to_owned()
}

pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or_default()
        .min(i64::MAX as u128) as i64
}
