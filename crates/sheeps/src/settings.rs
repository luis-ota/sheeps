//! CLI subcommand for viewing and updating sheeps settings in `config.toml`.

use std::io::IsTerminal;

use clap::{Args, Subcommand, ValueEnum};
use serde_json::json;

use crate::config_store;

#[derive(Debug, Args)]
pub struct SettingsCommand {
    #[command(subcommand)]
    pub action: SettingsAction,
}

#[derive(Debug, Subcommand)]
pub enum SettingsAction {
    /// show current settings from config.toml
    Show {
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// enable or disable automatic continuation when rate or quota limits reset
    AutoContinue {
        /// target state (`on` or `off`)
        #[arg(value_enum)]
        state: ToggleArg,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ToggleArg {
    On,
    Off,
}

impl ToggleArg {
    pub const fn as_bool(self) -> bool {
        matches!(self, Self::On)
    }
}

pub fn run(command: SettingsCommand) -> Result<(), String> {
    let path = config_store::config_file();
    run_with_path(command, path.as_deref())
}

fn run_with_path(command: SettingsCommand, path: Option<&std::path::Path>) -> Result<(), String> {
    match command.action {
        SettingsAction::Show { json: as_json } => {
            let config = config_store::load(path)?;
            emit(as_json, config.limits.auto_continue)
        }
        SettingsAction::AutoContinue {
            state,
            json: as_json,
        } => {
            let config = config_store::set_auto_continue(path, state.as_bool())?;
            emit(as_json, config.limits.auto_continue)
        }
    }
}

fn emit(as_json: bool, auto_continue: bool) -> Result<(), String> {
    if as_json || !std::io::stdout().is_terminal() {
        let value = json!({
            "limits": {
                "auto_continue": auto_continue,
            }
        });
        let text = serde_json::to_string(&value).map_err(|error| error.to_string())?;
        println!("{text}");
    } else {
        println!(
            "auto-continue on limits: {}",
            if auto_continue { "on" } else { "off" }
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Debug, Parser)]
    struct Wrapper {
        #[command(subcommand)]
        action: SettingsAction,
    }

    #[test]
    fn parses_settings_show_and_auto_continue() {
        let show = Wrapper::try_parse_from(["settings", "show", "--json"]).expect("show parses");
        assert!(matches!(show.action, SettingsAction::Show { json: true }));

        let on = Wrapper::try_parse_from(["settings", "auto-continue", "on"]).expect("on parses");
        assert!(matches!(
            on.action,
            SettingsAction::AutoContinue {
                state: ToggleArg::On,
                json: false
            }
        ));

        let off = Wrapper::try_parse_from(["settings", "auto-continue", "off", "--json"])
            .expect("off parses");
        assert!(matches!(
            off.action,
            SettingsAction::AutoContinue {
                state: ToggleArg::Off,
                json: true
            }
        ));
    }

    #[test]
    fn settings_command_toggles_config_atomically() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("cfg").join("config.toml");

        assert!(!config_store::auto_continue_enabled(Some(&path)).expect("default off"));

        run_with_path(
            SettingsCommand {
                action: SettingsAction::AutoContinue {
                    state: ToggleArg::On,
                    json: true,
                },
            },
            Some(&path),
        )
        .expect("turn on");
        assert!(config_store::auto_continue_enabled(Some(&path)).expect("now on"));

        run_with_path(
            SettingsCommand {
                action: SettingsAction::AutoContinue {
                    state: ToggleArg::Off,
                    json: true,
                },
            },
            Some(&path),
        )
        .expect("turn off");
        assert!(!config_store::auto_continue_enabled(Some(&path)).expect("now off"));
    }
}
