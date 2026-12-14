//! Run wait-ticket lifecycle CLI (`sheeps runs`).

use std::io::IsTerminal;

use clap::{Args, Subcommand};

use crate::accounts::{cancel_run, inspect_run, pause_run, resume_run};
use crate::service::AppContext;

#[derive(Debug, Args)]
#[command(about = "inspect, pause, resume, and cancel coordinated run wait tickets")]
pub struct RunsCommand {
    #[command(subcommand)]
    pub action: RunsAction,
}

#[derive(Debug, Subcommand)]
pub enum RunsAction {
    /// inspect a run wait ticket
    Inspect {
        /// wait ticket id
        ticket_id: String,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// pause a waiting run ticket
    Pause {
        /// wait ticket id
        ticket_id: String,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// resume a paused run ticket
    Resume {
        /// wait ticket id
        ticket_id: String,
        /// enable auto-continue once after resume
        #[arg(long)]
        auto_continue_once: bool,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// cancel a run wait ticket
    Cancel {
        /// wait ticket id
        ticket_id: String,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
}

pub fn run(command: RunsCommand) -> Result<(), String> {
    let ctx = AppContext::default();
    let (ticket, json) = match command.action {
        RunsAction::Inspect { ticket_id, json } => {
            (inspect_run(&ctx, &ticket_id).map_err(|e| e.message)?, json)
        }
        RunsAction::Pause { ticket_id, json } => {
            (pause_run(&ctx, &ticket_id).map_err(|e| e.message)?, json)
        }
        RunsAction::Resume {
            ticket_id,
            auto_continue_once,
            json,
        } => (
            resume_run(&ctx, &ticket_id, auto_continue_once).map_err(|e| e.message)?,
            json,
        ),
        RunsAction::Cancel { ticket_id, json } => {
            (cancel_run(&ctx, &ticket_id).map_err(|e| e.message)?, json)
        }
    };

    if json || !std::io::stdout().is_terminal() {
        println!(
            "{}",
            serde_json::to_string_pretty(&ticket).map_err(|e| e.to_string())?
        );
    } else {
        println!(
            "{}  state={:?}  pool={}  gen={}",
            ticket.ticket_id, ticket.state, ticket.pool_id, ticket.generation
        );
    }
    Ok(())
}
