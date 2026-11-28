//! sheeps-core: Sheeps domain.
//!
//! Structural rule (docs/engineering/foundation.md §13): this crate **does not**
//! depends on neither `sheeps-herdr` nor `sheeps-store`, nor on Tokio, rusqlite,
//! JSON-RPC or `hc` types. The composition root is the `sheeps` binary.
//! Nothing here runs Herdr, a database or a terminal.
//!
//! ID creation goes through [`ports::IdGenerator`], time through
//! [`ports::Clock`], and every persistable mutation goes through a transaction
//! [`ports::StoreTx`] with an event outbox.

pub mod accounting;
pub mod accounts;
pub mod chat;
pub mod config;
pub mod error;
pub mod events;
pub mod hash;
pub mod ids;
pub mod integrations;
pub mod memory;
pub mod model;
pub mod models;
pub mod onboarding;
pub mod plugin;
pub mod policy;
pub mod ports;
pub mod project;
pub mod proposal;
pub mod reconcile;
pub mod scheduler;
pub mod secret;
pub mod service;
pub mod time;

pub use error::{ConflictCode, DomainError, DomainResult};
pub use events::{DomainEvent, EventKind, EventMeta, EventPayload};
pub use hash::ContentHash;
pub use time::Timestamp;

#[cfg(test)]
pub(crate) mod test_support;
