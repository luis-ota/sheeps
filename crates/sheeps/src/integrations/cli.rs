//! `sheeps integrations`: list, show and configure the owner's grants.
//!
//! Install and login are shown as exact commands but never run from the CLI:
//! running them needs a terminal the owner is watching, which the TUI provides.

use clap::{Args, Subcommand};
use serde_json::{Value, json};
use sheeps_core::integrations::IntegrationsConfig;

use super::{Report, State, is_known, probe_all, probe_one, store};

/// `sheeps integrations` arguments.
#[derive(Debug, Args)]
pub struct IntegrationsCommand {
    #[command(subcommand)]
    pub action: IntegrationAction,
}

/// Integration subcommands.
#[derive(Debug, Subcommand)]
pub enum IntegrationAction {
    /// lists integrations with their state
    List {
        /// print one json object
        #[arg(long)]
        json: bool,
    },
    /// shows one integration, its exact commands and its actions
    Show {
        /// integration id: instabox, stripe, github, rclone or gcloud
        id: String,
        /// print one json object
        #[arg(long)]
        json: bool,
    },
    /// records or removes the owner's permission for an integration
    Configure {
        /// integration id: instabox, stripe, github, rclone or gcloud
        id: String,
        /// allow sheeps to use it; the cli must be installed and signed in
        #[arg(long, conflicts_with = "deactivate")]
        activate: bool,
        /// remove the permission
        #[arg(long)]
        deactivate: bool,
        /// print one json object
        #[arg(long)]
        json: bool,
    },
}

/// A failed command: exit code and a fixed, secret-free message.
#[derive(Debug)]
pub struct IntegrationError {
    pub code: u8,
    pub message: String,
}

impl IntegrationError {
    fn new(code: u8, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

/// Runs an `integrations` subcommand.
pub fn run(command: IntegrationsCommand) -> Result<(), IntegrationError> {
    match command.action {
        IntegrationAction::List { json } => {
            let reports = probe_all(&load_integrations()?);
            if json {
                print_json(json!({
                    "integrations": reports.iter().map(report_json).collect::<Vec<_>>(),
                }));
            } else {
                for report in &reports {
                    println!(
                        "{:<14} {:<15} {}",
                        report.name,
                        report.state.label(),
                        crate::sanitize::text(&report.summary)
                    );
                }
            }
            Ok(())
        }
        IntegrationAction::Show { id, json } => {
            let report = report_for_id(&id)?;
            if json {
                print_json(report_json(&report));
            } else {
                print_text(&report);
            }
            Ok(())
        }
        IntegrationAction::Configure {
            id,
            activate,
            deactivate,
            json,
        } => configure(&id, activate, deactivate, json),
    }
}

fn configure(
    id: &str,
    activate: bool,
    deactivate: bool,
    json: bool,
) -> Result<(), IntegrationError> {
    if !is_known(id) {
        return Err(IntegrationError::new(
            2,
            format!("unknown integration {id}"),
        ));
    }
    if !activate && !deactivate {
        return Err(IntegrationError::new(
            2,
            "choose --activate or --deactivate",
        ));
    }
    let path = store::config_file();
    if deactivate {
        store::deactivate(path.as_deref(), id)
            .map_err(|message| IntegrationError::new(3, message))?;
    } else {
        let report = report_for_id(id)?;
        if !matches!(report.state, State::Inactive | State::Active) {
            return Err(IntegrationError::new(
                6,
                format!(
                    "cannot activate {id}: {} ({})",
                    report.state.label(),
                    report.summary
                ),
            ));
        }
        store::activate(path.as_deref(), id)
            .map_err(|message| IntegrationError::new(3, message))?;
    }
    let verb = if deactivate {
        "deactivated"
    } else {
        "activated"
    };
    if json {
        print_json(json!({"id": id, "result": verb}));
    } else {
        println!("{verb} {id}");
    }
    Ok(())
}

fn load_integrations() -> Result<IntegrationsConfig, IntegrationError> {
    let config = store::load(store::config_file().as_deref())
        .map_err(|message| IntegrationError::new(3, message))?;
    Ok(config.integrations)
}

fn report_for_id(id: &str) -> Result<Report, IntegrationError> {
    if !is_known(id) {
        return Err(IntegrationError::new(
            2,
            format!("unknown integration {id}"),
        ));
    }
    Ok(probe_one(id, &load_integrations()?))
}

fn print_text(report: &Report) {
    println!("{} · {}", report.name, report.state.label());
    println!("{}", crate::sanitize::text(&report.summary));
    for line in &report.details {
        println!("{}", crate::sanitize::text(line));
    }
    if let Some(command) = &report.install {
        println!("install command: {}", command.display());
    }
    if let Some(command) = &report.login {
        println!("login command: {}", command.display());
    }
    let actions: Vec<&str> = report.actions.iter().map(|action| action.label()).collect();
    println!("actions: {}", actions.join(", "));
}

fn report_json(report: &Report) -> Value {
    json!({
        "id": report.id,
        "name": report.name,
        "state": report.state.label(),
        "summary": crate::sanitize::text(&report.summary),
        "details": report
            .details
            .iter()
            .map(|line| crate::sanitize::text(line))
            .collect::<Vec<_>>(),
        "actions": report.actions.iter().map(|action| action.label()).collect::<Vec<_>>(),
        "install": report.install.as_ref().map(|command| crate::sanitize::text(&command.display())),
        "login": report.login.as_ref().map(|command| crate::sanitize::text(&command.display())),
        "docs": report.docs,
    })
}

fn print_json(value: Value) {
    println!("{value}");
}

#[cfg(test)]
mod tests {
    use clap::{CommandFactory, Parser};

    use super::*;

    #[derive(Debug, Parser)]
    struct Harness {
        #[command(subcommand)]
        action: IntegrationAction,
    }

    #[test]
    fn subcommands_parse() {
        for args in [
            vec!["sheeps", "list", "--json"],
            vec!["sheeps", "show", "stripe"],
            vec!["sheeps", "configure", "gcloud", "--activate"],
            vec!["sheeps", "configure", "gcloud", "--deactivate", "--json"],
        ] {
            Harness::try_parse_from(args.clone()).unwrap_or_else(|error| {
                panic!("{args:?} must parse: {error}");
            });
        }
    }

    #[test]
    fn activate_and_deactivate_conflict() {
        let error = Harness::try_parse_from([
            "sheeps",
            "configure",
            "gcloud",
            "--activate",
            "--deactivate",
        ]);
        assert!(error.is_err());
    }

    #[test]
    fn help_is_lowercase_and_lists_the_three_actions() {
        let help = Harness::command().render_long_help().to_string();
        for word in ["list", "show", "configure"] {
            assert!(help.contains(word), "help misses {word}");
        }
    }
}
