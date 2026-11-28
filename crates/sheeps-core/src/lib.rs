//! sheeps-core: domínio do Sheeps.
//!
//! Regra estrutural (docs/engineering/foundation.md §13): este crate **não**
//! depende de `sheeps-herdr` nem de `sheeps-store`, de Tokio, rusqlite,
//! JSON-RPC ou tipos do `hc`. O composition root é o binário `sheeps`.
//! Nada aqui executa Herdr, banco ou terminal.
//!
//! A criação de IDs passa por [`ports::IdGenerator`], o tempo por
//! [`ports::Clock`] e toda mutação persistível passa por uma transação
//! [`ports::StoreTx`] com outbox de eventos.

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
