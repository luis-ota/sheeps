//! Erros do store.

use thiserror::Error;

/// Erros de persistência do Sheeps.
#[derive(Debug, Error)]
pub enum StoreError {
    /// Operação exige a fase de persistência real (scaffold).
    #[error("store ainda não implementado nesta fase: {0}")]
    Unimplemented(&'static str),

    /// Caminho de banco inválido.
    #[error("caminho de banco inválido: {0}")]
    InvalidPath(String),
}
