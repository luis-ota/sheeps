//! Chat route: real composition (`hc` + SQLite) and TUI.
//!
//! The real adapter is built here; no simulated adapter enters the production
//! path. Without `hc`, the session opens `disconnected` with a reason and the
//! queue holds — nothing is invented.

// Staged chat surface: some coordinator, gate, key and view items have no
// caller yet (milestones M4+ in the bot chat plan). Remove this allow once they
// are wired, so dead code is reported again.
#![allow(dead_code)]

mod coordinator;
mod keys;
mod render;
mod tui;
mod view;

use std::sync::Arc;

#[allow(unused_imports)]
pub use coordinator::{ActionPolicy, ActionRule, ChatCoordinator, ChatOptions};

use sheeps_herdr::chat::{ChatAdapterConfig, HerdrChatAdapter};
use sheeps_herdr::{HerdrClient, HerdrConfig, HerdrPort};

use crate::service::AppContext;

/// Opens chat with the real durable store and `hc`.
pub fn run(options: ChatOptions) -> Result<(), String> {
    let store = AppContext::default()
        .open_store()
        .map_err(|error| format!("store: {error}"))?;
    let config = HerdrConfig {
        request_timeout: std::time::Duration::from_secs(10),
        ..Default::default()
    };
    let client: Arc<dyn HerdrPort> = Arc::new(HerdrClient::new(config));
    let adapter = HerdrChatAdapter::new(
        client,
        ChatAdapterConfig::opaque(&options.flock_id, &options.adapter_id),
    )
    .map_err(|error| format!("chat adapter: {error}"))?;
    let plain = options.plain;
    let coordinator = ChatCoordinator::open(options, Box::new(adapter), store)?;
    tui::run(coordinator, plain)
}
