//! Erros de domínio do Sheeps.

use thiserror::Error;

/// Erro de domínio (placeholder — casos reais chegam com as fases de
/// runtime, persistência e política).
#[derive(Debug, Error)]
pub enum DomainError {
    /// Operação exige componente ainda não implementado nesta fase.
    #[error("ainda não implementado (scaffold): {0}")]
    Unimplemented(&'static str),

    /// Valor recebido fora do contrato do domínio.
    #[error("valor inválido: {0}")]
    InvalidValue(String),
}

/// Resultado padrão do domínio.
pub type DomainResult<T> = Result<T, DomainError>;
