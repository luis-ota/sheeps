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

/// Sheep argv for `sheeps chat` when none is given after `--`: the binary of
/// the adapter's engine (`agy` for `--adapter agy`), else `opencode` as before.
/// The argv is exactly the binary name; no permission or mode flag is added.
pub fn default_command(adapter: &str, command: Vec<String>) -> Vec<String> {
    if !command.is_empty() {
        return command;
    }
    let binary =
        sheeps_core::onboarding::engine_spec(adapter).map_or("opencode", |spec| spec.binary);
    vec![binary.to_owned()]
}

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

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    #[test]
    fn agy_adapter_launches_exactly_the_agy_binary() {
        assert_eq!(default_command("agy", Vec::new()), vec!["agy".to_owned()]);
    }

    #[test]
    fn agy_launch_adds_no_permission_or_mode_flag() {
        let argv = default_command("agy", Vec::new());
        assert_eq!(argv.len(), 1, "{argv:?}");
        let auto = argv.iter().any(|arg| arg == "auto");
        let skip = argv.iter().any(|arg| arg.contains("dangerously"));
        assert!(!auto && !skip, "{argv:?}");
    }

    #[test]
    fn other_adapters_keep_the_previous_opencode_default() {
        assert_eq!(
            default_command("opencode", Vec::new()),
            vec!["opencode".to_owned()]
        );
        assert_eq!(
            default_command("fake", Vec::new()),
            vec!["opencode".to_owned()]
        );
    }

    #[test]
    fn an_explicit_command_is_never_replaced() {
        let explicit = vec!["sh".to_owned(), "-c".to_owned()];
        assert_eq!(default_command("agy", explicit.clone()), explicit);
    }

    #[test]
    fn chat_sandbox_runs_agy_behind_the_clean_environment_prefix() {
        let config = ChatAdapterConfig::opaque("flock-test", "agy");
        assert_eq!(config.manifest.adapter_id, "agy");
        let argv = config
            .sandbox
            .argv(&default_command("agy", Vec::new()), &BTreeMap::new());
        assert_eq!(argv, vec!["env", "-i", "agy"]);
    }
}
