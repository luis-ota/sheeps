//! CLI definition (clap).
//!
//! `init` is the `f0` onboarding path. The remaining commands are still
//! placeholders and land in later phases (docs/engineering/foundation.md §5).

use std::path::PathBuf;

use clap::{Parser, Subcommand};

use crate::accounts::{AccountsCommand, PoolsCommand};
use crate::integrations::cli::IntegrationsCommand;

/// control plane in the terminal for teams of autonomous agents.
#[derive(Debug, Parser)]
#[command(
    name = "sheeps",
    version,
    about = "control plane in the terminal for teams of autonomous agents",
    long_about = "control plane in the terminal for teams of autonomous agents.\n\nrun without a subcommand to open the interactive TUI, the same as `sheeps tui`. on the very first run it opens the dedicated first-run screen instead."
)]
pub struct Cli {
    /// skip the cinematic TUI entry screen
    #[arg(long, global = true)]
    pub no_intro: bool,
    #[command(subcommand)]
    pub command: Option<Command>,
}

/// cli subcommands.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// detects the most-used local engine and creates the read-only bento config
    Init {
        /// use this engine instead of the detected recommendation
        #[arg(long, value_name = "ID")]
        engine: Option<String>,
        /// workspace path; defaults to the current directory
        #[arg(long, value_name = "PATH")]
        workspace: Option<PathBuf>,
        /// accept every default without prompting
        #[arg(long)]
        no_input: bool,
        /// emit one json object per step and no ansi output
        #[arg(long)]
        json: bool,
        /// count engine command names in the shell history (signal s6)
        #[arg(long)]
        scan_history: bool,
    },
    /// open the dedicated first-run screen (also opens on the first run of `sheeps`)
    Onboarding {
        /// render the final frame directly, without the arrival animation
        #[arg(long)]
        no_motion: bool,
        /// no color, no ornamental unicode and no animation
        #[arg(long)]
        plain: bool,
        /// workspace path; defaults to the current directory
        #[arg(long, value_name = "PATH")]
        workspace: Option<PathBuf>,
    },
    /// print a basic environment diagnostic
    Doctor,
    /// manage nonsecret codex/openai account enrollments and capacity routing
    Accounts(AccountsCommand),
    /// inspect account pools and coordinated capacity waits
    Pools(PoolsCommand),
    /// list, show and grant the owner's official third-party CLIs
    Integrations(IntegrationsCommand),
    /// open the interactive TUI (the default when no subcommand is given)
    Tui {
        /// plain text: disables color, animation and unicode ornaments
        #[arg(long)]
        plain: bool,
    },
    /// opens the flock chat over the durable store and the real herdr-core
    Chat {
        /// sheep of this session
        #[arg(long, default_value = "mimosa")]
        bot: String,
        /// role shown in the header (it does not change behavior)
        #[arg(long, default_value = "implementer")]
        role: String,
        /// sheep working directory; defaults to the current directory
        #[arg(long, value_name = "PATH")]
        cwd: Option<PathBuf>,
        /// resumes an existing session (`sess_<ULID>`)
        #[arg(long, value_name = "ID")]
        session: Option<String>,
        /// flock id; defaults to a hash of the canonical working directory
        #[arg(long, value_name = "ID")]
        flock: Option<String>,
        /// adapter id recorded in the session
        #[arg(long, default_value = "opencode")]
        adapter: String,
        /// text mode: no color or styles
        #[arg(long)]
        plain: bool,
        /// operator-authored action allowlist; absent means default deny
        #[arg(long, value_name = "PATH")]
        action_policy: Option<PathBuf>,
        /// sheep program and arguments, after `--`
        #[arg(last = true, value_name = "ARGV")]
        command: Vec<String>,
    },
    /// measure TUI latencies (render, input-to-render, startup) with a synthetic backend
    Bench {
        /// samples per metric and size
        #[arg(long, default_value_t = 1000)]
        samples: u32,
        /// synthetic bots in the benchmark fixture
        #[arg(long, default_value_t = 12)]
        bots: u32,
        /// plain text: no unicode ornaments
        #[arg(long)]
        plain: bool,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;
    use clap::error::ErrorKind;

    #[test]
    fn no_subcommand_is_valid_and_means_tui() {
        let cli = Cli::try_parse_from(["sheeps"]).expect("no subcommand is valid");
        assert!(cli.command.is_none());
    }

    #[test]
    fn tui_subcommand_remains_an_alias() {
        let cli = Cli::try_parse_from(["sheeps", "tui"]).expect("tui parses");
        assert!(matches!(cli.command, Some(Command::Tui { plain: false })));

        let cli = Cli::try_parse_from(["sheeps", "tui", "--plain"]).expect("tui --plain parses");
        assert!(matches!(cli.command, Some(Command::Tui { plain: true })));
    }

    #[test]
    fn explicit_commands_still_parse() {
        assert!(matches!(
            Cli::try_parse_from(["sheeps", "doctor"])
                .expect("doctor parses")
                .command,
            Some(Command::Doctor)
        ));
        assert!(matches!(
            Cli::try_parse_from(["sheeps", "bench"])
                .expect("bench parses")
                .command,
            Some(Command::Bench { .. })
        ));
        assert!(matches!(
            Cli::try_parse_from(["sheeps", "init", "--no-input"])
                .expect("init parses")
                .command,
            Some(Command::Init { .. })
        ));
        assert!(matches!(
            Cli::try_parse_from(["sheeps", "onboarding"])
                .expect("onboarding parses")
                .command,
            Some(Command::Onboarding { .. })
        ));
    }

    #[test]
    fn legacy_cli_policy_confirmation_flag_is_rejected() {
        let error = Cli::try_parse_from([
            "sheeps",
            "chat",
            "--action-policy",
            "policy.toml",
            "--confirm-action-policy",
        ])
        .expect_err("CLI-only confirmation must not be available");
        assert_eq!(error.kind(), ErrorKind::UnknownArgument);
    }

    #[test]
    fn help_lists_every_command_and_the_default() {
        let help = Cli::command().render_long_help().to_string();
        for expected in [
            "init",
            "onboarding",
            "doctor",
            "accounts",
            "pools",
            "tui",
            "chat",
            "bench",
            "run without a subcommand",
            "the default when no subcommand",
        ] {
            assert!(help.contains(expected), "help misses {expected}: {help}");
        }

        let error = Cli::try_parse_from(["sheeps", "--help"]).expect_err("--help exits early");
        assert_eq!(error.kind(), ErrorKind::DisplayHelp);
        assert!(error.to_string().contains("tui"));
    }

    /// Every about, long_about and argument help we define starts lowercase.
    /// clap's own `help`/`version` texts are excluded: they are not ours.
    #[test]
    fn every_help_text_starts_lowercase() {
        fn assert_lowercase(label: &str, text: &str) {
            if let Some(first) = text.chars().next() {
                assert!(!first.is_uppercase(), "{label} starts uppercase: {text}");
            }
        }

        fn check(command: &clap::Command, path: &str) {
            let about = [command.get_about(), command.get_long_about()];
            for text in about.into_iter().flatten() {
                assert_lowercase(path, &text.to_string());
            }
            for arg in command.get_arguments() {
                if matches!(arg.get_long(), Some("help" | "version")) {
                    continue;
                }
                let label = format!("{path} --{}", arg.get_long().unwrap_or("arg"));
                let help = [arg.get_help(), arg.get_long_help()];
                for text in help.into_iter().flatten() {
                    assert_lowercase(&label, &text.to_string());
                }
            }
            for sub in command.get_subcommands() {
                if sub.get_name() == "help" {
                    continue;
                }
                check(sub, &format!("{path} {}", sub.get_name()));
            }
        }

        check(&Cli::command(), "sheeps");
    }
}
