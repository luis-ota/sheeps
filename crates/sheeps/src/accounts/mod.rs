//! Account registry, Codex enrollment, quota probing, and capacity coordination.

mod cli;
mod codex;
mod controls;
mod coordinator;
mod enrollment;
mod error;
mod fallback;
mod identity;
mod probe;
mod render;
mod runs;
mod runtime;

pub use cli::{AccountAction, AccountsCommand, PoolAction, PoolsCommand, WaitAction};
pub(crate) use codex::{PinnedExecutable, pin_executable_resolved};
pub use coordinator::{CoordinatorHandle, coordinator_tick_with_context};
pub use error::AccountCliError;
pub use fallback::{
    M5RouteResult, PortableResumeContext, ResumePlan, map_tier_from_brain_config,
    prepare_cross_account_resume, route_with_fallback_on_exhaustion,
};
pub use runs::{cancel_run, inspect_run, pause_run, resume_run};

use std::io::IsTerminal;
use std::time::Duration;

use serde_json::json;
use sheeps_core::accounts::{
    AccountState, AccountTransition, AutoContinueChoice, ENGINE_CODEX, PROVIDER_OPENAI,
    RouteRequest, WaitState,
};
use sheeps_store::{AdmitRoute, ReleaseAccountLease};

use crate::service::AppContext;

use self::controls::{
    change_account_state, change_wait_state, heartbeat_lease, inspect_lease, reconcile_lease,
    set_wait_auto_continue,
};
use self::coordinator::run_coordinator;
use self::enrollment::{AddAccountOptions, add_account, login_account};
use self::probe::check_account_with_own_probe;
use self::render::{
    emit, render_account, render_account_list, render_admission, render_pool, render_ticket,
};
use self::runtime::{
    actor, canonical_workspace, now_ms, open_reader_if_present, resolve_default_pool, resolve_owner,
};

