//! Shared locked, atomic read-modify-write persistence for `config.toml`.
//!
//! Writes reuse the hardened onboarding writer (`0600` temp file in a private
//! directory, synced and renamed). Every update runs under an exclusive lock
//! on `config.toml.lock` so concurrent sheeps processes never lose updates.

use std::fs::{DirBuilder, OpenOptions};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use fs2::FileExt;
use sheeps_core::config::{ConfigLayers, ResolvedConfig, SheepsConfig, resolve_config};

use crate::onboarding::write::{config_path, read_existing, write_atomic};

/// Resolves the `config.toml` path, honoring `SHEEPS_CONFIG_DIR` like onboarding.
pub fn config_file() -> Option<PathBuf> {
    std::env::var_os("SHEEPS_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(crate::paths::config_dir)
        .map(|dir| config_path(&dir))
}

/// Loads the config. A missing file or unavailable config directory yields defaults.
pub fn load(path: Option<&Path>) -> Result<SheepsConfig, String> {
    let Some(path) = path else {
        return Ok(SheepsConfig::default());
    };
    read_existing(path)
        .map_err(|error| error.to_string())
        .map(Option::unwrap_or_default)
}

/// Loads and merges all 5 config layers (`CLI > env > project > global > defaults`)
/// and tracks the `ConfigOrigin` of every resolved key.
pub fn load_resolved(
    global_path: Option<&Path>,
    project_dir: Option<&Path>,
    cli: Vec<(String, String)>,
) -> Result<ResolvedConfig, String> {
    let env: Vec<(String, String)> = std::env::vars()
        .filter(|(k, _)| k.starts_with("SHEEPS_"))
        .collect();
    load_resolved_with_env(global_path, project_dir, env, cli)
}

/// Same as `load_resolved`, but accepts explicit `env` pairs for deterministic testing.
pub fn load_resolved_with_env(
    global_path: Option<&Path>,
    project_dir: Option<&Path>,
    env: Vec<(String, String)>,
    cli: Vec<(String, String)>,
) -> Result<ResolvedConfig, String> {
    let global = match global_path {
        Some(path) if path.exists() => Some(
            std::fs::read_to_string(path)
                .map_err(|error| format!("could not read {}: {error}", path.display()))?,
        ),
        _ => None,
    };
    let project_file = project_dir.map(|dir| dir.join("sheeps.toml"));
    let project = match project_file {
        Some(ref path) if path.exists() => Some(
            std::fs::read_to_string(path)
                .map_err(|error| format!("could not read {}: {error}", path.display()))?,
        ),
        _ => None,
    };
    let layers = ConfigLayers {
        global,
        project,
        env,
        cli,
    };
    resolve_config(&layers).map_err(|error| error.to_string())
}

/// Writes `config` atomically to `path`, preserving the sheeps header comment.
pub fn write_config(path: &Path, config: &SheepsConfig) -> Result<(), String> {
    let encoded = toml::to_string_pretty(config).map_err(|error| error.to_string())?;
    let contents = format!(
        "# sheeps config - written by sheeps\n\
         # schema_version 1 - no credentials are stored here\n\n{encoded}"
    );
    write_atomic(path, &contents, true).map_err(|error| error.to_string())
}

/// Runs `action` while holding an exclusive lock on `<config>.lock`. The lock
/// file is created `0600` and never followed as a symlink.
pub fn with_lock<T>(path: &Path, action: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    if let Some(parent) = path.parent() {
        let mut builder = DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            builder.mode(0o700);
        }
        builder
            .create(parent)
            .map_err(|_| "config directory unavailable".to_owned())?;
    }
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

/// Performs a locked, atomic read-modify-write of `config.toml`.
///
/// If `config.toml` does not exist yet, it starts from [`SheepsConfig::default`].
pub fn update(
    path: Option<&Path>,
    mutate: impl FnOnce(&mut SheepsConfig) -> Result<(), String>,
) -> Result<SheepsConfig, String> {
    let path = path.ok_or_else(|| "config directory unavailable".to_owned())?;
    with_lock(path, || {
        let mut config = load(Some(path))?;
        mutate(&mut config)?;
        write_config(path, &config)?;
        Ok(config)
    })
}

/// Returns whether `[limits] auto_continue` is currently enabled (`false` by default).
pub fn auto_continue_enabled(path: Option<&Path>) -> Result<bool, String> {
    Ok(load(path)?.limits.auto_continue)
}

/// Persists `[limits] auto_continue = <enabled>` atomically to `config.toml`.
pub fn set_auto_continue(path: Option<&Path>, enabled: bool) -> Result<SheepsConfig, String> {
    update(path, |config| {
        config.limits.auto_continue = enabled;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_config_defaults_to_auto_continue_disabled() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("cfg").join("config.toml");
        assert!(!auto_continue_enabled(Some(&path)).expect("load default"));
        assert!(!path.exists());
    }

    #[test]
    fn set_auto_continue_creates_updates_and_preserves_other_sections() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("nested").join("config.toml");

        let enabled = set_auto_continue(Some(&path), true).expect("enable auto-continue");
        assert!(enabled.limits.auto_continue);
        assert!(auto_continue_enabled(Some(&path)).expect("read enabled"));

        update(Some(&path), |cfg| {
            cfg.ui.leader = Some("ctrl+b".to_owned());
            Ok(())
        })
        .expect("set leader");

        let disabled = set_auto_continue(Some(&path), false).expect("disable auto-continue");
        assert!(!disabled.limits.auto_continue);
        assert_eq!(disabled.ui.leader.as_deref(), Some("ctrl+b"));

        let reloaded = load(Some(&path)).expect("reload");
        assert!(!reloaded.limits.auto_continue);
        assert_eq!(reloaded.ui.leader.as_deref(), Some("ctrl+b"));
    }

    #[test]
    fn five_layer_config_origin_resolution() {
        use sheeps_core::config::ConfigOrigin;

        let dir = tempfile::tempdir().expect("tempdir");
        let global_path = dir.path().join("config.toml");
        let project_dir = dir.path().join("project");
        std::fs::create_dir_all(&project_dir).expect("mkdir project");
        let project_path = project_dir.join("sheeps.toml");

        std::fs::write(
            &global_path,
            "schema_version = 1\n[coordinator]\nmax_concurrent_bots = 2\n",
        )
        .expect("write global");
        std::fs::write(&project_path, "[coordinator]\nmax_concurrent_bots = 4\n")
            .expect("write project");

        let resolved = load_resolved_with_env(
            Some(&global_path),
            Some(&project_dir),
            vec![(
                "SHEEPS_COORDINATOR__RESTART_BACKOFF_SECONDS".to_owned(),
                "[15]".to_owned(),
            )],
            vec![("ui.leader".to_owned(), "ctrl+b".to_owned())],
        )
        .expect("resolve 5 layers");

        assert_eq!(resolved.config.coordinator.max_concurrent_bots, 4);
        assert_eq!(
            resolved.origins.get("coordinator.max_concurrent_bots"),
            Some(&ConfigOrigin::Project)
        );
        assert_eq!(
            resolved.config.coordinator.restart_backoff_seconds,
            vec![15]
        );
        assert_eq!(
            resolved.origins.get("coordinator.restart_backoff_seconds"),
            Some(&ConfigOrigin::Env)
        );
        assert_eq!(resolved.config.ui.leader.as_deref(), Some("ctrl+b"));
        assert_eq!(resolved.origins.get("ui.leader"), Some(&ConfigOrigin::Cli));
    }
}
