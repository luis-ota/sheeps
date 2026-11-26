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
//! **Integration boundary:** the edge is an in-process adapter of the
//! coordinator. It runs its SQL on the canonical store's single writer
//! connection through [`store::EdgeBackend`], supplied by the composition root;
//! it never opens `automation.sqlite3` and never creates a second writer.
//! Domain runs, attempts, approvals, outbox and audit are created by
//! [`CoordinatorApi`] over `sheeps_core::DomainService` and `StorePort` on the
//! canonical store. The listener is configurable and authenticated, and stays
//! disabled by default in the composition root.
//!
//! All edge decisions (`delivery` + `work_item` + `audit`) use one
//! `BEGIN IMMEDIATE` transaction on that connection.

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

#[cfg(test)]
pub(crate) mod test_support;

pub use auth::{ApiToken, Principal, Scope, TokenRegistry};
pub use automation::{AutomationConfig, AutomationRegistry};
pub use error::{ServerError, ServerResult};
pub use hooks::{HookConfig, HookRegistry};
pub use runtime::{
    CoordinatorApi, Fence, PersistedRun, RuntimePortInvoker, SheepRegistry, SheepSpec,
};
pub use server::{ListenerPolicy, ServerConfig, ServerState, WebhookReceipt, serve};
pub use store::{EdgeBackend, ServerStore};
pub use worker::TickReport;
