//! `sheeps-server`: Sheeps HTTP edge and autonomy runtime.
//!
//! This crate is a lean adapter over the herd's single source of truth:
//!
//! - **Signed webhook**: HMAC-SHA-256 over the exact bytes, timestamp window,
//!   key id and persistent dedupe; `202` only after commit.
//! - **Durable queue**: `work_items` per workspace, transactional claim with a
//!   lease and fencing token; an old worker cannot finish after a takeover.
//! - **Scheduler**: occurrence ledger `(schedule_id, scheduled_for)` with
//!   explicit catch-up and overlap; never two runs of the same window.
//! - **Wakes**: durable, coalesced domain events with a cursor.
//! - **Approvals**: gate bound to the exact action digest, TTL, ordering and a
//!   strictly human decision; no token can approve.
//! - **Real runtime**: the sheep is invoked through `RuntimePort` with
//!   structured `argv`. There is no shell, `sh -c`, host file read or raw `hc`
//!   client in this crate.
//!
//! Everything is co-located: the edge uses one write connection and
//! `BEGIN IMMEDIATE` transactions, like the coordinator. The schema is
//! idempotent and lives in the same `state.sqlite3`.

pub mod auth;
pub mod automation;
pub mod cron;
pub mod crypto;
pub mod error;
pub mod hooks;
pub mod http;
pub mod runtime;
pub mod server;
pub mod store;
pub mod worker;

pub use auth::{ApiToken, Principal, Scope, TokenRegistry};
pub use automation::{AutomationConfig, AutomationRegistry};
pub use error::{ServerError, ServerResult};
pub use hooks::{HookConfig, HookRegistry};
pub use runtime::{Fence, SheepRegistry, SheepSpec};
pub use server::{ServerConfig, ServerState, WebhookReceipt, serve};
pub use store::ServerStore;
pub use worker::TickReport;
