//! Autonomy worker: materializes sources, claims work and invokes.
//!
//! The tick is deterministic and cheap: without eligible work it creates no
//! run and calls no provider. Invocation happens outside the store lock,
//! always through [`SheepInvoker`] (the typed runtime), and the result is
//! committed with the claim fence.

use serde::Serialize;

use crate::error::{ServerError, ServerResult};
use crate::runtime::{Fence, InvocationRequest, SheepInvoker};
use crate::server::ServerState;
use crate::store::approvals::{self, ApprovalRequest};
use crate::store::queue::{self, WorkOutcome};
use crate::store::wake::{self, EventInput};

/// Report of a single tick.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct TickReport {
    /// Expired leases recovered.
    pub leases_recovered: u32,
    /// Schedule occurrences materialized.
    pub schedules_materialized: u32,
    /// Wakes materialized.
    pub wakes_materialized: u32,
    /// Deliveries converted into work.
    pub deliveries_dispatched: u32,
    /// Work item claimed.
    pub work_item_id: Option<String>,
    /// Gate opened in this tick.
    pub approval_id: Option<String>,
    /// Run started.
    pub run_id: Option<String>,
    /// Item stayed blocked waiting for a human.
    pub blocked: bool,
}

/// Runs one autonomy cycle.
pub fn tick<P: SheepInvoker>(
    state: &ServerState,
    invoker: &P,
    now_ms: i64,
) -> ServerResult<TickReport> {
    let mut report = TickReport::default();
    {
        let mut store = state.lock_store()?;
        approvals::expire_overdue(&mut store, now_ms)?;
        report.leases_recovered = queue::recover_expired(&mut store, now_ms)?;
        let occurrences =
            crate::store::schedule::materialize_due(&mut store, now_ms, state.config.tick_limit)?;
        report.schedules_materialized = occurrences
            .iter()
            .filter(|occurrence| occurrence.state == "queued")
            .count() as u32;
        report.wakes_materialized =
            wake::materialize_due(&mut store, now_ms, state.config.tick_limit)?.len() as u32;
        report.deliveries_dispatched =
            crate::automation::dispatch_pending(&mut store, &state.automations, now_ms)?.len()
                as u32;
    }

    // Work is claimed only when sheeps can start. A disabled runtime leaves the
    // queue untouched: no lease, no gate, no run and no attempt are created for
    // work that cannot execute.
    if invoker.ready().is_err() {
        return Ok(report);
    }
    let claimed = {
        let mut store = state.lock_store()?;
        queue::claim(
            &mut store,
            &state.config.worker_id,
            now_ms,
            state.config.lease_ttl_ms,
        )?
    };
    let Some(lease) = claimed else {
        return Ok(report);
    };
    let work_item_id = lease.item.work_item_id.clone();
    report.work_item_id = Some(work_item_id.clone());
    let owner = lease.owner.clone();
    let fence = lease.fencing_token;

    if lease
        .item
        .deadline_at_ms
        .is_some_and(|deadline| now_ms > deadline)
    {
        let mut store = state.lock_store()?;
        queue::complete(
            &mut store,
            &work_item_id,
            &owner,
            fence,
            WorkOutcome::Cancelled,
            Some("cancelled_by_deadline"),
            now_ms,
        )?;
        return Ok(report);
    }

    let Some(automation) = state.automations.get(&lease.item.automation_id) else {
        fail(
            state,
            &work_item_id,
            &owner,
            fence,
            "target_unresolved",
            false,
            now_ms,
        )?;
        return Ok(report);
    };
    let Some(sheep) = state.sheep.get(&lease.item.workspace_id, &automation.sheep) else {
        fail(
            state,
            &work_item_id,
            &owner,
            fence,
            "target_unresolved",
            false,
            now_ms,
        )?;
        return Ok(report);
    };
    let payload = lease.item.payload()?;
    let task = payload
        .get("prompt_template")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| automation.prompt_template.clone());
    let digest = sheep.action_digest(&automation.automation_id, &task);
    let needs_approval = automation.requires_approval || sheep.fence == Fence::Act;

    if needs_approval {
        match lease.item.approval_id.as_deref() {
            None => {
                let mut store = state.lock_store()?;
                let approval = approvals::request(
                    &mut store,
                    ApprovalRequest {
                        workspace_id: &lease.item.workspace_id,
                        work_item_id: &work_item_id,
                        lease_owner: &lease.owner,
                        fencing_token: lease.fencing_token,
                        requester: &automation.sheep,
                        action_digest: &digest,
                        summary: &format!(
                            "{sheep} · {fence} · edit {automation}",
                            sheep = sheep.name,
                            fence = sheep.fence.as_str(),
                            automation = automation.automation_id
                        ),
                        ttl_ms: state.config.approval_ttl_ms,
                    },
                    now_ms,
                )?;
                report.approval_id = Some(approval.approval_id);
                report.blocked = true;
                return Ok(report);
            }
            Some(approval_id) => {
                let mut store = state.lock_store()?;
                let approval = approvals::get(&store, approval_id)?
                    .ok_or(ServerError::NotFound("approval"))?;
                match approval.state.as_str() {
                    "approved" => {
                        if let Err(error) =
                            approvals::consume(&mut store, approval_id, &digest, now_ms)
                        {
                            drop(store);
                            fail(
                                state,
                                &work_item_id,
                                &owner,
                                fence,
                                error.code(),
                                false,
                                now_ms,
                            )?;
                            return Ok(report);
                        }
                    }
                    "pending" => {
                        report.blocked = true;
                        return Ok(report);
                    }
                    _ => {
                        drop(store);
                        fail(
                            state,
                            &work_item_id,
                            &owner,
                            fence,
                            "approval_refused",
                            false,
                            now_ms,
                        )?;
                        return Ok(report);
                    }
                }
            }
        }
    }

    let request = InvocationRequest {
        workspace_id: lease.item.workspace_id.clone(),
        automation_id: automation.automation_id.clone(),
        work_item_id: work_item_id.clone(),
        sheep: sheep.clone(),
        task,
    };
    match invoker.invoke(&request) {
        Ok(receipt) if receipt.started => {
            let mut store = state.lock_store()?;
            queue::complete(
                &mut store,
                &work_item_id,
                &owner,
                fence,
                WorkOutcome::Succeeded,
                Some("invocation_started"),
                now_ms,
            )?;
            wake::publish(
                &mut store,
                EventInput {
                    workspace_id: &lease.item.workspace_id,
                    kind: "run.started",
                    aggregate_id: &receipt.run_id,
                    payload: &serde_json::json!({
                        "run_id": &receipt.run_id,
                        "work_item_id": &work_item_id,
                        "automation_id": &automation.automation_id,
                        "status": &receipt.status,
                    }),
                    occurred_at_ms: now_ms,
                },
                &[],
            )?;
            report.run_id = Some(receipt.run_id);
        }
        Ok(receipt) => {
            let retryable = matches!(receipt.status.as_str(), "lost" | "error");
            fail(
                state,
                &work_item_id,
                &owner,
                fence,
                &format!("runtime_{status}", status = receipt.status),
                retryable,
                now_ms,
            )?;
        }
        Err(ServerError::Runtime(_)) => {
            fail(
                state,
                &work_item_id,
                &owner,
                fence,
                "runtime_unavailable",
                true,
                now_ms,
            )?;
        }
        Err(error) => {
            fail(
                state,
                &work_item_id,
                &owner,
                fence,
                error.code(),
                false,
                now_ms,
            )?;
        }
    }
    Ok(report)
}

fn fail(
    state: &ServerState,
    work_item_id: &str,
    owner: &str,
    fence: i64,
    reason: &str,
    retryable: bool,
    now_ms: i64,
) -> ServerResult<()> {
    let mut store = state.lock_store()?;
    queue::fail(
        &mut store,
        work_item_id,
        owner,
        fence,
        reason,
        retryable,
        5_000,
        now_ms,
    )?;
    Ok(())
}
