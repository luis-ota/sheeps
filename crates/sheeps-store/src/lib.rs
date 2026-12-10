//! Sheeps' durable local persistence in SQLite WAL.
//!
//! The [`Store`] is the only writer of a herd and holds a process lock. The
//! [`ReaderStore`] opens short read-only connections and never migrates. Every
//! composite mutation (state + event + outbox) uses `BEGIN IMMEDIATE`; external effects
//! happen outside the transaction and are confirmed by durable receipts.

pub mod account_model;
pub mod accounting;
pub mod backup;
pub mod browser_model;
pub mod capataz_model;
pub mod chat_model;
pub mod chat_traffic;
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
pub use browser_model::*;
pub use capataz_model::*;
pub use chat_model::*;
pub use domain_port::DomainStore;
pub use error::StoreError;
pub use health::HealthReport;
pub use memory::{
    CuratorReport, DEFAULT_CORE_BUDGET_TOKENS, MemoryProjectionReport, PurgeQueueEntry,
};
pub use model::*;
pub use reader::{ReaderStore, probe, with_reader};
pub use validation::Sha256Hash;
pub use writer::Store;

/// SQLite version actually embedded in the binary.
pub fn sqlite_bundled_version() -> &'static str {
    rusqlite::version()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_sqlite_version_is_available() {
        assert!(!sqlite_bundled_version().is_empty());
    }

    #[test]
    fn empty_path_is_rejected() {
        assert!(matches!(Store::open(""), Err(StoreError::InvalidPath(_))));
    }
}
