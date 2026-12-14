//! Capataz governance and workspace CLI (`sheeps capataz`).

use std::io::IsTerminal;
use std::path::PathBuf;

use clap::{Args, Subcommand};
use serde_json::json;
use sheeps_core::ContentHash;
use sheeps_core::models::ModelPlan;
use sheeps_core::policy::CliRoutingConfig;
use sheeps_store::{CapatazPhase, WorkspaceRecord};

use crate::config_store;
use crate::service::AppContext;

#[derive(Debug, Args)]
#[command(about = "manage Capataz workspaces, steward grants, and brain model routing")]
pub struct CapatazCommand {
    #[command(subcommand)]
    pub action: CapatazAction,
}

#[derive(Debug, Subcommand)]
pub enum CapatazAction {
    /// rename the primary Capataz workspace or brain CLI label
    Rename {
        /// new Capataz workspace name (or workspace id with --id)
        name: String,
        /// workspace id to update in store (when omitted, updates [brain] in config.toml)
        #[arg(long)]
        id: Option<String>,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// inspect or configure complexity-tier models in [brain]
    Models {
        /// simple tier model id
        #[arg(long)]
        simple: Option<String>,
        /// medium tier model id
        #[arg(long)]
        medium: Option<String>,
        /// complex tier model id
        #[arg(long)]
        complex: Option<String>,
        /// fallback CLI id
        #[arg(long)]
        fallback_cli: Option<String>,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// create a Capataz workspace with an F0-F3 governance phase
    Create {
        /// workspace id
        #[arg(long)]
        id: String,
        /// human-readable workspace name
        #[arg(long)]
        name: String,
        /// workspace root directory
        #[arg(long)]
        root: PathBuf,
        /// governance phase (f0, f1, f2, f3)
        #[arg(long, default_value = "f1")]
        phase: String,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// list steward bindings and cross-workspace sheep shares for a workspace
    Grants {
        /// workspace id
        #[arg(long, default_value = "default")]
        workspace: String,
        /// filter by steward id
        #[arg(long)]
        steward: Option<String>,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

pub fn run(command: CapatazCommand) -> Result<(), String> {
    let ctx = AppContext::default();
    match command.action {
        CapatazAction::Rename { name, id, json } => {
            if let Some(ws_id) = id {
                let mut store = ctx.open_store().map_err(|e| e.to_string())?;
                let existing = store.get_workspace(&ws_id).map_err(|e| e.to_string())?;
                let mut updated = existing.clone();
                updated.name = name.clone();
                updated.updated_at_ms = now_ms();
                store
                    .connection_mut()
                    .execute(
                        "UPDATE capataz_workspaces SET name = ?2, updated_at_ms = ?3 WHERE id = ?1",
                        rusqlite::params![ws_id, name, updated.updated_at_ms],
                    )
                    .map_err(|e| e.to_string())?;
                if json || !std::io::stdout().is_terminal() {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&updated).map_err(|e| e.to_string())?
                    );
                } else {
                    println!("renamed workspace {} -> {}", updated.id, updated.name);
                }
            } else {
                let cfg_path = config_store::config_file();
                let updated = config_store::update(cfg_path.as_deref(), |cfg| {
                    cfg.brain.cli = Some(name.clone());
                    Ok(())
                })?;
                if json || !std::io::stdout().is_terminal() {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&updated.brain).map_err(|e| e.to_string())?
                    );
                } else {
                    println!("renamed brain cli -> {:?}", updated.brain.cli);
                }
            }
            Ok(())
        }
        CapatazAction::Models {
            simple,
            medium,
            complex,
            fallback_cli,
            json,
        } => {
            let cfg_path = config_store::config_file();
            let has_updates =
                simple.is_some() || medium.is_some() || complex.is_some() || fallback_cli.is_some();
            let cfg = if has_updates {
                config_store::update(cfg_path.as_deref(), |cfg| {
                    if let Some(s) = simple {
                        cfg.brain.simple_model = Some(s);
                    }
                    if let Some(m) = medium {
                        cfg.brain.medium_model = Some(m);
                    }
                    if let Some(c) = complex {
                        cfg.brain.complex_model = Some(c);
                    }
                    if let Some(f) = fallback_cli {
                        cfg.brain.fallback_cli = Some(f);
                    }
                    Ok(())
                })?
            } else {
                ctx.config
            };
            let routing_preview = CliRoutingConfig {
                primary_cli: cfg.brain.cli.clone().unwrap_or_else(|| "codex".to_owned()),
                models: ModelPlan {
                    simple: cfg.brain.simple_model.clone(),
                    medium: cfg.brain.medium_model.clone(),
                    complex: cfg.brain.complex_model.clone(),
                },
                fallback_cli: cfg.brain.fallback_cli.clone(),
                fallback_models: None,
                config_version: 1,
                detection_snapshot_hash: ContentHash::compute_bytes(b"preview"),
            };
            if json || !std::io::stdout().is_terminal() {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "brain": cfg.brain,
                        "routing": {
                            "primary_cli": routing_preview.primary_cli,
                            "fallback_cli": routing_preview.fallback_cli,
                            "simple_model": routing_preview.models.simple,
                            "medium_model": routing_preview.models.medium,
                            "complex_model": routing_preview.models.complex,
                        }
                    }))
                    .map_err(|e| e.to_string())?
                );
            } else {
                println!(
                    "capataz models: cli={:?} simple={:?} medium={:?} complex={:?} fallback_cli={:?}",
                    cfg.brain.cli,
                    cfg.brain.simple_model,
                    cfg.brain.medium_model,
                    cfg.brain.complex_model,
                    cfg.brain.fallback_cli
                );
            }
            Ok(())
        }
        CapatazAction::Create {
            id,
            name,
            root,
            phase,
            json,
        } => {
            let phase = CapatazPhase::from_word(&phase)
                .ok_or_else(|| format!("invalid phase '{phase}'; expected f0|f1|f2|f3"))?;
            let now = now_ms();
            let mut store = ctx.open_store().map_err(|e| e.to_string())?;
            let record = store
                .create_workspace(WorkspaceRecord {
                    id,
                    name,
                    root_path: root.display().to_string(),
                    phase,
                    metadata: json!({}),
                    created_at_ms: now,
                    updated_at_ms: now,
                    archived_at_ms: None,
                })
                .map_err(|e| e.to_string())?;
            if json || !std::io::stdout().is_terminal() {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&record).map_err(|e| e.to_string())?
                );
            } else {
                println!(
                    "created workspace {} ({}) phase={}",
                    record.id,
                    record.name,
                    record.phase.word()
                );
            }
            Ok(())
        }
        CapatazAction::Grants {
            workspace,
            steward,
            json,
        } => {
            let store = ctx.open_store().map_err(|e| e.to_string())?;
            let mut bindings = store
                .list_steward_bindings(&workspace)
                .map_err(|e| e.to_string())?;
            bindings.retain(|b| {
                b.active
                    && steward
                        .as_deref()
                        .is_none_or(|steward_id| b.steward_id == steward_id)
            });
            let mut shares = store
                .list_sheep_shares_for_target(&workspace, None)
                .map_err(|e| e.to_string())?;
            shares.retain(|s| s.revoked_at_ms.is_none());
            if json || !std::io::stdout().is_terminal() {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "workspace": workspace,
                        "steward_bindings": bindings,
                        "sheep_shares": shares,
                    }))
                    .map_err(|e| e.to_string())?
                );
            } else {
                println!(
                    "capataz grants for {}: {} steward binding(s), {} sheep share(s)",
                    workspace,
                    bindings.len(),
                    shares.len()
                );
            }
            Ok(())
        }
    }
}
