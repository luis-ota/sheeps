use rusqlite::OptionalExtension;
use serde_json::json;
use sheeps_core::accounts::{
    AccountCandidate, AccountState, AccountView, ContinuityMode, ReservationView, RouteDecision,
    WaitReason, WaitState, quota, routing,
};

use super::{
    continuity_mode, existing_wait_ticket, insert_routing_event, list_pool_accounts, load_pool,
    refresh_pool_wait_state, row_u64, sql_u64,
};
use crate::account_model::{AdmitOutcome, AdmitRoute};
use crate::error::StoreError;
use crate::validation::{json_text, validate_text, validate_timestamp};
use crate::writer::Store;
use ulid::Ulid;

struct ActiveRoute {
    lease_id: String,
    account_id: String,
    fencing_token: u64,
    selection_cycle: u64,
    route_id: String,
    pool_id: String,
    model: String,
    model_family: Option<String>,
    tier: Option<String>,
    workspace: String,
    continuity_mode: ContinuityMode,
    owner: String,
    reserved_tokens: u64,
    reserved_spend_micros: u64,
    expires_at_ms: i64,
}

impl Store {
    /// Selects and reserves an account, or durably enqueues a coordinated wait.
    pub fn admit_route(&mut self, command: AdmitRoute) -> Result<AdmitOutcome, StoreError> {
        validate_text(&command.owner, "owner", 256)?;
        validate_text(&command.request.run_id, "run_id", 512)?;
        validate_text(&command.request.model, "model", 256)?;
        validate_text(&command.request.workspace, "workspace", 4096)?;
        validate_timestamp(command.now_ms, "now_ms")?;
        if command.lease_ttl_ms <= 0 {
            return Err(StoreError::InvalidValue(
                "lease ttl must be positive".to_owned(),
            ));
        }
        let transaction = self.transaction()?;
        let pool = load_pool(&transaction, &command.request.pool_id)?;

        let existing_lease: Option<ActiveRoute> = transaction
            .query_row(
                "SELECT l.lease_id, l.account_id, l.fencing_token, r.selection_cycle,
                    r.route_id, r.pool_id, r.model, r.model_family, r.tier, r.workspace,
                    r.continuity_mode, l.owner, l.reserved_tokens, l.reserved_spend_micros,
                    l.expires_at_ms
                 FROM account_lease l JOIN route_selection r ON r.lease_id = l.lease_id
                 WHERE l.run_id = ?1 AND l.released_at_ms IS NULL
                   AND l.reconciliation_state = 'active'",
                [&command.request.run_id],
                |row| {
                    Ok(ActiveRoute {
                        lease_id: row.get(0)?,
                        account_id: row.get(1)?,
                        fencing_token: row_u64(row, 2)?,
                        selection_cycle: row_u64(row, 3)?,
                        route_id: row.get(4)?,
                        pool_id: row.get(5)?,
                        model: row.get(6)?,
                        model_family: row.get(7)?,
                        tier: row.get(8)?,
                        workspace: row.get(9)?,
                        continuity_mode: continuity_mode(&row.get::<_, String>(10)?)
                            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
                        owner: row.get(11)?,
                        reserved_tokens: row_u64(row, 12)?,
                        reserved_spend_micros: row_u64(row, 13)?,
                        expires_at_ms: row.get(14)?,
                    })
                },
            )
            .optional()?;
        if let Some(active) = existing_lease {
            if active.expires_at_ms <= command.now_ms {
                return Err(StoreError::Conflict(
                    "active route lease expired; reconcile it before retrying".to_owned(),
                ));
            }
            if active.pool_id != command.request.pool_id
                || active.model != command.request.model
                || active.model_family != command.request.model_family
                || active.tier != command.request.tier
                || active.workspace != command.request.workspace
                || active.continuity_mode != command.request.continuity_mode
                || active.owner != command.owner
                || active.reserved_tokens != command.reserved_tokens
                || active.reserved_spend_micros != command.reserved_spend_micros
            {
                return Err(StoreError::Conflict(
                    "active route cannot change its frozen policy or reservation".to_owned(),
                ));
            }
            transaction.commit()?;
            return Ok(AdmitOutcome::Selected {
                route_id: active.route_id,
                account_id: active.account_id,
                lease_id: active.lease_id,
                fencing_token: active.fencing_token,
                selection_cycle: active.selection_cycle,
            });
        }

        if let Some(ticket) = existing_wait_ticket(&transaction, &command.request.run_id, "main")? {
            if ticket.request != command.request
                || ticket.owner != command.owner
                || ticket.reserved_tokens != command.reserved_tokens
                || ticket.reserved_spend_micros != command.reserved_spend_micros
                || ticket.lease_ttl_ms != command.lease_ttl_ms
            {
                return Err(StoreError::Conflict(
                    "waiting run cannot change its frozen policy or reservation".to_owned(),
                ));
            }
            if matches!(
                ticket.state,
                WaitState::Paused | WaitState::Cancelled | WaitState::Admitted | WaitState::Blocked
            ) {
                insert_routing_event(
                    &transaction,
                    "admission_prevented_by_ticket_state",
                    None,
                    Some(&pool.pool_id),
                    Some(&command.request.run_id),
                    Some(&ticket.ticket_id),
                    json!({"ticket_state": ticket.state.as_str(), "generation": ticket.generation}),
                    command.now_ms,
                )?;
                transaction.commit()?;
                return Ok(AdmitOutcome::Waiting {
                    ticket_id: ticket.ticket_id,
                    reason: ticket.reason,
                    candidate_accounts: ticket.candidate_accounts,
                    wake_at_ms: ticket.wake_at_ms,
                    generation: ticket.generation,
                    probe_count: ticket.probe_count,
                    ticket_state: ticket.state,
                });
            }
        }

        let accounts = list_pool_accounts(&transaction, &pool.pool_id)?;
        let candidates: Vec<AccountCandidate> = accounts
            .into_iter()
            .map(|account| {
                let reservations = ReservationView {
                    account_id: account.account_id.clone(),
                    active_concurrency: account.active_leases,
                    reserved_tokens: account.reserved_tokens,
                };
                AccountCandidate {
                    account: AccountView {
                        account_id: account.account_id.clone(),
                        engine: account.engine,
                        provider: account.provider,
                        state: account.state,
                        priority: account.priority,
                        max_concurrency: account.max_concurrency,
                        workspace_scopes: account.workspace_scopes,
                        quota_scopes: account.quota_scopes,
                        distinct_subject_status: account.distinct_subject_status,
                        binding: account.binding,
                    },
                    windows: account.quota_windows,
                    reservations,
                }
            })
            .collect();
        let decision = routing::plan_route(
            &command.request,
            &candidates,
            pool.selection_cycle,
            command.now_ms,
        );
        match decision {
            RouteDecision::Selected {
                account_id,
                selection_cycle,
            } => {
                let selected_binding = candidates
                    .iter()
                    .find(|candidate| candidate.account.account_id == account_id)
                    .and_then(|candidate| candidate.account.binding.as_ref())
                    .ok_or(StoreError::InvariantViolation(
                        "selected account has no engine binding".to_owned(),
                    ))?;
                if selected_binding.continuity_mode != ContinuityMode::OpaqueCli {
                    return Err(StoreError::Conflict(
                        "selected binding has unqualified continuity".to_owned(),
                    ));
                }
                let route_generation = pool.generation.saturating_add(1);
                let fencing_token = transaction
                    .query_row(
                        "SELECT COALESCE(max(fencing_token), 0) + 1 FROM account_lease WHERE account_id = ?1",
                        [&account_id],
                        |row| row_u64(row, 0),
                    )?;
                let lease_id = format!("lease_{}", Ulid::new());
                let route_id = format!("route_{}", Ulid::new());
                let expires_at_ms = command.now_ms.saturating_add(command.lease_ttl_ms);
                transaction.execute(
                    "INSERT INTO account_lease(lease_id, account_id, run_id, attempt_id, owner,
                        fencing_token, reserved_concurrency, reserved_tokens, reserved_spend_micros,
                        acquired_at_ms, expires_at_ms, heartbeat_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, ?8, ?9, ?10, ?9)",
                    rusqlite::params![
                        lease_id,
                        account_id,
                        command.request.run_id,
                        command.request.attempt_id,
                        command.owner,
                        sql_u64(fencing_token)?,
                        sql_u64(command.reserved_tokens)?,
                        sql_u64(command.reserved_spend_micros)?,
                        command.now_ms,
                        expires_at_ms
                    ],
                )?;
                transaction.execute(
                    "INSERT INTO route_selection(route_id, run_id, attempt_id, pool_id, account_id,
                        lease_id, model, model_family, tier, workspace, continuity_mode,
                        route_generation, selection_cycle, created_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                    rusqlite::params![
                        route_id,
                        command.request.run_id,
                        command.request.attempt_id,
                        pool.pool_id,
                        account_id,
                        lease_id,
                        command.request.model,
                        command.request.model_family,
                        command.request.tier,
                        command.request.workspace,
                        command.request.continuity_mode.as_str(),
                        sql_u64(route_generation)?,
                        sql_u64(selection_cycle)?,
                        command.now_ms
                    ],
                )?;
                transaction.execute(
                    "UPDATE account_pool SET selection_cycle = ?2, generation = ?3, updated_at_ms = ?4
                     WHERE pool_id = ?1",
                    rusqlite::params![pool.pool_id, sql_u64(selection_cycle)?, sql_u64(route_generation)?, command.now_ms],
                )?;
                transaction.execute(
                    "UPDATE wait_ticket SET state = 'admitted', admitted_route_id = ?2,
                        generation = generation + 1, updated_at_ms = ?3
                     WHERE run_id = ?1 AND step_id = 'main' AND state = 'waiting'",
                    rusqlite::params![command.request.run_id, route_id, command.now_ms],
                )?;
                insert_routing_event(
                    &transaction,
                    "route_selected",
                    Some(&account_id),
                    Some(&pool.pool_id),
                    Some(&command.request.run_id),
                    None,
                    json!({
                        "route_id": route_id,
                        "lease_id": lease_id,
                        "account_id": account_id,
                        "model": command.request.model,
                        "tier": command.request.tier,
                        "workspace": command.request.workspace,
                        "continuity_mode": command.request.continuity_mode.as_str(),
                        "route_generation": route_generation,
                        "selection_cycle": selection_cycle,
                        "fencing_token": fencing_token
                    }),
                    command.now_ms,
                )?;
                transaction.commit()?;
                Ok(AdmitOutcome::Selected {
                    route_id,
                    account_id,
                    lease_id,
                    fencing_token,
                    selection_cycle,
                })
            }
            RouteDecision::Waiting {
                reason,
                candidate_accounts,
                wake_at_ms,
            } => {
                let existing = existing_wait_ticket(&transaction, &command.request.run_id, "main")?;
                let probe_count = existing.as_ref().map_or(0, |ticket| {
                    if ticket.wake_at_ms.is_some_and(|wake| wake <= command.now_ms) {
                        ticket.probe_count.saturating_add(1)
                    } else {
                        ticket.probe_count
                    }
                });
                let has_quota_blocker = candidates.iter().any(|candidate| {
                    candidate.windows.iter().any(|window| {
                        window.blocking
                            && candidate.account.state == AccountState::Ready
                            && window.model_family.as_deref().is_none_or(|family| {
                                family
                                    == command
                                        .request
                                        .model_family
                                        .as_deref()
                                        .unwrap_or(&command.request.model)
                            })
                            && (candidate_accounts.contains(&candidate.account.account_id)
                                || candidate_accounts.iter().any(|account_id| {
                                    candidates
                                        .iter()
                                        .find(|item| item.account.account_id == *account_id)
                                        .is_some_and(|item| {
                                            item.account.state == AccountState::Ready
                                                && item
                                                    .account
                                                    .quota_scopes
                                                    .iter()
                                                    .any(|scope| scope == &window.scope_key)
                                        })
                                }))
                    })
                });
                let mut wake_at_ms = wake_at_ms.or_else(|| {
                    if has_quota_blocker
                        && matches!(reason, WaitReason::Capacity | WaitReason::RequiredAccount)
                    {
                        Some(quota::unknown_reset_next_check(command.now_ms, probe_count))
                    } else {
                        None
                    }
                });
                if probe_count > 0
                    && wake_at_ms.is_some_and(|wake| wake <= command.now_ms)
                    && matches!(
                        reason,
                        WaitReason::Capacity
                            | WaitReason::RequiredAccount
                            | WaitReason::BlockedResume
                    )
                {
                    wake_at_ms = Some(quota::unknown_reset_next_check(command.now_ms, probe_count));
                }
                let generation = existing
                    .as_ref()
                    .map_or(1, |ticket| ticket.generation.saturating_add(1));
                let ticket_id = existing
                    .as_ref()
                    .map(|ticket| ticket.ticket_id.clone())
                    .unwrap_or_else(|| format!("wait_{}", Ulid::new()));
                let queued_at_ms = existing
                    .as_ref()
                    .map_or(command.now_ms, |ticket| ticket.queued_at_ms);
                transaction.execute(
                    "INSERT INTO wait_ticket(ticket_id, run_id, step_id, pool_id, reason, state,
                        candidate_accounts_json, request_json, wake_at_ms, queue_priority,
                        queued_at_ms, updated_at_ms, generation, probe_count)
                     VALUES (?1, ?2, 'main', ?3, ?4, 'waiting', ?5, ?6, ?7, 0, ?8, ?9, ?10, ?11)
                     ON CONFLICT(run_id, step_id) DO UPDATE SET
                        pool_id = excluded.pool_id,
                        reason = excluded.reason,
                        state = 'waiting',
                        candidate_accounts_json = excluded.candidate_accounts_json,
                        request_json = excluded.request_json,
                        wake_at_ms = excluded.wake_at_ms,
                        updated_at_ms = excluded.updated_at_ms,
                        generation = excluded.generation,
                        probe_count = excluded.probe_count",
                    rusqlite::params![
                        ticket_id,
                        command.request.run_id,
                        pool.pool_id,
                        reason.as_str(),
                        json_text(&candidate_accounts)?,
                        json_text(&command)?,
                        wake_at_ms,
                        queued_at_ms,
                        command.now_ms,
                        sql_u64(generation)?,
                        probe_count
                    ],
                )?;
                refresh_pool_wait_state(
                    &transaction,
                    &pool.pool_id,
                    "codex/openai/default",
                    command.now_ms,
                )?;
                insert_routing_event(
                    &transaction,
                    if existing.is_some() {
                        "wait_rescheduled"
                    } else {
                        "wait_enqueued"
                    },
                    None,
                    Some(&pool.pool_id),
                    Some(&command.request.run_id),
                    Some(&ticket_id),
                    json!({
                        "ticket_id": ticket_id,
                        "reason": reason.as_str(),
                        "candidate_accounts": candidate_accounts,
                        "wake_at_ms": wake_at_ms,
                        "wake_kind": if wake_at_ms.is_some() { "provider_reset_or_next_check" } else { "none" },
                        "generation": generation,
                        "probe_count": probe_count
                    }),
                    command.now_ms,
                )?;
                transaction.commit()?;
                Ok(AdmitOutcome::Waiting {
                    ticket_id,
                    reason,
                    candidate_accounts,
                    wake_at_ms,
                    generation,
                    probe_count,
                    ticket_state: WaitState::Waiting,
                })
            }
            RouteDecision::Blocked { reason } => {
                let ticket_id = format!("wait_{}", Ulid::new());
                transaction.execute(
                    "INSERT INTO wait_ticket(ticket_id, run_id, step_id, pool_id, reason, state,
                        candidate_accounts_json, request_json, wake_at_ms, queue_priority,
                        queued_at_ms, updated_at_ms, generation, probe_count)
                     VALUES (?1, ?2, 'main', ?3, ?4, 'blocked', '[]', ?5, NULL, 0, ?6, ?6, 1, 0)
                     ON CONFLICT(run_id, step_id) DO UPDATE SET reason = excluded.reason,
                        state = 'blocked', updated_at_ms = excluded.updated_at_ms,
                        generation = wait_ticket.generation + 1",
                    rusqlite::params![
                        ticket_id,
                        command.request.run_id,
                        pool.pool_id,
                        reason.as_str(),
                        json_text(&command)?,
                        command.now_ms
                    ],
                )?;
                insert_routing_event(
                    &transaction,
                    "route_blocked",
                    None,
                    Some(&pool.pool_id),
                    Some(&command.request.run_id),
                    Some(&ticket_id),
                    json!({"reason": reason.as_str(), "model": command.request.model}),
                    command.now_ms,
                )?;
                transaction.commit()?;
                Ok(AdmitOutcome::Blocked { reason })
            }
        }
    }
}
