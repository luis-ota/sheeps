//! CLI definition (clap).

use std::path::PathBuf;

use clap::builder::StyledStr;
use clap::{CommandFactory, Parser, Subcommand};

use crate::accounts::{AccountsCommand, PoolsCommand};
use crate::bots::cli::BotsCommand;
use crate::browser_cmd::BrowserCommand;
use crate::capataz_cmd::CapatazCommand;
use crate::config_cmd::{ConfigCommand, GrantsCommand};
use crate::integrations::cli::IntegrationsCommand;
use crate::memory_cmd::MemoryCommand;
use crate::plugin_cmd::PluginCommand;
use crate::runs_cmd::RunsCommand;
use crate::schedule_cmd::ScheduleCommand;
use crate::secret_cmd::SecretCommand;
use crate::server_cmd::{AutomationCommand, SendArgs, ServeArgs};
use crate::settings::SettingsCommand;
use crate::web_cmd::WebCommand;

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
    /// print a full environment diagnostic
    Doctor {
        /// emit machine-readable json diagnostic report
        #[arg(long)]
        json: bool,
    },
    /// start the sheeps HTTP edge and autonomy worker
    #[command(alias = "server")]
    Serve(ServeArgs),
    /// manage automations, webhook deliveries, and signatures
    Automation(AutomationCommand),
    /// publish a wake event into the durable automation event log
    Send(SendArgs),
    /// inspect browse runtime, profiles, grants, and invoke browser.* tools
    Browser(BrowserCommand),
    /// inspect and invoke Exa search.* and Firecrawl Local web.* tools
    Web(WebCommand),
    /// create, list, pause, resume, and run recurring bot schedules
    Schedule(ScheduleCommand),
    /// install, enable, disable, list and describe subprocess plugins
    Plugin(PluginCommand),
    /// manage secret references without storing plaintext in config or sqlite
    Secret(SecretCommand),
    /// validate, inspect layered origins, and print JSON Schema for config
    Config(ConfigCommand),
    /// list and revoke active chat action grants
    Grants(GrantsCommand),
    /// manage Capataz workspaces, steward grants, and brain model routing
    Capataz(CapatazCommand),
    /// search, inspect, create, verify, forget, purge, and project durable memory
    Memory(MemoryCommand),
    /// inspect, pause, resume, and cancel coordinated run wait tickets
    Runs(RunsCommand),
    /// manage nonsecret codex/openai account enrollments and capacity routing
    Accounts(AccountsCommand),
    /// inspect account pools and coordinated capacity waits
    Pools(PoolsCommand),
    /// list, show and grant the owner's official third-party CLIs
    Integrations(IntegrationsCommand),
    /// register, list and archive the sheeps a chat can pin to a canvas tile
    Bots(BotsCommand),
    /// inspect or update persistent sheeps settings in config.toml
    Settings(SettingsCommand),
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

/// The command tree `sheeps` parses with. The generated `-h`, `-V` and `help`
/// keep their flags and behaviour; only their texts and the layout change.
///
/// `build` is clap's public way to materialise the generated flags, and it
/// expands the `help` subtree the same way clap does for `help <cmd>` at parse
/// time. Nothing here is reimplemented: the tests cover `help <cmd>`, `help help`,
/// `-h`, `--help` and `-V`.
pub fn localized_command() -> clap::Command {
    let mut command = Cli::command();
    command.build();
    localize(command)
}

/// The help layout of `command`: clap's default sections in its order
/// (commands, arguments, options), each only when it has something to show, in
/// the header style of the command's styles. The `usage:` line keeps the usage
/// style, and the template ends without a trailing blank line.
fn help_template(command: &clap::Command) -> StyledStr {
    let styles = command.get_styles();
    let usage = styles.get_usage();
    let header = styles.get_header();
    let mut template = format!(
        "{{before-help}}{{about-with-newline}}\n{}usage:{} {{usage}}",
        usage.render(),
        usage.render_reset()
    );
    let has_subcommands = command.get_subcommands().any(|sub| !sub.is_hide_set());
    let has_positionals = command
        .get_arguments()
        .any(|arg| arg.is_positional() && !arg.is_hide_set());
    let has_options = command
        .get_arguments()
        .any(|arg| !arg.is_positional() && !arg.is_hide_set());
    let sections = [
        (has_subcommands, "commands", "{subcommands}"),
        (has_positionals, "arguments", "{positionals}"),
        (has_options, "options", "{options}"),
    ];
    for (shown, heading, tag) in sections {
        if shown {
            template.push_str(&format!(
                "\n\n{}{heading}:{}\n{tag}",
                header.render(),
                header.render_reset()
            ));
        }
    }
    template.push_str("{after-help}");
    StyledStr::from(template)
}

fn localize(command: clap::Command) -> clap::Command {
    let template = help_template(&command);
    let mut command = command.help_template(template);
    if has_arg(&command, "help") {
        command = command.mut_arg("help", |arg| {
            arg.help("print help")
                .long_help("print help (see a summary with '-h')")
        });
    }
    if has_arg(&command, "version") {
        command = command.mut_arg("version", |arg| arg.help("print version"));
    }
    if has_subcommand(&command, "help") {
        command = command.mut_subcommand("help", |sub| {
            sub.about("print this message or the help of the given subcommand(s)")
        });
    }
    command.mut_subcommands(localize)
}

fn has_arg(command: &clap::Command, id: &str) -> bool {
    command.get_arguments().any(|arg| arg.get_id() == id)
}

