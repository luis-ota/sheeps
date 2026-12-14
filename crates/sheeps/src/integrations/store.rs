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

use std::path::{Path, PathBuf};

use sheeps_core::config::SheepsConfig;
use sheeps_core::ids::BotId;
use sheeps_core::integrations::{Grant, IntegrationsConfig};
use sheeps_core::time::Timestamp;

use crate::config_store;
use crate::onboarding::write::read_existing;

/// The config file, honoring `SHEEPS_CONFIG_DIR` like onboarding does.
pub fn config_file() -> Option<PathBuf> {
    config_store::config_file()
}

/// Loads the config. A missing file, or no config location, means defaults.
pub fn load(path: Option<&Path>) -> Result<SheepsConfig, String> {
    let config = config_store::load(path)?;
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
    config_store::write_config(path, &config)
}

/// Records the owner's permission for `id`, scoped to the flock's workspace.
///
/// This writes a grant only. Nothing in sheeps runs the integration from it;
/// each use by a sheep still passes through the action gates.
pub fn activate(path: Option<&Path>, id: &str) -> Result<(), String> {
    activate_for_bots(path, id, Vec::new())
}

/// Records the owner's permission for `id`, scoped to the flock's workspace
/// and optionally restricted to specific `bots` (empty = all bots in workspace).
pub fn activate_for_bots(path: Option<&Path>, id: &str, bots: Vec<BotId>) -> Result<(), String> {
    let path = path.ok_or_else(|| "config directory unavailable".to_owned())?;
    config_store::with_lock(path, || {
        let config = load(Some(path))?;
        let grant = Grant {
            active: true,
            workspace: config
                .workspace
                .as_ref()
                .map(|workspace| workspace.id.clone()),
            activated_at: Some(Timestamp::from_millis(now_millis())),
            activated_by: Some("owner".to_owned()),
            bots,
        };
        save(Some(path), config.integrations.with_grant(id, Some(grant)))
    })
}

/// Mediates whether `bot_id` in `workspace_id` is authorized to invoke `integration_id`.
#[allow(dead_code)]
pub fn authorize_integration_action(
    config: &SheepsConfig,
    integration_id: &str,
    workspace_id: Option<&str>,
    bot_id: BotId,
) -> sheeps_core::integrations::GrantDecision {
    sheeps_core::integrations::authorize_grant(
        &config.integrations,
        integration_id,
        workspace_id,
        bot_id,
    )
}

/// Removes the owner's permission for `id`.
pub fn deactivate(path: Option<&Path>, id: &str) -> Result<(), String> {
    let path = path.ok_or_else(|| "config directory unavailable".to_owned())?;
    config_store::with_lock(path, || {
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
