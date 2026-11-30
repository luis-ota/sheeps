use std::io::IsTerminal;
use std::time::Duration;

use serde_json::json;
use sheeps_core::accounts::{WaitState, should_auto_continue};
use sheeps_store::{AdmitOutcome, AdmitRoute, ClaimTicketProbes, RescheduleWaitAfterProbeFailure};

use crate::config_store;
use crate::service::AppContext;

use super::AccountCliError;
use super::probe::probe_account;
use super::render::emit;
use super::runtime::{CoordinatorLock, actor, engine_root, now_ms};

pub(super) fn run_coordinator(
    once: bool,
    interval_ms: u64,
    json: bool,
) -> Result<(), AccountCliError> {
    if interval_ms == 0 {
        return Err(AccountCliError::new(2, "interval_ms must be positive"));
    }
    let _coordinator_lock = CoordinatorLock::acquire(&engine_root(&AppContext::default()))?;
    loop {
        let processed = coordinator_tick()?;
        if once {
            emit(
                json || !std::io::stdout().is_terminal(),
                || json!({"processed": processed}),
                || println!("coordinator tick processed {processed} wait ticket(s)"),
            )?;
            break;
        }
        std::thread::sleep(Duration::from_millis(interval_ms));
    }
    Ok(())
}

fn coordinator_tick() -> Result<usize, AccountCliError> {
    let config_auto_continue =
        config_store::auto_continue_enabled(config_store::config_file().as_deref())
            .map_err(|error| AccountCliError::new(3, error))?;
    let context = AppContext::default();
    let due = context.open_store()?.due_wait_tickets(now_ms(), 16)?;
    let mut processed = 0;
    for ticket in due {
        let claims = context
            .open_store()?
            .claim_ticket_probes(ClaimTicketProbes {
                ticket_id: ticket.ticket_id.clone(),
                expected_generation: ticket.generation,
                owner: actor(),
                now_ms: now_ms(),
                lease_ttl_ms: 120_000,
            })?;
        let mut probe_failed = false;
        for claim in &claims {
            let probe_result = probe_account(&claim.account_id, claim);
            let release = context
                .open_store()
                .and_then(|mut store| store.release_probe(claim, now_ms()));
            if let Err(error) = probe_result {
                let _ = release;
                let _ = context.open_store().and_then(|mut store| {
                    store.reschedule_wait_after_probe_failure(RescheduleWaitAfterProbeFailure {
                        ticket_id: ticket.ticket_id.clone(),
                        expected_generation: ticket.generation,
                        error_code: format!("account_probe_exit_{}", error.code),
                        now_ms: now_ms(),
                    })
                });
                probe_failed = true;
                continue;
            }
            release?;
        }
        if probe_failed {
            continue;
        }
        let current = context.open_store()?.wait_ticket(&ticket.ticket_id)?;
        if current.state != WaitState::Waiting {
            continue;
        }
        if !should_auto_continue(config_auto_continue, current.auto_continue_once) {
            continue;
        }
        let outcome = context.open_store()?.admit_route(AdmitRoute {
            request: current.request.clone(),
            owner: current.owner.clone(),
            reserved_tokens: current.reserved_tokens,
            reserved_spend_micros: current.reserved_spend_micros,
            lease_ttl_ms: current.lease_ttl_ms,
            now_ms: now_ms(),
        })?;
        if matches!(outcome, AdmitOutcome::Selected { .. }) {
            processed += 1;
        }
    }
    Ok(processed)
}
