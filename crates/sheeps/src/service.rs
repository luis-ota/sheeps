//! Composition root placeholder: liga domínio (`sheeps-core`), adaptador
//! (`sheeps-herdr`) e persistência (`sheeps-store`). Nenhum coordenador,
//! runtime ou I/O real ainda.

use std::path::PathBuf;

use sheeps_core::config::SheepsConfig;
use sheeps_herdr::StubHerdr;

/// Contexto da aplicação montado com valores padrão (placeholder).
#[derive(Debug)]
pub struct AppContext {
    pub config: SheepsConfig,
    pub herdr: StubHerdr,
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
            herdr: StubHerdr,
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
