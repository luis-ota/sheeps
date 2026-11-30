use serde_json::Value;
use sheeps_store::{AccountLeaseRecord, AccountRecord, AdmitOutcome, WaitTicketRecord};

use super::AccountCliError;
use super::codex;

pub(super) fn render_login_prompt(prompt: &codex::LoginPrompt) {
    if let Some(url) = &prompt.auth_url {
        eprintln!(
            "open this url to finish codex login: {}",
            crate::sanitize::text(url)
        );
    }
    if let Some(url) = &prompt.verification_url {
        eprintln!("verification url: {}", crate::sanitize::text(url));
    }
    if let Some(code) = &prompt.user_code {
        eprintln!("device code: {}", crate::sanitize::text(code));
    }
}

pub(super) fn emit(
    json_output: bool,
    json_render: impl FnOnce() -> Value,
    human_render: impl FnOnce(),
) -> Result<(), AccountCliError> {
    if json_output {
        let value = json_render();
        let text = serde_json::to_string(&value)
            .map_err(|_| AccountCliError::new(3, "could not render json output"))?;
        println!("{text}");
    } else {
        human_render();
    }
    Ok(())
}

pub(super) fn render_account_list(accounts: &[AccountRecord]) {
    if accounts.is_empty() {
        println!("no accounts enrolled");
        return;
    }
    for account in accounts {
        println!(
            "{} · {} · {} · {} · {}/{} active",
            crate::sanitize::text(&account.account_id),
            crate::sanitize::text(&account.label),
            account.state.as_str(),
            account.distinct_subject_status.as_str(),
            account.active_leases,
            account.max_concurrency
        );
    }
}

pub(super) fn render_account(account: &AccountRecord) {
    render_account_list(std::slice::from_ref(account));
    println!("  pool: {}", crate::sanitize::text(&account.pool_id));
    println!("  provider: {}/{}", account.engine, account.provider);
    println!("  generation: {}", account.generation);
    if let Some(binding) = &account.binding {
        println!(
            "  codex version: {}",
            crate::sanitize::text(&binding.cli_version)
        );
        println!(
            "  credential reference: {}",
            crate::sanitize::text(&binding.credential_ref)
        );
        println!("  credential storage: codex-managed private file");
        println!("  continuity: {}", binding.continuity_mode.as_str());
        println!("  models: {}", binding.models.join(", "));
    }
    for window in &account.quota_windows {
        println!(
            "  quota {} {} · {} · reset {}",
            crate::sanitize::text(&window.limit_id),
            crate::sanitize::text(&window.dimension),
            if window.blocking {
                "blocking"
            } else {
                "available"
            },
            window
                .reset_at_ms
                .map(|value| value.to_string())
                .unwrap_or_else(|| "unknown".to_owned())
        );
    }
}

pub(super) fn render_admission(outcome: &AdmitOutcome) {
    match outcome {
        AdmitOutcome::Selected {
            route_id,
            account_id,
            lease_id,
            fencing_token,
            ..
        } => println!(
            "selected {} · route {} · lease {} · fencing {}",
            crate::sanitize::text(account_id),
            crate::sanitize::text(route_id),
            crate::sanitize::text(lease_id),
            fencing_token
        ),
        AdmitOutcome::Waiting {
            ticket_id,
            reason,
            wake_at_ms,
            ticket_state,
            ..
        } => println!(
            "{} {} · ticket {} · {}",
            ticket_state.as_str(),
            reason.as_str(),
            crate::sanitize::text(ticket_id),
            wake_at_ms
                .map(|value| format!("next check {value}"))
                .unwrap_or_else(|| "no timed reset".to_owned())
        ),
        AdmitOutcome::Blocked { reason } => {
            println!("blocked · {}", reason.as_str())
        }
    }
}

pub(super) fn render_ticket(ticket: &WaitTicketRecord) {
    println!(
        "{} · {} · {} · generation {}",
        crate::sanitize::text(&ticket.ticket_id),
        ticket.state.as_str(),
        ticket.reason.as_str(),
        ticket.generation
    );
    println!("  run: {}", crate::sanitize::text(&ticket.run_id));
    if let Some(wake_at_ms) = ticket.wake_at_ms {
        println!("  next check: {wake_at_ms}");
    } else {
        println!("  next check: none");
    }
    println!(
        "  auto-continue once: {}",
        if ticket.auto_continue_once {
            "on"
        } else {
            "off"
        }
    );
}

pub(super) fn render_lease(lease: &AccountLeaseRecord) {
    println!(
        "{} · {} · {} · fencing {}",
        crate::sanitize::text(&lease.lease_id),
        lease.status.as_str(),
        crate::sanitize::text(&lease.owner),
        lease.fencing_token
    );
    println!("  account: {}", crate::sanitize::text(&lease.account_id));
    println!("  run: {}", crate::sanitize::text(&lease.run_id));
    println!("  expires: {}", lease.expires_at_ms);
    println!("  reconciliation: {}", lease.reconciliation_state.as_str());
    if let Some(reason) = &lease.reconciliation_reason {
        println!("  reason: {}", crate::sanitize::text(reason));
    }
}

pub(super) fn render_pool(inspection: &sheeps_store::PoolInspection) {
    println!(
        "{} · {}/{} · generation {} · cycle {}",
        crate::sanitize::text(&inspection.pool.pool_id),
        inspection.pool.engine,
        inspection.pool.provider,
        inspection.pool.generation,
        inspection.pool.selection_cycle
    );
    render_account_list(&inspection.accounts);
    if let Some(wait_state) = &inspection.wait_state {
        println!(
            "  pool next check: {}",
            wait_state
                .next_check_at_ms
                .map(|value| value.to_string())
                .unwrap_or_else(|| "none".to_owned())
        );
    }
    for ticket in &inspection.waiting_tickets {
        render_ticket(ticket);
    }
}
