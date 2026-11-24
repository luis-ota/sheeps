//! Caminhos nativos via `directories` (docs/engineering/foundation.md §8).
//! Placeholder: nenhum arquivo ou diretório é criado nesta fase.

use std::path::PathBuf;

/// Diretório de configuração global (`$XDG_CONFIG_HOME/sheeps` no Linux;
/// caminhos nativos no macOS/Windows).
pub fn config_dir() -> Option<PathBuf> {
    project_dirs().map(|dirs| dirs.config_dir().to_owned())
}

/// Diretório local de dados (placeholder do futuro diretório de estado;
/// a versão final usará `$XDG_STATE_HOME/sheeps/<rebanho>/state.sqlite3`).
pub fn state_dir() -> Option<PathBuf> {
    project_dirs().map(|dirs| dirs.data_local_dir().to_owned())
}

fn project_dirs() -> Option<directories::ProjectDirs> {
    directories::ProjectDirs::from("dev", "sheeps", "sheeps")
}
