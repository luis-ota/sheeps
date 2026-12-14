//! Configuration (`sheeps config`) and chat grant (`sheeps grants`) CLI commands.

use std::io::IsTerminal;
use std::path::PathBuf;

use clap::{Args, Subcommand};
use serde_json::json;
use sheeps_core::chat::{GrantId, SessionId, flock_id_for_path};
use sheeps_core::config::SheepsConfig;
use sheeps_core::time::Timestamp;

use crate::config_store;
use crate::service::AppContext;

#[derive(Debug, Args)]
#[command(about = "validate, inspect layered origins, and print JSON Schema for config")]
pub struct ConfigCommand {
    #[command(subcommand)]
    pub action: ConfigAction,
}

#[derive(Debug, Subcommand)]
pub enum ConfigAction {
    /// validate the resolved 5-layer configuration without side effects
    Validate {
        /// project directory containing optional sheeps.toml
        #[arg(long)]
        project: Option<PathBuf>,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// show the resolved configuration and optionally each key's origin layer
    Show {
        /// include origin layer (cli, env, project, global, default) per key
        #[arg(long)]
        origin: bool,
        /// project directory containing optional sheeps.toml
        #[arg(long)]
        project: Option<PathBuf>,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// print the JSON Schema for SheepsConfig
    Schema,
}

#[derive(Debug, Args)]
#[command(about = "list and revoke active chat action grants")]
pub struct GrantsCommand {
    #[command(subcommand)]
    pub action: GrantsAction,
}

#[derive(Debug, Subcommand)]
pub enum GrantsAction {
    /// list active (unrevoked, unexpired, unused) grants for a flock
    List {
        /// flock id (defaults to hash of current working directory)
        #[arg(long)]
        flock: Option<String>,
        /// optional session id (`sess_<ULID>`)
        #[arg(long)]
        session: Option<String>,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// revoke a grant by id
    Revoke {
        /// grant id (`grant_<ULID>`)
        grant_id: String,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
}

fn now_ts() -> Timestamp {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0);
    Timestamp::from_millis(ms)
}

pub fn run_config(command: ConfigCommand) -> Result<(), String> {
    let global_path = config_store::config_file();
    let cwd = std::env::current_dir().ok();
    match command.action {
        ConfigAction::Validate { project, json } => {
            let project_dir = project.or(cwd);
            let resolved = config_store::load_resolved(
                global_path.as_deref(),
                project_dir.as_deref(),
                vec![],
            )?;
            match resolved.config.validate() {
                Ok(()) => {
                    if json || !std::io::stdout().is_terminal() {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&json!({ "valid": true, "errors": [] }))
                                .map_err(|e| e.to_string())?
                        );
                    } else {
                        println!("config valid.");
                    }
                    Ok(())
                }
                Err(errors) => {
                    if json || !std::io::stdout().is_terminal() {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&json!({
                                "valid": false,
                                "errors": errors,
                            }))
                            .map_err(|e| e.to_string())?
                        );
                    } else {
                        for err in &errors {
                            eprintln!("config error: {err}");
                        }
                    }
                    Err(format!("configuration invalid ({} error(s))", errors.len()))
                }
            }
        }
        ConfigAction::Show {
            origin,
            project,
            json,
        } => {
            let project_dir = project.or(cwd);
            let resolved = config_store::load_resolved(
                global_path.as_deref(),
                project_dir.as_deref(),
                vec![],
            )?;
            if json || !std::io::stdout().is_terminal() {
                let payload = if origin {
                    json!({
                        "config": resolved.config,
                        "origins": resolved.origins,
                    })
                } else {
                    json!({ "config": resolved.config })
                };
                println!(
                    "{}",
                    serde_json::to_string_pretty(&payload).map_err(|e| e.to_string())?
                );
            } else {
                let toml_text =
                    toml::to_string_pretty(&resolved.config).map_err(|e| e.to_string())?;
                println!("{toml_text}");
                if origin {
                    println!("# origins:");
                    for (key, orig) in &resolved.origins {
                        println!("#   {key} = {orig:?}");
                    }
                }
            }
            Ok(())
        }
        ConfigAction::Schema => {
            let schema = SheepsConfig::json_schema();
            println!(
                "{}",
                serde_json::to_string_pretty(&schema).map_err(|e| e.to_string())?
            );
            Ok(())
        }
    }
}

pub fn run_grants(command: GrantsCommand) -> Result<(), String> {
    let ctx = AppContext::default();
    match command.action {
        GrantsAction::List {
            flock,
            session,
            json,
        } => {
            let flock_id = match flock {
                Some(f) => f,
                None => {
                    let cwd =
                        std::env::current_dir().map_err(|e| format!("working directory: {e}"))?;
                    flock_id_for_path(&cwd).map_err(|e| e.to_string())?
                }
            };
            let session_id = match session {
                Some(s) => Some(SessionId::parse(&s).map_err(|e| e.to_string())?),
                None => None,
            };
            let grants = if ctx.state_path.exists() {
                let mut store = ctx.open_store().map_err(|e| e.to_string())?;
                store
                    .active_grants(&flock_id, session_id, now_ts())
                    .map_err(|e| e.to_string())?
            } else {
                Vec::new()
            };
            if json || !std::io::stdout().is_terminal() {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "flock_id": flock_id,
                        "grants": grants,
                    }))
                    .map_err(|e| e.to_string())?
                );
            } else if grants.is_empty() {
                println!("no active grants for flock {flock_id}.");
            } else {
                for g in grants {
                    println!(
                        "{}  scope={:?}  command={}  expires={}",
                        g.id, g.scope, g.command_hash, g.expires_at
                    );
                }
            }
            Ok(())
        }
        GrantsAction::Revoke { grant_id, json } => {
            let id = GrantId::parse(&grant_id).map_err(|e| e.to_string())?;
            let mut store = ctx.open_store().map_err(|e| e.to_string())?;
            let revoked = store
                .revoke_grant(id, "human:cli", now_ts())
                .map_err(|e| e.to_string())?;
            if json || !std::io::stdout().is_terminal() {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&revoked).map_err(|e| e.to_string())?
                );
            } else {
                println!("revoked grant {}", revoked.id);
            }
            Ok(())
        }
    }
}
