//! Chat route: real composition (`hc` + SQLite) and TUI.
//!
//! The real adapter is built here; no simulated adapter enters the production
//! path. Without `hc`, the session opens `disconnected` with a reason and the
//! queue holds — nothing is invented.

#![allow(dead_code)]

mod coordinator;
mod keys;
mod render;
mod tui;
mod view;

use std::io::{IsTerminal, Write};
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
    let confirm = options.confirm_action_policy;
    let policy = options.action_policy.clone();
    let mut coordinator = ChatCoordinator::open(options, Box::new(adapter), store)?;
    if confirm {
        let policy = policy.ok_or("--confirm-action-policy needs --action-policy")?;
        if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
            return Err(
                "--confirm-action-policy requires an interactive terminal; a flag alone cannot confirm a policy"
                    .to_owned(),
            );
        }
        let mut stdout = std::io::stdout().lock();
        coordinator.display_action_policy_confirmation(&policy, &mut stdout)?;
        drop(stdout);
        eprint!("Type the displayed nonce to confirm this exact policy: ");
        std::io::stderr()
            .flush()
            .map_err(|error| format!("confirmation prompt: {error}"))?;
        let mut entered_nonce = String::new();
        std::io::stdin()
            .read_line(&mut entered_nonce)
            .map_err(|error| format!("read policy confirmation: {error}"))?;
        coordinator.confirm_action_policy(&policy, entered_nonce.trim())?;
        return Ok(());
    }
    tui::run(coordinator, plain)
}
