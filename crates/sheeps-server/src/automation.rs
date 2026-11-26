//! Automation catalog and delivery materialization.
//!
//! Accepting a webhook does not start a run. The automation is resolved from
//! the durable inbox, deduped by `delivery_id`, and the work item is born in
//! the queue (docs/product/automation.md §10).

use crate::error::{ServerError, ServerResult};
use crate::store::ServerStore;
use crate::store::audit::{self, AuditDecision, AuditEntry};
use crate::store::deliveries;
use crate::store::queue::{self, NewWorkItem};

/// Typed automation: one trigger, one sheep, no free-form code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutomationConfig {
    /// `auto_...` id.
    pub automation_id: String,
    /// Single workspace.
    pub workspace_id: String,
    /// Hook that triggers when the trigger is a webhook.
    pub hook_id: Option<String>,
    /// Exact event, when filtered.
    pub event: Option<String>,
    /// Registered sheep name.
    pub sheep: String,
    /// Requires a human gate before invoking.
    pub requires_approval: bool,
    /// Queue priority (0..2).
    pub priority: u8,
    /// Attempts.
    pub max_attempts: u32,
    /// Prompt template, with the untrusted block already assembled.
    pub prompt_template: String,
}

impl AutomationConfig {
    /// Minimal automation with a fixed prompt and p2 priority.
    pub fn new(
        automation_id: impl Into<String>,
        workspace_id: impl Into<String>,
        sheep: impl Into<String>,
        prompt_template: impl Into<String>,
    ) -> Self {
        Self {
            automation_id: automation_id.into(),
            workspace_id: workspace_id.into(),
            hook_id: None,
            event: None,
            sheep: sheep.into(),
            requires_approval: false,
            priority: 2,
            max_attempts: 3,
            prompt_template: prompt_template.into(),
        }
    }

    /// Binds the automation to a hook and event.
    pub fn on_webhook(mut self, hook_id: impl Into<String>, event: impl Into<String>) -> Self {
        self.hook_id = Some(hook_id.into());
        self.event = Some(event.into());
        self
    }

    /// Requires approval before the effect.
    pub fn requiring_approval(mut self) -> Self {
        self.requires_approval = true;
        self
    }
}

/// Immutable automation registry.
#[derive(Debug, Default, Clone)]
pub struct AutomationRegistry {
    automations: Vec<AutomationConfig>,
}

impl AutomationRegistry {
    /// Empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds an automation; ids are unique.
    pub fn add(&mut self, automation: AutomationConfig) -> ServerResult<()> {
        if automation.automation_id.is_empty()
            || automation.workspace_id.is_empty()
            || automation.sheep.is_empty()
        {
            return Err(ServerError::BadRequest("invalid automation"));
        }
        if automation.priority > 2 || automation.max_attempts == 0 {
            return Err(ServerError::BadRequest("invalid automation limits"));
        }
        if automation.prompt_template.len() > 8 * 1024 {
            return Err(ServerError::BadRequest("prompt template too large"));
        }
        if self
            .automations
            .iter()
            .any(|item| item.automation_id == automation.automation_id)
        {
            return Err(ServerError::Conflict("duplicate automation id"));
        }
        self.automations.push(automation);
        Ok(())
    }

    /// Looks up by id.
    pub fn get(&self, automation_id: &str) -> Option<&AutomationConfig> {
        self.automations
            .iter()
            .find(|item| item.automation_id == automation_id)
    }

    /// Automations bound to a hook.
    pub fn for_hook<'a>(
        &'a self,
        hook_id: &'a str,
    ) -> impl Iterator<Item = &'a AutomationConfig> + 'a {
        self.automations
            .iter()
            .filter(move |item| item.hook_id.as_deref() == Some(hook_id))
    }
}

