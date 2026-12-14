use std::io::IsTerminal;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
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

/// Embeddable background handle for the accounts coordinator (TUI & `sheeps serve` startup).
pub struct CoordinatorHandle {
    stop_flag: Arc<AtomicBool>,
    stop_tx: Option<Sender<()>>,
    join_handle: Option<JoinHandle<()>>,
}

impl CoordinatorHandle {
    /// Starts the background coordinator loop with the default [`AppContext`].
    pub fn start(interval_ms: u64) -> Result<Self, AccountCliError> {
        Self::start_with_context(AppContext::default(), interval_ms)
    }

    /// Starts the background coordinator loop with an explicit [`AppContext`].
    pub fn start_with_context(
        context: AppContext,
        interval_ms: u64,
    ) -> Result<Self, AccountCliError> {
        if interval_ms == 0 {
            return Err(AccountCliError::new(2, "interval_ms must be positive"));
        }
        let stop_flag = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop_flag);
        let (stop_tx, stop_rx) = mpsc::channel::<()>();
        let join_handle = thread::Builder::new()
            .name("sheeps-accounts-coordinator".to_string())
            .spawn(move || {
                while !worker_stop.load(Ordering::Acquire) {
                    let _ = coordinator_tick_with_context(&context);
                    if worker_stop.load(Ordering::Acquire) {
                        break;
                    }
                    match stop_rx.recv_timeout(Duration::from_millis(interval_ms)) {
                        Ok(()) | Err(RecvTimeoutError::Disconnected) => break,
                        Err(RecvTimeoutError::Timeout) => {}
                    }
                }
            })
            .map_err(|err| {
                AccountCliError::new(3, format!("failed to spawn accounts coordinator: {err}"))
            })?;
        Ok(Self {
            stop_flag,
            stop_tx: Some(stop_tx),
            join_handle: Some(join_handle),
        })
    }

    /// Returns `true` if the background coordinator has not been stopped.
    #[allow(dead_code)]
    pub fn is_running(&self) -> bool {
        !self.stop_flag.load(Ordering::Relaxed)
    }

    /// Signals the background coordinator to stop and waits for it to exit.
    pub fn stop(mut self) {
        self.shutdown();
    }

    /// Signals the background coordinator to stop and joins its thread if still running.
    pub fn shutdown(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(());
        }
        if let Some(handle) = self.join_handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for CoordinatorHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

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
    coordinator_tick_with_context(&AppContext::default())
}

/// Runs a single coordinator tick against the provided [`AppContext`].
pub fn coordinator_tick_with_context(context: &AppContext) -> Result<usize, AccountCliError> {
    let config_auto_continue =
        config_store::auto_continue_enabled(config_store::config_file().as_deref())
            .map_err(|error| AccountCliError::new(3, error))?;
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
