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
    let _ = invoker.reconcile(now_ms)?;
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

    let payload = lease.item.payload()?;
    let (sheep_name, task, base_requires_approval) =
        if let Some(automation) = state.automations.get(&lease.item.automation_id) {
            let task = payload
                .get("prompt_template")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| automation.prompt_template.clone());
            (automation.sheep.clone(), task, automation.requires_approval)
        } else if lease.item.kind == "manual" {
            let Some(sheep_name) = payload
                .get("sheep")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
            else {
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
            let task = payload
                .get("task")
                .or_else(|| payload.get("prompt_template"))
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
                .unwrap_or_default();
            let requires_approval = payload
                .get("requires_approval")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            (sheep_name, task, requires_approval)
        } else {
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
    let Some(sheep) = state.sheep.get(&lease.item.workspace_id, &sheep_name) else {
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
    let digest = sheep.action_digest(&lease.item.automation_id, &task);
    let needs_approval = base_requires_approval || sheep.fence == Fence::Act;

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
                        requester: &sheep_name,
                        action_digest: &digest,
                        summary: &format!(
                            "{sheep} · {fence} · edit {automation}",
                            sheep = sheep.name,
                            fence = sheep.fence.as_str(),
                            automation = lease.item.automation_id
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
                            approvals::verify_approved(&mut store, approval_id, &digest, now_ms)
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
        automation_id: lease.item.automation_id.clone(),
        work_item_id: work_item_id.clone(),
        sheep: sheep.clone(),
        task,
    };
    match invoker.invoke(&request) {
        Ok(receipt) if receipt.started => {
            let mut store = state.lock_store()?;
            if needs_approval && let Some(approval_id) = lease.item.approval_id.as_deref() {
                approvals::consume(&mut store, approval_id, &digest, now_ms)?;
            }
            queue::complete(
                &mut store,
                &work_item_id,
                &owner,
                fence,
                WorkOutcome::Succeeded,
                Some("invocation_started"),
                now_ms,
            )?;
            let event_payload = serde_json::json!({
                "run_id": &receipt.run_id,
                "work_item_id": &work_item_id,
                "automation_id": &lease.item.automation_id,
                "status": &receipt.status,
            });
            let published = wake::publish(
                &mut store,
                EventInput {
                    workspace_id: &lease.item.workspace_id,
                    kind: "run.started",
                    aggregate_id: &receipt.run_id,
                    payload: &event_payload,
                    occurred_at_ms: now_ms,
                },
                &[],
            )?;
            drop(store);
            state.broadcast_event(crate::server::StreamEvent {
                workspace_id: lease.item.workspace_id.clone(),
                seq: published.workspace_seq,
                event_id: published.event_id,
                kind: "run.started".to_owned(),
                aggregate_id: receipt.run_id.clone(),
                payload: event_payload,
                occurred_at_ms: now_ms,
            });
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

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use sheeps_core::model::IdempotencyKey;
    use sheeps_core::ports::{IdGenerator, UlidIdGenerator};

    use super::*;
    use crate::auth::TokenRegistry;
    use crate::automation::{AutomationConfig, AutomationRegistry};
    use crate::hooks::{HookConfig, HookRegistry};
    use crate::http::Headers;
    use crate::runtime::{Fence, InvocationReceipt, PersistedRun, SheepRegistry, SheepSpec};
    use crate::server::ServerConfig;
    use crate::store::approvals::{ApprovalDecision, HumanPrincipal};

    struct FlakyInvoker {
        attempts: AtomicUsize,
        fail_until: usize,
        persisted: PersistedRun,
    }

    impl FlakyInvoker {
        fn new(fail_until: usize) -> Self {
            let mut ids = UlidIdGenerator;
            Self {
                attempts: AtomicUsize::new(0),
                fail_until,
                persisted: PersistedRun {
                    run_id: ids.run_id().unwrap(),
                    attempt_id: ids.attempt_id().unwrap(),
                    bot_id: ids.bot_id().unwrap(),
                    idempotency_key: IdempotencyKey::new("auto:auto_1:wi_1").unwrap(),
                },
            }
        }
    }

    impl SheepInvoker for FlakyInvoker {
        fn invoke(&self, _request: &InvocationRequest) -> ServerResult<InvocationReceipt> {
            let attempt = self.attempts.fetch_add(1, Ordering::SeqCst);
            if attempt < self.fail_until {
                return Err(ServerError::Runtime("transient runtime outage"));
            }
            Ok(InvocationReceipt {
                run_id: self.persisted.run_id.to_string(),
                terminal_id: "term_1".to_owned(),
                status: "working".to_owned(),
                started: true,
            })
        }
    }

    fn setup_approved_state(now_ms: i64) -> (ServerState, String, String) {
        let mut hooks = HookRegistry::new();
        hooks
            .add(HookConfig::new("hk_1", "ws", "github", "key_1", "secret"))
            .unwrap();
        let mut automation = AutomationConfig::new("auto_1", "ws", "reviewer", "review")
            .on_webhook("hk_1", "github.push");
        automation.requires_approval = true;
        let mut automations = AutomationRegistry::new();
        automations.add(automation).unwrap();
        let mut sheep = SheepRegistry::new();
        sheep
            .add(
                SheepSpec::new(
                    "reviewer",
                    "ws",
                    vec!["provider".into()],
                    PathBuf::from("/tmp/pasture"),
                    Fence::Read,
                )
                .unwrap(),
            )
            .unwrap();
        let state = ServerState::new(
            crate::testing::open_store(),
            hooks,
            TokenRegistry::new(),
            automations,
            sheep,
            ServerConfig::default(),
        );

        let body = br#"{"ref":"main"}"#;
        let ts = now_ms / 1_000;
        let sig = crate::crypto::sign(b"secret", ts, "github.push", "github:push:1", body).unwrap();
        let mut headers = Headers::new();
        headers.insert("content-type", "application/json");
        headers.insert("sheeps-key-id", "key_1");
        headers.insert("sheeps-timestamp", &ts.to_string());
        headers.insert("sheeps-signature", &format!("t={ts},v2={sig}"));
        headers.insert("sheeps-event", "github.push");
        headers.insert("idempotency-key", "github:push:1");
        state
            .accept_webhook("hk_1", &headers, body, now_ms)
            .unwrap();

        let invoker = FlakyInvoker::new(0);
        let first = tick(&state, &invoker, now_ms + 1).unwrap();
        let work_item_id = first.work_item_id.unwrap();
        let approval_id = first.approval_id.unwrap();
        let human = HumanPrincipal::from_local_session("human:pastor").unwrap();
        state
            .decide_approval(
                &crate::auth::Principal::Human(human),
                &approval_id,
                ApprovalDecision::Approve,
                "ok",
                now_ms + 2,
            )
            .unwrap();
        (state, work_item_id, approval_id)
    }

    #[test]
    fn approved_work_item_retries_after_retryable_runtime_error() {
        let now_ms = 1_795_000_000_000;
        let (state, work_item_id, approval_id) = setup_approved_state(now_ms);
        let invoker = FlakyInvoker::new(1);

        // First invocation fails with a retryable runtime error.
        let retry_tick = tick(&state, &invoker, now_ms + 3).unwrap();
        assert!(retry_tick.run_id.is_none());
        let item = state.work_item(&work_item_id).unwrap().unwrap();
        assert_eq!(item.state, "queued");
        assert_eq!(item.last_error.as_deref(), Some("runtime_unavailable"));
        let approval = state.approval(&approval_id).unwrap().unwrap();
        assert_eq!(approval.state, "approved");

        // After backoff, the next tick retries and succeeds, consuming the approval.
        let ok_tick = tick(&state, &invoker, now_ms + 10_000).unwrap();
        assert!(ok_tick.run_id.is_some());
        let item = state.work_item(&work_item_id).unwrap().unwrap();
        assert_eq!(item.state, "succeeded");
        let approval = state.approval(&approval_id).unwrap().unwrap();
        assert_eq!(approval.state, "consumed");
    }
}
