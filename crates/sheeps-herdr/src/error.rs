//! Erros do adaptador Herdr.

use thiserror::Error;

/// Erros do adaptador do herdr-core.
#[derive(Debug, Error)]
pub enum HerdrError {
    /// Operação exige o runtime real do `herdr-core` (não implementado).
    #[error("herdr-core indisponível (scaffold): {0}")]
    Unavailable(&'static str),

    /// Terminal não encontrado para a operação pedida.
    #[error("terminal desconhecido: {0}")]
    UnknownTerminal(String),
}