pub fn run(command: AccountsCommand) -> Result<(), AccountCliError> {
    match command.action {
        AccountAction::Add {
            engine,
            provider,
            label,
            workspace,
            priority,
            device_code,
            login_timeout_secs,
            json,
        } => add_account(AddAccountOptions {
            engine,
            provider,
            label,
            workspace,
            priority,
            device_code,
            login_timeout_secs,
            json,
        }),
        AccountAction::List {
            engine,
            provider,
            include_removed,
            json,
        } => {
            let accounts = match open_reader_if_present()? {
                Some(reader) => {
                    reader.list_accounts(engine.as_deref(), provider.as_deref(), include_removed)?
                }
                None => Vec::new(),
            };
            emit(
                json || !std::io::stdout().is_terminal(),
                || json!({"accounts": accounts}),
                || render_account_list(&accounts),
            )
        }
        AccountAction::Inspect { account_id, json } => {
            let account = open_reader_if_present()?
                .ok_or_else(|| AccountCliError::new(3, "account store is not initialized"))?
                .account(&account_id)?;
            emit(
                json || !std::io::stdout().is_terminal(),
                || json!({"account": account}),
                || render_account(&account),
            )
        }
        AccountAction::Login {
            account_id,
            device_code,
            login_timeout_secs,
            json,
        } => {
            let account = login_account(
                &account_id,
                if device_code {
                    codex::LoginType::DeviceCode
                } else {
                    codex::LoginType::Browser
                },
                Duration::from_secs(login_timeout_secs),
            )?;
            emit(
                json || !std::io::stdout().is_terminal(),
                || json!({"account": account}),
                || render_account(&account),
            )
        }
        AccountAction::Check {
            account_id,
            all,
            json,
        } => {
            if all == account_id.is_some() {
                return Err(AccountCliError::new(
                    2,
                    "choose exactly one of account_id or --all",
                ));
            }
            let ids = if let Some(account_id) = account_id {
                vec![account_id]
            } else {
                open_reader_if_present()?
                    .ok_or_else(|| AccountCliError::new(3, "account store is not initialized"))?
                    .list_accounts(Some(ENGINE_CODEX), Some(PROVIDER_OPENAI), false)?
                    .into_iter()
                    .filter(|account| {
                        matches!(account.state, AccountState::Ready | AccountState::NeedsAuth)
                    })
                    .map(|account| account.account_id)
                    .collect()
            };
            let mut accounts = Vec::with_capacity(ids.len());
            for account_id in ids {
                accounts.push(check_account_with_own_probe(&account_id)?);
            }
            emit(
                json || !std::io::stdout().is_terminal(),
                || json!({"accounts": accounts}),
                || render_account_list(&accounts),
            )
        }
        AccountAction::Disable { account_id, json } => {
            let account = change_account_state(&account_id, AccountTransition::Disabled)?;
            emit(
                json || !std::io::stdout().is_terminal(),
                || json!({"account": account}),
                || render_account(&account),
            )
        }
        AccountAction::Enable { account_id, json } => {
            let account = change_account_state(&account_id, AccountTransition::Enabled)?;
            emit(
                json || !std::io::stdout().is_terminal(),
                || json!({"account": account}),
                || render_account(&account),
            )
        }
        AccountAction::Remove { account_id, json } => {
            let context = AppContext::default();
            let current = context.open_store()?.account(&account_id)?;
            let account = context.open_store()?.remove_account(
                &account_id,
                current.generation,
                &actor(),
                now_ms(),
            )?;
            emit(
                json || !std::io::stdout().is_terminal(),
                || json!({"account": account, "upstream_revoked": false}),
                || {
                    println!(
                        "removed local account {} · upstream credentials were not revoked",
                        crate::sanitize::text(&account.account_id)
                    );
                },
            )
        }
        AccountAction::Audit {
            account_id,
            pool_id,
            limit,
            json,
        } => {
            let events = open_reader_if_present()?
                .ok_or_else(|| AccountCliError::new(3, "account store is not initialized"))?
                .routing_audit(account_id.as_deref(), pool_id.as_deref(), limit)?;
            emit(
                json || !std::io::stdout().is_terminal(),
                || json!({"events": events}),
                || {
                    for event in &events {
                        println!(
                            "{} {} {}",
                            event.occurred_at_ms,
                            crate::sanitize::text(&event.kind),
                            event.account_id.as_deref().unwrap_or("-")
                        );
                    }
                },
            )
        }
        AccountAction::Route {
            run_id,
            pool_id,
            model,
            model_family,
            tier,
            workspace,
            preferred_account_id,
            required_account_id,
            current_account_id,
            continuity,
            owner,
            reserved_tokens,
            reserved_spend_micros,
            lease_ttl_secs,
            json,
        } => {
            // Resolve the authenticated owner before any store is opened.
            let owner = resolve_owner(owner)?;
            let context = AppContext::default();
            let pool_id = match pool_id {
                Some(pool_id) => pool_id,
                None => resolve_default_pool()?,
            };
            let workspace = canonical_workspace(workspace)?;
            let outcome = context.open_store()?.admit_route(AdmitRoute {
                request: RouteRequest {
                    run_id,
                    attempt_id: None,
                    pool_id,
                    model,
                    model_family,
                    tier,
                    workspace,
                    preferred_account_id,
                    required_account_id,
                    current_account_id,
                    continuity_mode: continuity.as_domain(),
                },
                owner,
                reserved_tokens,
                reserved_spend_micros,
                lease_ttl_ms: lease_ttl_secs.saturating_mul(1_000),
                now_ms: now_ms(),
            })?;
            emit(
                json || !std::io::stdout().is_terminal(),
                || json!({"admission": outcome}),
                || render_admission(&outcome),
            )
        }
        AccountAction::Release {
            lease_id,
            fencing_token,
            owner,
            json,
        } => {
            // Resolve the authenticated owner before any store is opened.
            let owner = resolve_owner(owner)?;
            let context = AppContext::default();
            context
                .open_store()?
                .release_account_lease(ReleaseAccountLease {
                    lease_id: lease_id.clone(),
                    owner,
                    expected_fencing_token: fencing_token,
                    released_at_ms: now_ms(),
                })?;
            emit(
                json || !std::io::stdout().is_terminal(),
                || json!({"released": true, "lease_id": lease_id}),
                || println!("released lease {}", crate::sanitize::text(&lease_id)),
            )
        }
        AccountAction::Lease { action } => match action {
            cli::LeaseAction::Inspect { lease_id, json } => inspect_lease(&lease_id, json),
            cli::LeaseAction::Heartbeat {
                lease_id,
                fencing_token,
                lease_ttl_secs,
                owner,
                json,
            } => heartbeat_lease(&lease_id, fencing_token, lease_ttl_secs, owner, json),
            cli::LeaseAction::Reconcile {
                lease_id,
                fencing_token,
                action,
                reason,
                owner,
                json,
            } => reconcile_lease(
                &lease_id,
                fencing_token,
                action.as_domain(),
                reason,
                owner,
                json,
            ),
        },
        AccountAction::Wait { action } => match action {
            WaitAction::Inspect { ticket_id, json } => {
                let ticket = open_reader_if_present()?
                    .ok_or_else(|| AccountCliError::new(3, "account store is not initialized"))?
                    .wait_ticket(&ticket_id)?;
                emit(
                    json || !std::io::stdout().is_terminal(),
                    || json!({"ticket": ticket}),
                    || render_ticket(&ticket),
                )
            }
            WaitAction::Pause { ticket_id, json } => {
                change_wait_state(&ticket_id, WaitState::Paused, json)
            }
            WaitAction::Resume { ticket_id, json } => {
                change_wait_state(&ticket_id, WaitState::Waiting, json)
            }
            WaitAction::Cancel { ticket_id, json } => {
                change_wait_state(&ticket_id, WaitState::Cancelled, json)
            }
            WaitAction::AutoContinue {
                ticket_id,
                once,
                always,
                manual,
                json,
            } => {
                let choice = match (once, always, manual) {
                    (true, false, false) => AutoContinueChoice::Once,
                    (false, true, false) => AutoContinueChoice::Always,
                    (false, false, true) => AutoContinueChoice::Manual,
                    _ => {
                        return Err(AccountCliError::new(
                            2,
                            "choose exactly one of --once, --always, or --manual",
                        ));
                    }
                };
                set_wait_auto_continue(&ticket_id, choice, json)
            }
        },
        AccountAction::Coordinator {
            once,
            interval_ms,
            json,
        } => run_coordinator(once, interval_ms, json),
    }
}

pub fn run_pools(command: PoolsCommand) -> Result<(), AccountCliError> {
    let PoolAction::Inspect { pool_id, json } = command.action;
    let reader = open_reader_if_present()?
        .ok_or_else(|| AccountCliError::new(3, "account store is not initialized"))?;
    let pool_id = match pool_id {
        Some(pool_id) => pool_id,
        None => resolve_default_pool()?,
    };
    let inspection = reader.inspect_pool(&pool_id)?;
    emit(
        json || !std::io::stdout().is_terminal(),
        || json!({"pool": inspection}),
        || render_pool(&inspection),
    )
}
