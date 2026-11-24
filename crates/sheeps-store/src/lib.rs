//! sheeps-store: persistência local do Sheeps (SQLite WAL).
//!
//! Scaffold: define a forma do [`Store`] e das migrations, mas **não** abre
//! conexão, não cria schema e não implementa repositórios ainda. Quando a
//! fase de persistência chegar: WAL, `foreign_keys=ON`, `busy_timeout`,
//! `synchronous=FULL`, migrations atômicas via `user_version` e um writer
//! por rebanho (docs/engineering/foundation.md §6).

pub mod error;
pub mod migrations;

use std::path::{Path, PathBuf};

pub use error::StoreError;

/// Versão do SQLite embutido (prova de build; sem banco aberto).
pub fn sqlite_bundled_version() -> &'static str {
    rusqlite::version()
}

/// Handle placeholder do banco de um rebanho.
///
/// A conexão real (WAL, pragmas, backup pela API do SQLite) chega na fase
/// de persistência; por agora o handle apenas guarda o caminho do banco.
#[derive(Debug, Clone)]
pub struct Store {
    path: PathBuf,
}

impl Store {
    /// Registra o caminho do banco. Não cria nem abre o arquivo nesta fase.
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, StoreError> {
        let path = path.into();
        if path.as_os_str().is_empty() {
            return Err(StoreError::InvalidPath("caminho vazio".to_owned()));
        }
        tracing::debug!(?path, "store placeholder: caminho registrado");
        Ok(Self { path })
    }

    /// Caminho do banco de estado deste rebanho.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_placeholder_guarda_caminho() {
        let store = Store::open("state.sqlite3").expect("caminho válido");
        assert_eq!(store.path(), Path::new("state.sqlite3"));
    }

    #[test]
    fn caminho_vazio_e_rejeitado() {
        assert!(Store::open("").is_err());
    }

    #[test]
    fn versao_sqlite_bundled_disponivel() {
        assert!(!sqlite_bundled_version().is_empty());
    }
}
