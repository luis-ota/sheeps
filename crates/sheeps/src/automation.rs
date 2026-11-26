//! Composition root of the automation edge.
//!
//! One canonical [`sheeps_store::Store`] is opened here and lent to
//! `sheeps-server` through `EdgeBackend`. `CanonicalCoordinator` implements the
//! server's `CoordinatorApi` by running `sheeps_core::DomainService` over
//! `sheeps_store::DomainStore` (a `StorePort`) on that same connection. Bots,
//! runs, attempts, approvals, outbox and audit therefore live in the canonical
//! store; the edge never opens `automation.sqlite3` and never becomes a second
//! writer.
//!
//! The listener is disabled by default. It is configured by an explicit TOML
//! file (`--config`) and flags; secrets are referenced by environment variable
//! name and never written in the file. Action mediation, allowlists, Browser
//! and WebTools are deliberately not wired here.

use std::collections::BTreeSet;
use std::future::Future;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension};
use serde::Deserialize;
use sheeps_core::error::{DomainError, DomainResult};
use sheeps_core::ids::{AttemptId, BotId, RunId};
use sheeps_core::model::run::FailureKind;
use sheeps_core::model::schedule::RunTrigger;
use sheeps_core::model::{
    Bot, IdempotencyKey, NewRun, ProviderConfig, ReasonCode, RunLimits, RunState,
};
use sheeps_core::policy::{Fence as CoreFence, PolicySnapshot, PolicyVersion};
use sheeps_core::ports::store::StorePort;
use sheeps_core::ports::{
    Clock, RuntimeObservation, RuntimePort, SpawnRequest, TerminalRef, UlidIdGenerator,
};
use sheeps_core::secret::SecretValue;
use sheeps_core::service::DomainService;
use sheeps_core::time::Timestamp;
use sheeps_server::auth::{ApiToken, Scope, TokenRegistry};
use sheeps_server::automation::{AutomationConfig, AutomationRegistry};
use sheeps_server::hooks::{HookConfig, HookRegistry};
use sheeps_server::runtime::{
    CoordinatorApi, Fence, InvocationReceipt, InvocationRequest, PersistedRun, RuntimePortInvoker,
    SheepInvoker, SheepSpec,
};
use sheeps_server::server::{ListenerPolicy, ServerConfig, ServerState, serve};
use sheeps_server::{EdgeBackend, ServerError, ServerResult, ServerStore};
use sheeps_store::{DomainStore, Store};

mod config;
mod coordinator;
mod runtime;

pub use config::ServerArgs;
use config::*;
use coordinator::*;
pub use runtime::run_cli;
#[cfg(test)]
use runtime::*;

#[cfg(test)]
mod tests;
