//! sheeps-core: domínio do Sheeps.
//!
//! Regra estrutural (docs/engineering/foundation.md §13): este crate **não**
//! depende de `sheeps-herdr` nem de `sheeps-store`. O composition root é o
//! binário `sheeps`. Nada aqui executa Herdr, banco ou terminal — a fase
//! atual é SCAFFOLD: tipos e funções mínimas para evoluir com segurança.

pub mod config;
pub mod error;
pub mod events;
pub mod model;
pub mod plugin;
pub mod policy;
pub mod reconcile;
pub mod scheduler;
pub mod secret;
