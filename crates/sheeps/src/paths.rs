//! Caminhos nativos via `directories` (docs/engineering/foundation.md §8).
//! Placeholder: no file or directory is created in this phase.

use std::path::PathBuf;

/// Global configuration directory (`$XDG_CONFIG_HOME/sheeps` on Linux;
/// native paths on macOS/Windows).
pub fn config_dir() -> Option<PathBuf> {
    project_dirs().map(|dirs| dirs.config_dir().to_owned())
}

/// Local data directory (placeholder for the future state directory;
/// the final version will use `$XDG_STATE_HOME/sheeps/<herd>/state.sqlite3`).
pub fn state_dir() -> Option<PathBuf> {
    project_dirs().map(|dirs| dirs.data_local_dir().to_owned())
}

fn project_dirs() -> Option<directories::ProjectDirs> {
    directories::ProjectDirs::from("dev", "sheeps", "sheeps")
}
