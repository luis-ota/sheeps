//! `sheeps-server`: Sheeps HTTP edge and autonomy runtime.
//!
//! This crate is a lean adapter over the herd's single source of truth:
//!
//! - **Signed webhook**: HMAC-SHA-256 over
//!   `timestamp.event.idempotency_key.body`, timestamp window, key id and
//!   persistent dedupe; `202` only after commit.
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
//! **Prototype boundary:** this crate is intentionally isolated and is not yet
//! integrable with the coordinator. It opens its own automation database and
//! refuses the coordinator's `state.sqlite3`; it never creates a second writer
//! on the coordinator store. Production integration must replace the store and
//! run creation with `StorePort`/`DomainService` adapters instead of weakening
//! this guard.
//!
//! Everything is isolated: the edge uses one write connection and
//! `BEGIN IMMEDIATE` transactions in its prototype database. The schema is
//! idempotent and lives in a separate `automation.sqlite3`.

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
pub use runtime::{
    CoordinatorApi, Fence, PersistedRun, RuntimePortInvoker, SheepRegistry, SheepSpec,
};
pub use server::{ListenerPolicy, ServerConfig, ServerState, WebhookReceipt, serve};
pub use store::ServerStore;
pub use worker::TickReport;
