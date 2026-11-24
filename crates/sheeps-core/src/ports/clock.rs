//! Relógio injetável; o domínio nunca lê o relógio do sistema diretamente.

use crate::time::Timestamp;

/// Fornece o instante atual em milissegundos desde Unix epoch.
pub trait Clock {
    /// Retorna o instante atual.
    fn now(&self) -> Timestamp;
}