fn has_subcommand(command: &clap::Command, name: &str) -> bool {
    command.get_subcommands().any(|sub| sub.get_name() == name)
}

#[cfg(test)]
mod tests {
    use super::*;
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
            Some(Command::Doctor { json: false })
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
        let help = localized_command().render_long_help().to_string();
        for expected in [
            "init",
            "onboarding",
            "doctor",
            "accounts",
            "pools",
            "bots",
            "tui",
            "chat",
            "bench",
            "run without a subcommand",
            "the default when no subcommand",
        ] {
            assert!(help.contains(expected), "help misses {expected}: {help}");
        }

        let error = localized_command()
            .try_get_matches_from(["sheeps", "--help"])
            .expect_err("--help exits early");
        assert_eq!(error.kind(), ErrorKind::DisplayHelp);
        assert!(error.to_string().contains("tui"));
    }

    fn assert_lowercase(label: &str, text: &str) {
        if let Some(first) = text.chars().next() {
            assert!(!first.is_uppercase(), "{label} starts uppercase: {text}");
        }
    }

    /// Every about, help text and heading we define, the generated `help`,
    /// `-h`, `-V` included, starts lowercase.
    #[test]
    fn every_help_text_and_heading_starts_lowercase() {
        fn check(command: &clap::Command, path: &str) {
            let about = [command.get_about(), command.get_long_about()];
            for text in about.into_iter().flatten() {
                assert_lowercase(path, &text.to_string());
            }
            if let Some(heading) = command.get_subcommand_help_heading() {
                assert_lowercase(path, heading);
            }
            for arg in command.get_arguments() {
                let label = format!("{path} --{}", arg.get_long().unwrap_or("arg"));
                let help = [arg.get_help(), arg.get_long_help()];
                for text in help.into_iter().flatten() {
                    assert_lowercase(&label, &text.to_string());
                }
                if let Some(heading) = arg.get_help_heading() {
                    assert_lowercase(&label, heading);
                }
            }
            for sub in command.get_subcommands() {
                check(sub, &format!("{path} {}", sub.get_name()));
            }
        }

        check(&localized_command(), "sheeps");
    }

    /// What a user reads: no unindented line (heading or about) and no
    /// generated text starts with a capital, in any command's `--help`.
    #[test]
    fn every_rendered_help_is_lowercase() {
        fn check(command: &clap::Command, path: &str) {
            let mut command = command.clone();
            let help = command.render_long_help().to_string();
            for line in help.lines() {
                if !line.is_empty() && !line.starts_with(' ') {
                    assert_lowercase(path, line);
                }
            }
            for generated in ["Usage", "Options", "Commands", "Arguments", "Print"] {
                assert!(
                    !help.contains(generated),
                    "{path} shows {generated}: {help}"
                );
            }
            for sub in command.get_subcommands() {
                check(sub, &format!("{path} {}", sub.get_name()));
            }
        }

        check(&localized_command(), "sheeps");
    }

    /// `-h`, `--help`, `-V` and `sheeps help <cmd>` keep their behaviour; only
    /// their texts changed.
    #[test]
    fn help_and_version_keep_their_behaviour() {
        let short = localized_command()
            .try_get_matches_from(["sheeps", "-h"])
            .expect_err("-h displays help");
        assert_eq!(short.kind(), ErrorKind::DisplayHelp);
        assert!(short.to_string().contains("usage: sheeps"));

        let long = localized_command()
            .try_get_matches_from(["sheeps", "--help"])
            .expect_err("--help displays help");
        assert_eq!(long.kind(), ErrorKind::DisplayHelp);
        assert!(
            long.to_string()
                .contains("print help (see a summary with '-h')")
        );

        let version = localized_command()
            .try_get_matches_from(["sheeps", "-V"])
            .expect_err("-V displays the version");
        assert_eq!(version.kind(), ErrorKind::DisplayVersion);
        assert!(version.to_string().starts_with("sheeps "));

        let chat = localized_command()
            .try_get_matches_from(["sheeps", "help", "chat"])
            .expect_err("help chat displays the chat help");
        assert_eq!(chat.kind(), ErrorKind::DisplayHelp);
        assert!(chat.to_string().contains("usage: sheeps chat"));

        let help_help = localized_command()
            .try_get_matches_from(["sheeps", "help", "help"])
            .expect_err("help help displays the help command's help");
        assert_eq!(help_help.kind(), ErrorKind::DisplayHelp);
        assert!(help_help.to_string().contains("usage: sheeps help"));
    }

    #[test]
    fn the_localized_tree_passes_clap_debug_asserts() {
        localized_command().debug_assert();
    }

    #[test]
    fn arguments_section_comes_before_options() {
        let error = localized_command()
            .try_get_matches_from(["sheeps", "chat", "--help"])
            .expect_err("chat --help displays help");
        let help = error.to_string();
        let arguments = help
            .find("arguments:")
            .expect("chat has an arguments section");
        let options = help.find("options:").expect("chat has an options section");
        assert!(
            arguments < options,
            "arguments must precede options: {help}"
        );
    }

    #[test]
    fn a_command_without_user_arguments_ends_without_a_blank_line() {
        let error = localized_command()
            .try_get_matches_from(["sheeps", "doctor", "--help"])
            .expect_err("doctor --help displays help");
        let help = error.to_string();
        assert!(!help.contains("arguments:"), "{help}");
        assert!(help.ends_with('\n') && !help.ends_with("\n\n"), "{help:?}");
    }
}
