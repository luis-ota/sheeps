//! Durable memory persistence.
//!
//! Records, versions, events, episodes, FTS5 retrieval, and generated Markdown
//! projections share the coordinator's SQLite store and its single writer.

mod episodes;
mod projection;
mod purge_and_curator;
mod records;
mod search;

pub use projection::{DEFAULT_CORE_BUDGET_TOKENS, MemoryProjectionReport};
pub use purge_and_curator::{CuratorReport, PurgeQueueEntry};
