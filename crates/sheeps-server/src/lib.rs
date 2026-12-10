//! `sheeps-server`: Sheeps HTTP edge and autonomy runtime.
//!
//! This crate is a library. It is **not** linked into the `sheeps` binary: no
//! `sheeps` code path starts a listener, a worker or a scheduler from here.
//! A future composition root must wire it explicitly.
//!
//! What the crate provides:
//!
//! - **Signed webhook**: HMAC-SHA-256 (`v2`) over
//!   `timestamp.event.idempotency_key.body`, timestamp window, key id and
//!   persistent dedupe; `202` only after commit.
//! - **Durable queue**: `work_items` per workspace, transactional claim with a
//!   lease and fencing token; an old worker cannot finish after a takeover.
//! - **Scheduler**: occurrence ledger `(schedule_id, scheduled_for)` with
//!   explicit catch-up and overlap; never two runs of the same window.
//! - **Wakes**: durable, coalesced domain events with a cursor.
//! - **Approvals**: gate bound to the exact action digest, TTL, ordering and a
//!   strictly human decision; no token can approve.
//! - **Runtime boundary**: a sheep is invoked through `RuntimePort` with
//!   structured `argv`. There is no shell, `sh -c`, host file read or raw `hc`
//!   client in this crate. The default invoker is [`DisabledRuntime`], which
//!   refuses to start anything.
//!
//! Production adapters, both over the canonical store's single writer:
//!
//! - [`EdgeBackend`] is implemented for `sheeps_store::Store`. The composition
//!   root hands the store to [`ServerStore::from_backend`]; the edge never opens
//!   a database file and never creates a second writer.
//! - [`CoordinatorApi`] is implemented by [`StoreCoordinator`], which persists
//!   runs, attempts and terminal bindings through `sheeps_core::DomainService`
//!   and `sheeps_store::DomainStore` on that same connection.
//!
//! The edge schema is part of the canonical migrations of `sheeps-store`
//! (`0009`–`0011`; the edge tables are created by `0010_automation_edge.sql`).
//! There is no separate `automation.sqlite3`.
//!
//! The listener defaults to [`ListenerPolicy::LoopbackOnly`]. Local human
//! approval routes are off unless [`ServerConfig::allow_local_approvals`] is
//! set explicitly.
//!
//! All edge decisions (`delivery` + `work_item` + `audit`) use one
//! `BEGIN IMMEDIATE` transaction on the writer connection.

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
pub mod testing;
pub mod worker;

pub use auth::{ApiToken, Principal, Scope, TokenRegistry};
pub use automation::{AutomationConfig, AutomationRegistry};
pub use error::{ServerError, ServerResult};
pub use hooks::{HookConfig, HookRegistry};
pub use runtime::{
    CoordinatorApi, DisabledRuntime, Fence, PersistedRun, RuntimePortInvoker, SheepRegistry,
    SheepSpec, StoreCoordinator, SystemClock,
};
pub use server::{
    ListenerPolicy, ServerConfig, ServerState, StreamEvent, WebhookReceipt, serve,
    serve_with_shutdown,
};
pub use store::{EdgeBackend, ServerStore};
pub use worker::TickReport;
