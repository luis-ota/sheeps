//! Composition root: liga domínio (`sheeps-core`) e persistência
//! (`sheeps-store`). O adaptador do herdr-core ainda não existe, então
//! nenhum runtime, coordenador ou I/O real de terminal é montado aqui.

use std::path::PathBuf;

use sheeps_core::config::SheepsConfig;

/// Contexto da aplicação montado com valores padrão.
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
        tracing::debug!(?state_path, "caminho de estado (placeholder)");
        Self {
            config: SheepsConfig::default(),
            state_path,
        }
    }
}

impl AppContext {
    /// Abre o store placeholder (não toca no disco nesta fase).
    pub fn open_store(&self) -> Result<sheeps_store::Store, sheeps_store::StoreError> {
        sheeps_store::Store::open(&self.state_path)
    }
}
