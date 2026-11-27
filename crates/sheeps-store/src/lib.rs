//! Persistência local durável do Sheeps em SQLite WAL.
//!
//! O [`Store`] é o único writer de um rebanho e mantém um lock de processo. O
//! [`ReaderStore`] abre conexões read-only curtas e nunca migra. Toda mutação
//! composta (estado + evento + outbox) usa `BEGIN IMMEDIATE`; efeitos externos
//! acontecem fora da transação e são confirmados por recibos duráveis.

pub mod account_model;
pub mod accounting;
pub mod backup;
pub mod chat_model;
pub mod connection;
pub mod domain_port;
pub mod error;
pub mod health;
pub mod idempotency;
pub mod memory;
pub mod migrations;
pub mod model;
pub mod outbox;
pub mod reader;
pub mod repositories;
pub mod validation;
pub mod writer;

pub use account_model::*;
pub use chat_model::*;
pub use domain_port::DomainStore;
pub use error::StoreError;
pub use health::HealthReport;
pub use memory::{DEFAULT_CORE_BUDGET_TOKENS, MemoryProjectionReport};
pub use model::*;
pub use reader::{ReaderStore, probe, with_reader};
pub use validation::Sha256Hash;
pub use writer::Store;

/// Versão do SQLite efetivamente embutido no binário.
pub fn sqlite_bundled_version() -> &'static str {
    rusqlite::version()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versao_sqlite_bundled_disponivel() {
        assert!(!sqlite_bundled_version().is_empty());
    }

    #[test]
    fn caminho_vazio_e_rejeitado() {
        assert!(matches!(Store::open(""), Err(StoreError::InvalidPath(_))));
    }
}
