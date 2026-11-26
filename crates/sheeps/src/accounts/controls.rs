use std::io::IsTerminal;

use serde_json::json;
use sheeps_core::accounts::{AccountTransition, LeaseReconciliationAction, WaitState};
use sheeps_store::{
    AccountLeaseRecord, AccountRecord, ChangeWaitState, HeartbeatAccountLease,
    ReconcileAccountLease,
};

use crate::service::AppContext;

use super::AccountCliError;
use super::render::{emit, render_lease, render_ticket};
use super::runtime::{actor, now_ms, resolve_owner};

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

pub(super) fn inspect_lease(lease_id: &str, json: bool) -> Result<(), AccountCliError> {
    let context = AppContext::default();
    let lease = context.open_store()?.account_lease(lease_id, now_ms())?;
    emit_lease(&lease, json)
}

/// Extends a live lease for its fenced owner only. An expired lease stays
/// expired and must be reconciled explicitly before capacity is reused.
pub(super) fn heartbeat_lease(
    lease_id: &str,
    fencing_token: u64,
    lease_ttl_secs: i64,
    owner: Option<String>,
    json: bool,
) -> Result<(), AccountCliError> {
    // Resolve the authenticated owner before any store is opened.
    let owner = resolve_owner(owner)?;
    let context = AppContext::default();
    let lease = context
        .open_store()?
        .heartbeat_account_lease(HeartbeatAccountLease {
            lease_id: lease_id.to_owned(),
            owner,
            expected_fencing_token: fencing_token,
            lease_ttl_ms: lease_ttl_secs.saturating_mul(1_000),
            now_ms: now_ms(),
        })?;
    emit_lease(&lease, json)
}

pub(super) fn reconcile_lease(
    lease_id: &str,
    fencing_token: u64,
    action: LeaseReconciliationAction,
    reason: String,
    owner: Option<String>,
    json: bool,
) -> Result<(), AccountCliError> {
    // Resolve the authenticated owner before any store is opened.
    let owner = resolve_owner(owner)?;
    let context = AppContext::default();
    let lease = context
        .open_store()?
        .reconcile_account_lease(ReconcileAccountLease {
            lease_id: lease_id.to_owned(),
            owner,
            expected_fencing_token: fencing_token,
            action,
            reason,
            now_ms: now_ms(),
        })?;
    emit_lease(&lease, json)
}

fn emit_lease(lease: &AccountLeaseRecord, json: bool) -> Result<(), AccountCliError> {
    emit(
        json || !std::io::stdout().is_terminal(),
        || json!({"lease": lease}),
        || render_lease(lease),
    )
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
