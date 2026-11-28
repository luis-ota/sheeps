//! Reads and atomically writes the owner's grants in `config.toml`.
//!
//! Writes reuse the onboarding writer: a fresh `0600` temporary file in a
//! private directory, synced and renamed over the config. A config that does
//! not parse, is a symlink, or is not owned by this user is never overwritten.
//! Grants are refused until onboarding has finished, so they never create a
//! config that onboarding would mistake for a finished one.
//!
//! Every grant change is a read-modify-write under an exclusive lock on
//! `config.toml.lock`, so two sheeps processes cannot lose each other's update.

use std::fs::OpenOptions;
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use fs2::FileExt;
use sheeps_core::config::SheepsConfig;
use sheeps_core::integrations::{Grant, IntegrationsConfig};
use sheeps_core::time::Timestamp;

use crate::onboarding::write::{config_path, read_existing, write_atomic};

/// The config file, honoring `SHEEPS_CONFIG_DIR` like onboarding does.
pub fn config_file() -> Option<PathBuf> {
    std::env::var_os("SHEEPS_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(crate::paths::config_dir)
        .map(|dir| config_path(&dir))
}

/// Loads the config. A missing file, or no config location, means defaults.
pub fn load(path: Option<&Path>) -> Result<SheepsConfig, String> {
    let Some(path) = path else {
        return Ok(SheepsConfig::default());
    };
    let config = read_existing(path)
        .map_err(|error| error.to_string())?
        .unwrap_or_default();
    config.integrations.validate()?;
    Ok(config)
}

/// Replaces the integrations table and keeps every other field of the config.
pub fn save(path: Option<&Path>, integrations: IntegrationsConfig) -> Result<(), String> {
    let path = path.ok_or_else(|| "config directory unavailable".to_owned())?;
    integrations.validate()?;
    let mut config = read_existing(path)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "config not found: run sheeps onboarding first".to_owned())?;
    if !config
        .setup
        .as_ref()
        .is_some_and(|setup| setup.is_confirmed())
    {
        return Err("onboarding is not finished: run sheeps onboarding first".to_owned());
    }
    config.integrations = integrations;
    let encoded = toml::to_string_pretty(&config).map_err(|error| error.to_string())?;
    let contents = format!(
        "# sheeps config - written by sheeps\n\
         # schema_version 1 - no credentials are stored here\n\n{encoded}"
    );
    write_atomic(path, &contents, true).map_err(|error| error.to_string())
}

/// Runs `action` while holding an exclusive lock on `<config>.lock`. The lock
/// file is created `0600` and never followed as a symlink.
fn with_lock<T>(path: &Path, action: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    let lock_path = path.with_extension("toml.lock");
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true);
    #[cfg(unix)]
    {
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let file = options
        .open(&lock_path)
        .map_err(|_| "config lock unavailable".to_owned())?;
    file.lock_exclusive()
        .map_err(|_| "config lock unavailable".to_owned())?;
    let result = action();
    let _ = FileExt::unlock(&file);
    result
}

/// Records the owner's permission for `id`, scoped to the flock's workspace.
///
/// This writes a grant only. Nothing in sheeps runs the integration from it;
/// each use by a sheep still passes through the action gates.
pub fn activate(path: Option<&Path>, id: &str) -> Result<(), String> {
    let path = path.ok_or_else(|| "config directory unavailable".to_owned())?;
    with_lock(path, || {
        let config = load(Some(path))?;
        let grant = Grant {
            active: true,
            workspace: config
                .workspace
                .as_ref()
                .map(|workspace| workspace.id.clone()),
            activated_at: Some(Timestamp::from_millis(now_millis())),
            activated_by: Some("owner".to_owned()),
        };
        save(Some(path), config.integrations.with_grant(id, Some(grant)))
    })
}

/// Removes the owner's permission for `id`.
pub fn deactivate(path: Option<&Path>, id: &str) -> Result<(), String> {
    let path = path.ok_or_else(|| "config directory unavailable".to_owned())?;
    with_lock(path, || {
        let config = load(Some(path))?;
        save(Some(path), config.integrations.with_grant(id, None))
    })
}

/// Current time in unix milliseconds, for the activation record.
fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(0))
        .unwrap_or(0)
}
