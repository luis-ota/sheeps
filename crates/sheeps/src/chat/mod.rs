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

/// Sheep argv for `sheeps chat` when none is given after `--`. Known adapter
/// ids resolve to their real CLI binary via [`sheeps_core::onboarding::engine_spec`];
/// any other non-empty adapter id passes through as its own binary name so an
/// unknown engine fails honestly instead of silently launching `opencode`.
/// No permission or mode flag is added, and an explicit command always wins.
pub fn default_command(adapter: &str, command: Vec<String>) -> Vec<String> {
    if !command.is_empty() {
        return command;
    }
    let binary = sheeps_core::onboarding::engine_spec(adapter)
        .map(|spec| spec.binary)
        .unwrap_or_else(|| {
            if adapter.is_empty() {
                "opencode"
            } else {
                adapter
            }
        });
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
    fn known_adapters_map_to_their_real_cli_binaries() {
        for (adapter, expected) in [
            ("agy", "agy"),
            ("aider", "aider"),
            ("claude", "claude"),
            ("codex", "codex"),
            ("gemini", "gemini"),
            ("opencode", "opencode"),
        ] {
            assert_eq!(
                default_command(adapter, Vec::new()),
                vec![expected.to_owned()],
                "adapter {adapter}"
            );
        }
    }

    #[test]
    fn unknown_adapter_passes_through_its_own_name_instead_of_opencode() {
        assert_eq!(
            default_command("unknown-engine", Vec::new()),
            vec!["unknown-engine".to_owned()]
        );
        assert_eq!(default_command("", Vec::new()), vec!["opencode".to_owned()]);
    }

    #[test]
    fn an_explicit_command_is_never_replaced() {
        let explicit = vec!["sh".to_owned(), "-c".to_owned()];
        assert_eq!(default_command("agy", explicit.clone()), explicit);
        assert_eq!(default_command("claude", explicit.clone()), explicit);
        assert_eq!(default_command("opencode", explicit.clone()), explicit);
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