/// Converts accepted deliveries into durable work items.
///
/// Each delivery produces at most one item (`dedupe_key = dlv:<id>`); the
/// delivery is only marked `queued` in the same transaction as the item.
pub fn dispatch_pending(
    store: &mut ServerStore,
    registry: &AutomationRegistry,
    now_ms: i64,
) -> ServerResult<Vec<String>> {
    let mut hooks: Vec<String> = Vec::new();
    for automation in &registry.automations {
        let Some(hook_id) = &automation.hook_id else {
            continue;
        };
        if hooks.contains(hook_id) {
            continue;
        }
        hooks.push(hook_id.clone());
    }
    let mut created = Vec::new();
    for hook_id in hooks {
        let pending = deliveries::pending_for_hook(store.connection(), &hook_id, 50)?;
        for delivery in pending {
            let automation = registry.for_hook(&hook_id).find(|item| {
                item.workspace_id == delivery.workspace_id
                    && item.event.as_deref() == Some(delivery.event.as_str())
            });
            let Some(automation) = automation else {
                // A hook-level allowlist may still accept events that this
                // automation does not subscribe to. Close the inbox explicitly;
                // never dispatch through a fallback that widens the filter.
                let tx = store.transaction()?;
                deliveries::mark_filtered_out(&tx, &delivery.delivery_id)?;
                audit::append(
                    &tx,
                    AuditEntry {
                        workspace_id: &delivery.workspace_id,
                        actor: "system:autonomy",
                        action: "automation.filtered",
                        decision: AuditDecision::Denied,
                        object_kind: "delivery",
                        object_id: &delivery.delivery_id,
                        reason_code: Some("event_not_subscribed"),
                        detail: &serde_json::json!({"event": &delivery.event}),
                        occurred_at_ms: now_ms,
                    },
                )?;
                tx.commit()?;
                continue;
            };
            let tx = store.transaction()?;
            let payload = serde_json::json!({
                "automation_id": &automation.automation_id,
                "source": "webhook",
                "delivery_id": &delivery.delivery_id,
                "event": &delivery.event,
                "body_sha256": &delivery.body_sha256,
                "prompt_template": &automation.prompt_template,
            });
            let outcome = queue::insert(
                &tx,
                NewWorkItem {
                    workspace_id: &automation.workspace_id,
                    automation_id: &automation.automation_id,
                    kind: "webhook",
                    priority: automation.priority,
                    dedupe_key: &format!("dlv:{id}", id = delivery.delivery_id),
                    available_at_ms: now_ms,
                    start_deadline_at_ms: Some(now_ms + 15 * 60_000),
                    deadline_at_ms: Some(now_ms + 60 * 60_000),
                    max_attempts: automation.max_attempts,
                    payload: &payload,
                    now_ms,
                },
            )?;
            deliveries::mark_queued(&tx, &delivery.delivery_id, outcome.id())?;
            audit::append(
                &tx,
                AuditEntry {
                    workspace_id: &automation.workspace_id,
                    actor: "system:autonomy",
                    action: "automation.dispatched",
                    decision: AuditDecision::Accepted,
                    object_kind: "work_item",
                    object_id: outcome.id(),
                    reason_code: None,
                    detail: &serde_json::json!({
                        "delivery_id": &delivery.delivery_id,
                        "automation_id": &automation.automation_id,
                        "existing": matches!(&outcome, queue::EnqueueOutcome::Existing(_)),
                    }),
                    occurred_at_ms: now_ms,
                },
            )?;
            tx.commit()?;
            created.push(outcome.id().to_owned());
        }
    }
    Ok(created)
}

/// Checks whether a nested JSON value respects the depth limit.
pub fn json_depth_ok(value: &serde_json::Value, max_depth: usize) -> bool {
    fn depth(value: &serde_json::Value, current: usize, max: usize) -> bool {
        if current > max {
            return false;
        }
        match value {
            serde_json::Value::Array(items) => {
                items.iter().all(|item| depth(item, current + 1, max))
            }
            serde_json::Value::Object(map) => {
                map.len() <= 1_000 && map.values().all(|item| depth(item, current + 1, max))
            }
            serde_json::Value::String(text) => text.len() <= 16 * 1024,
            _ => true,
        }
    }
    depth(value, 1, max_depth)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn depth_and_string_size_are_limited() {
        let shallow = serde_json::json!({"a": {"b": {"c": 1}}});
        assert!(json_depth_ok(&shallow, 8));
        assert!(!json_depth_ok(&shallow, 2));
        let long = serde_json::json!({"a": "x".repeat(20_000)});
        assert!(!json_depth_ok(&long, 16));
    }

    #[test]
    fn unmatched_event_is_filtered_out_without_creating_work() {
        let mut store = ServerStore::open_memory().unwrap();
        let mut registry = AutomationRegistry::new();
        registry
            .add(
                AutomationConfig::new("auto", "ws", "reviewer", "prompt")
                    .on_webhook("hk_1", "github.push"),
            )
            .unwrap();
        let digest = "0".repeat(64);
        deliveries::accept(
            &mut store,
            deliveries::NewDelivery {
                workspace_id: "ws",
                hook_id: "hk_1",
                event: "github.pull_request",
                idempotency_key: "github:pull_request:1",
                body_sha256: &digest,
                body_len: 2,
                received_at_ms: 100,
                expires_at_ms: 7 * 86_400_000,
            },
        )
        .unwrap();
        assert!(
            dispatch_pending(&mut store, &registry, 200)
                .unwrap()
                .is_empty()
        );
        assert_eq!(store.count(crate::store::Table::WorkItems).unwrap(), 0);
        assert!(
            deliveries::pending_for_hook(store.connection(), "hk_1", 10)
                .unwrap()
                .is_empty()
        );
        let record = store
            .connection()
            .query_row(
                "SELECT status FROM webhook_deliveries WHERE idempotency_key = 'github:pull_request:1'",
                [],
                |row| row.get::<_, String>(0),
            )
            .unwrap();
        assert_eq!(record, "filtered_out");
    }
}
