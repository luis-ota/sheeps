//! Composition root: connects the domain (`sheeps-core`) and persistence
//! (`sheeps-store`). The herdr-core adapter does not exist yet, so
//! no runtime, coordinator or real terminal I/O is assembled here.

use std::path::PathBuf;

use sheeps_core::config::SheepsConfig;

/// Application context assembled with default values.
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
        tracing::debug!(?state_path, "state path");
        Self {
            config: SheepsConfig::default(),
            state_path,
        }
    }
}

impl AppContext {
    /// Opens the herd's durable store (WAL, migrations and writer lock).
    pub fn open_store(&self) -> Result<sheeps_store::Store, sheeps_store::StoreError> {
        sheeps_store::Store::open(&self.state_path)
    }
}
