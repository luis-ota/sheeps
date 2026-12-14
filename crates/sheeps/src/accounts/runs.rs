//! Run/wait-ticket lifecycle helpers (`inspect`, `pause`, `resume`, `cancel`) for CLI wiring.

use sheeps_core::accounts::WaitState;
use sheeps_store::{ChangeWaitState, SetWaitAutoContinue, WaitTicketRecord};

use crate::service::AppContext;

use super::AccountCliError;
use super::runtime::{actor, now_ms};

/// Inspects a run's wait ticket by `ticket_id`.
pub fn inspect_run(
    context: &AppContext,
    ticket_id: &str,
) -> Result<WaitTicketRecord, AccountCliError> {
    context
        .open_store()?
        .wait_ticket(ticket_id)
        .map_err(AccountCliError::from)
}

/// Pauses a waiting run's wait ticket.
pub fn pause_run(
    context: &AppContext,
    ticket_id: &str,
) -> Result<WaitTicketRecord, AccountCliError> {
    change_run_state(context, ticket_id, WaitState::Paused)
}

/// Resumes a paused run's wait ticket, optionally enabling `auto_continue_once`.
pub fn resume_run(
    context: &AppContext,
    ticket_id: &str,
    auto_continue_once: bool,
) -> Result<WaitTicketRecord, AccountCliError> {
    let ticket = change_run_state(context, ticket_id, WaitState::Waiting)?;
    if auto_continue_once {
        let mut store = context.open_store()?;
        return store
            .set_wait_auto_continue(SetWaitAutoContinue {
                ticket_id: ticket_id.to_owned(),
                expected_generation: ticket.generation,
                auto_continue_once: true,
                actor: actor(),
                now_ms: now_ms(),
            })
            .map_err(AccountCliError::from);
    }
    Ok(ticket)
}

/// Cancels a run's wait ticket.
pub fn cancel_run(
    context: &AppContext,
    ticket_id: &str,
) -> Result<WaitTicketRecord, AccountCliError> {
    change_run_state(context, ticket_id, WaitState::Cancelled)
}

fn change_run_state(
    context: &AppContext,
    ticket_id: &str,
    target: WaitState,
) -> Result<WaitTicketRecord, AccountCliError> {
    let mut store = context.open_store()?;
    let current = store.wait_ticket(ticket_id)?;
    store
        .change_wait_state(ChangeWaitState {
            ticket_id: ticket_id.to_owned(),
            expected_generation: current.generation,
            state: target,
            actor: actor(),
            now_ms: now_ms(),
        })
        .map_err(AccountCliError::from)
}
