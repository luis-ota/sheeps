use std::io::IsTerminal;

use serde_json::json;
use sheeps_core::accounts::{AccountTransition, WaitState};
use sheeps_store::{AccountRecord, ChangeWaitState};

use crate::service::AppContext;

use super::AccountCliError;
use super::render::{emit, render_ticket};
use super::runtime::{actor, now_ms};

pub(super) fn change_account_state(
    account_id: &str,
    transition: AccountTransition,
) -> Result<AccountRecord, AccountCliError> {
    let context = AppContext::default();
    let current = context.open_store()?.account(account_id)?;
    context
        .open_store()?
        .set_account_state(sheeps_store::SetAccountState {
            account_id: account_id.to_owned(),
            expected_generation: current.generation,
            transition,
            actor: actor(),
            updated_at_ms: now_ms(),
        })
        .map_err(AccountCliError::from)
}

pub(super) fn change_wait_state(
    ticket_id: &str,
    state: WaitState,
    json: bool,
) -> Result<(), AccountCliError> {
    let context = AppContext::default();
    let current = context.open_store()?.wait_ticket(ticket_id)?;
    let ticket = context.open_store()?.change_wait_state(ChangeWaitState {
        ticket_id: ticket_id.to_owned(),
        expected_generation: current.generation,
        state,
        actor: actor(),
        now_ms: now_ms(),
    })?;
    emit(
        json || !std::io::stdout().is_terminal(),
        || json!({"ticket": ticket}),
        || render_ticket(&ticket),
    )
}
