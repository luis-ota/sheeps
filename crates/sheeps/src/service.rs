//! Composition root: connects the domain (`sheeps-core`), local configuration
//! (`config.toml`), and persistence (`sheeps-store`).

use std::path::{Path, PathBuf};

use sheeps_core::config::SheepsConfig;

/// Application context assembled from the local configuration and state paths.
#[derive(Debug)]
pub struct AppContext {
    pub config: SheepsConfig,
    pub state_path: PathBuf,
}

impl Default for AppContext {
    fn default() -> Self {
        let state_path = crate::paths::state_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("state.sqlite3");
        let config_path = crate::config_store::config_file();
        Self::from_paths(config_path.as_deref(), state_path)
    }
}

impl AppContext {
    /// Builds an [`AppContext`] by loading `config.toml` when present, falling
    /// back to defaults if the file is missing or unreadable.
    pub fn from_paths(config_path: Option<&Path>, state_path: PathBuf) -> Self {
        let config = match crate::config_store::load(config_path) {
            Ok(config) => config,
            Err(error) => {
                tracing::warn!(
                    ?config_path,
                    %error,
                    "failed to load config.toml; using defaults"
                );
                SheepsConfig::default()
            }
        };
        tracing::debug!(?state_path, ?config_path, "app context");
        Self { config, state_path }
    }

    /// Opens the herd's durable store (WAL, migrations and writer lock).
    pub fn open_store(&self) -> Result<sheeps_store::Store, sheeps_store::StoreError> {
        sheeps_store::Store::open(&self.state_path)
    }

    /// Returns the local secret store (keyring bridge + opt-in headless backend).
    #[allow(dead_code)]
    pub fn secret_store(&self) -> crate::secret_cmd::LocalSecretStore {
        crate::secret_cmd::LocalSecretStore::from_context(self)
    }

    /// Returns the bounded subprocess JSONL plugin host.
    #[allow(dead_code)]
    pub fn plugin_host(&self) -> crate::plugin_cmd::SubprocessPluginHost {
        crate::plugin_cmd::SubprocessPluginHost::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_existing_config_toml_when_present() {
        let dir = tempfile::tempdir().expect("tempdir");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700))
                .expect("chmod tempdir");
        }
        let config_path = dir.path().join("config.toml");
        let state_path = dir.path().join("state.sqlite3");

        let mut saved = SheepsConfig::default();
        saved.limits.auto_continue = true;
        saved.ui.leader = Some("ctrl+b".to_owned());
        crate::config_store::write_config(&config_path, &saved).expect("write config");

        let ctx = AppContext::from_paths(Some(&config_path), state_path.clone());
        assert_eq!(ctx.state_path, state_path);
        assert!(ctx.config.limits.auto_continue);
        assert_eq!(ctx.config.ui.leader.as_deref(), Some("ctrl+b"));
    }

    #[test]
    fn missing_config_toml_yields_defaults() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config_path = dir.path().join("missing.toml");
        let state_path = dir.path().join("state.sqlite3");

        let ctx = AppContext::from_paths(Some(&config_path), state_path);
        assert!(!ctx.config.limits.auto_continue);
        assert_eq!(ctx.config.ui.leader, None);
    }
}
