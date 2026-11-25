//! Human approval gates.
//!
//! A gate is a durable object, not a sentence in the prompt. It is bound to
//! the exact action digest, has a TTL and ordering, and only a local human
//! session decides it. No token, automation or webhook builds a
//! [`HumanPrincipal`] (docs/architecture/automation-server.md §8).

use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;

use crate::error::{ServerError, ServerResult};
use crate::store::audit::{self, AuditDecision, AuditEntry};
use crate::store::{ServerStore, Tx, new_id};

/// Local human principal, created only by the TUI/CLI surface or by the
/// server's loopback listener. The field is private on purpose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HumanPrincipal {
    actor: String,
}

impl HumanPrincipal {
    /// Creates a human principal from the local session.
    ///
    /// Construction is crate-private: the only external path is the loopback
    /// route `/v1/approvals/{id}/decision`, which rejects `Authorization`.
    pub(crate) fn from_local_session(actor: impl Into<String>) -> ServerResult<Self> {
        let actor = actor.into();
        if actor.is_empty()
            || actor.len() > 200
            || actor.chars().any(char::is_control)
            || !actor.starts_with("human:")
        {
            return Err(ServerError::BadRequest("invalid human actor"));
        }
        Ok(Self { actor })
    }

    /// Approver name, for auditing.
    pub fn actor(&self) -> &str {
        &self.actor
    }
}

/// Action to approve.
#[derive(Debug, Clone)]
pub struct ApprovalRequest<'a> {
    /// Owning workspace.
    pub workspace_id: &'a str,
    /// Blocked work item.
    pub work_item_id: &'a str,
    /// Request line (sheep/conversation); ordering is per line.
    pub requester: &'a str,
    /// SHA-256 of the canonical action.
    pub action_digest: &'a str,
    /// Human summary of what changes and what does not.
    pub summary: &'a str,
    /// Gate TTL.
    pub ttl_ms: i64,
}

/// Persisted gate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ApprovalRecord {
    /// `ap_...` id.
    pub approval_id: String,
    /// Workspace.
    pub workspace_id: String,
    /// Work item.
    pub work_item_id: String,
    /// Request line.
    pub requester: String,
    /// Exact action digest.
    pub action_digest: String,
    /// Summary.
    pub summary: String,
    /// Order in the line.
    pub sequence: i64,
    /// State.
    pub state: String,
    /// Request.
    pub requested_at_ms: i64,
    /// Expiry.
    pub expires_at_ms: i64,
    /// Decision.
    pub decided_at_ms: Option<i64>,
    /// Approver.
    pub decided_by: Option<String>,
    /// Reason.
    pub decision_reason: Option<String>,
    /// Consumption.
    pub consumed_at_ms: Option<i64>,
}

/// Human decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalDecision {
    /// Approves once.
    Approve,
    /// Denies with a reason.
    Deny,
}

/// Computes the canonical digest of an action.
pub fn action_digest(parts: &[&str]) -> String {
    let mut canonical = String::new();
    for part in parts {
        canonical.push_str(part);
        canonical.push('\u{1f}');
    }
    crate::crypto::sha256_hex(canonical.as_bytes())
}

/// Creates a pending gate and blocks the work item in the same transaction.
pub fn request(
    store: &mut ServerStore,
    new: ApprovalRequest<'_>,
    now_ms: i64,
) -> ServerResult<ApprovalRecord> {
    if new.ttl_ms <= 0 || new.ttl_ms > 3_600_000 {
        return Err(ServerError::BadRequest("invalid approval ttl"));
    }
    if new.action_digest.len() != 64
        || !new
            .action_digest
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return Err(ServerError::BadRequest("invalid action_digest"));
    }
    let tx = store.transaction()?;
    let sequence: i64 = tx.query_row(
        "SELECT COALESCE(MAX(sequence), 0) + 1 FROM automation_approvals
         WHERE workspace_id = ?1 AND requester = ?2",
        rusqlite::params![new.workspace_id, new.requester],
        |row| row.get(0),
    )?;
    let approval_id = new_id("ap_");
    tx.execute(
        "INSERT INTO automation_approvals(
            approval_id, workspace_id, work_item_id, requester, action_digest,
            summary, sequence, state, requested_at_ms, expires_at_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'pending', ?8, ?9)",
        rusqlite::params![
            approval_id,
            new.workspace_id,
            new.work_item_id,
            new.requester,
            new.action_digest,
            new.summary,
            sequence,
            now_ms,
            now_ms.saturating_add(new.ttl_ms),
        ],
    )?;
    let changed = tx.execute(
        "UPDATE work_items SET state = 'blocked', approval_id = ?2, updated_at_ms = ?3,
             lease_owner = NULL, lease_until_ms = NULL
         WHERE work_item_id = ?1 AND state IN ('queued', 'claimed', 'running')",
        rusqlite::params![new.work_item_id, approval_id, now_ms],
    )?;
    if changed != 1 && !work_item_blocked(&tx, new.work_item_id)? {
        return Err(ServerError::Conflict("work item is not awaiting approval"));
    }
    audit::append(
        &tx,
        AuditEntry {
            workspace_id: new.workspace_id,
            actor: &format!("automation:{requester}", requester = new.requester),
            action: "approval.requested",
            decision: AuditDecision::Observed,
            object_kind: "approval",
            object_id: &approval_id,
            reason_code: Some("human_gate"),
            detail: &serde_json::json!({
                "work_item_id": new.work_item_id,
                "sequence": sequence,
                "action_digest": new.action_digest,
            }),
            occurred_at_ms: now_ms,
        },
    )?;
    let record = get_from(&tx, &approval_id)?.ok_or(ServerError::Internal)?;
    tx.commit()?;
    Ok(record)
}

fn work_item_blocked(tx: &Tx<'_>, work_item_id: &str) -> ServerResult<bool> {
    let state: Option<String> = tx
        .query_row(
            "SELECT state FROM work_items WHERE work_item_id = ?1",
            [work_item_id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(state.as_deref() == Some("blocked"))
}

/// Records the first human decision. A second one gets `E_APPROVAL_DECIDED`.
pub fn decide(
    store: &mut ServerStore,
    human: &HumanPrincipal,
    approval_id: &str,
    decision: ApprovalDecision,
    reason: &str,
    now_ms: i64,
) -> ServerResult<ApprovalRecord> {
    if reason.len() > 4096 {
        return Err(ServerError::BadRequest("reason too long"));
    }
    let mut tx = store.transaction()?;
    let mut record = get_from(&tx, approval_id)?.ok_or(ServerError::NotFound("approval"))?;
    if record.state == "pending" && now_ms >= record.expires_at_ms {
        expire_one(&mut tx, &mut record, now_ms)?;
        tx.commit()?;
        return Err(ServerError::ApprovalExpired);
    }
    if record.state != "pending" {
        audit::append(
            &tx,
            AuditEntry {
                workspace_id: &record.workspace_id,
                actor: human.actor(),
                action: "approval.decided",
                decision: AuditDecision::Denied,
                object_kind: "approval",
                object_id: approval_id,
                reason_code: Some("approval_decided"),
                detail: &serde_json::json!({"state": record.state}),
                occurred_at_ms: now_ms,
            },
        )?;
        tx.commit()?;
        return Err(ServerError::ApprovalDecided);
    }
    let earlier_states: Vec<String> = {
        let mut statement = tx.prepare(
            "SELECT state FROM automation_approvals
             WHERE workspace_id = ?1 AND requester = ?2 AND sequence < ?3
             ORDER BY sequence ASC",
        )?;
        let rows = statement.query_map(
            rusqlite::params![record.workspace_id, record.requester, record.sequence],
            |row| row.get::<_, String>(0),
        )?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    if earlier_states.iter().any(|state| state == "denied") {
        audit::append(
            &tx,
            AuditEntry {
                workspace_id: &record.workspace_id,
                actor: human.actor(),
                action: "approval.decided",
                decision: AuditDecision::Denied,
                object_kind: "approval",
                object_id: approval_id,
                reason_code: Some("approval_order_blocked"),
                detail: &serde_json::json!({"reason": "earlier_denied"}),
                occurred_at_ms: now_ms,
            },
        )?;
        tx.commit()?;
        return Err(ServerError::ApprovalOrderBlocked);
    }
    if earlier_states
        .iter()
        .any(|state| matches!(state.as_str(), "pending" | "expired"))
    {
        audit::append(
            &tx,
            AuditEntry {
                workspace_id: &record.workspace_id,
                actor: human.actor(),
                action: "approval.decided",
                decision: AuditDecision::Denied,
                object_kind: "approval",
                object_id: approval_id,
                reason_code: Some("approval_order_blocked"),
                detail: &serde_json::json!({"reason": "earlier_unsettled"}),
                occurred_at_ms: now_ms,
            },
        )?;
        tx.commit()?;
        return Err(ServerError::ApprovalOrderBlocked);
    }

    let state = match decision {
        ApprovalDecision::Approve => "approved",
        ApprovalDecision::Deny => "denied",
    };
    tx.execute(
        "UPDATE automation_approvals
         SET state = ?2, decided_at_ms = ?3, decided_by = ?4, decision_reason = ?5
         WHERE approval_id = ?1 AND state = 'pending'",
        rusqlite::params![approval_id, state, now_ms, human.actor(), reason],
    )?;
    let work_state = if decision == ApprovalDecision::Approve {
        "queued"
    } else {
        "failed"
    };
    let reason_code = if decision == ApprovalDecision::Approve {
        "approval_approved"
    } else {
        "approval_refused"
    };
    tx.execute(
        "UPDATE work_items
         SET state = ?2, available_at_ms = CASE WHEN ?2 = 'queued' THEN ?3 ELSE available_at_ms END,
             updated_at_ms = ?3,
             last_error = CASE WHEN ?2 = 'failed' THEN 'approval_refused' ELSE last_error END
         WHERE work_item_id = ?1 AND state = 'blocked' AND approval_id = ?4",
        rusqlite::params![record.work_item_id, work_state, now_ms, approval_id],
    )?;
    audit::append(
        &tx,
        AuditEntry {
            workspace_id: &record.workspace_id,
            actor: human.actor(),
            action: "approval.decided",
            decision: if decision == ApprovalDecision::Approve {
                AuditDecision::Accepted
            } else {
                AuditDecision::Denied
            },
            object_kind: "approval",
            object_id: approval_id,
            reason_code: Some(reason_code),
            detail: &serde_json::json!({
                "work_item_id": &record.work_item_id,
                "action_digest": &record.action_digest,
                "reason": reason,
            }),
            occurred_at_ms: now_ms,
        },
    )?;
    record = get_from(&tx, approval_id)?.ok_or(ServerError::Internal)?;
    tx.commit()?;
    Ok(record)
}

/// Marks the approved gate as consumed before the external effect.
pub fn consume(
    store: &mut ServerStore,
    approval_id: &str,
    action_digest: &str,
    now_ms: i64,
) -> ServerResult<()> {
    let mut tx = store.transaction()?;
    let record = get_from(&tx, approval_id)?.ok_or(ServerError::NotFound("approval"))?;
    if record.action_digest != action_digest {
        return Err(ServerError::Conflict("action_digest_changed"));
    }
    match record.state.as_str() {
        "approved" => {}
        "consumed" => return Err(ServerError::Conflict("approval already consumed")),
        "expired" => return Err(ServerError::ApprovalExpired),
        _ => return Err(ServerError::ApprovalRequired),
    }
    if now_ms >= record.expires_at_ms {
        let mut record = record;
        expire_one(&mut tx, &mut record, now_ms)?;
        tx.commit()?;
        return Err(ServerError::ApprovalExpired);
    }
    tx.execute(
        "UPDATE automation_approvals SET state = 'consumed', consumed_at_ms = ?2
         WHERE approval_id = ?1 AND state = 'approved'",
        rusqlite::params![approval_id, now_ms],
    )?;
    audit::append(
        &tx,
        AuditEntry {
            workspace_id: &record.workspace_id,
            actor: "system:autonomy",
            action: "approval.consumed",
            decision: AuditDecision::Accepted,
            object_kind: "approval",
            object_id: approval_id,
            reason_code: None,
            detail: &serde_json::json!({
                "work_item_id": record.work_item_id,
                "action_digest": action_digest,
            }),
            occurred_at_ms: now_ms,
        },
    )?;
    tx.commit()?;
    Ok(())
}

/// Expires overdue gates and resolves the blocked work items.
pub fn expire_overdue(store: &mut ServerStore, now_ms: i64) -> ServerResult<u32> {
    let mut tx = store.transaction()?;
    let ids: Vec<String> = {
        let mut statement = tx.prepare(
            "SELECT approval_id FROM automation_approvals
             WHERE state = 'pending' AND expires_at_ms <= ?1",
        )?;
        let rows = statement.query_map([now_ms], |row| row.get::<_, String>(0))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let count = ids.len() as u32;
    for approval_id in ids {
        let mut record = get_from(&tx, &approval_id)?.ok_or(ServerError::Internal)?;
        if record.state == "pending" {
            expire_one(&mut tx, &mut record, now_ms)?;
        }
    }
    tx.commit()?;
    Ok(count)
}

fn expire_one(tx: &mut Tx<'_>, record: &mut ApprovalRecord, now_ms: i64) -> ServerResult<()> {
    tx.execute(
        "UPDATE automation_approvals
         SET state = 'expired', decided_at_ms = ?2, decision_reason = 'approval_expired'
         WHERE approval_id = ?1 AND state = 'pending'",
        rusqlite::params![record.approval_id, now_ms],
    )?;
    tx.execute(
        "UPDATE work_items
         SET state = 'cancelled', last_error = 'approval_expired', updated_at_ms = ?2
         WHERE work_item_id = ?1 AND state = 'blocked' AND approval_id = ?3",
        rusqlite::params![record.work_item_id, now_ms, record.approval_id],
    )?;
    audit::append(
        tx,
        AuditEntry {
            workspace_id: &record.workspace_id,
            actor: "system:autonomy",
            action: "approval.expired",
            decision: AuditDecision::Denied,
            object_kind: "approval",
            object_id: &record.approval_id,
            reason_code: Some("approval_expired"),
            detail: &serde_json::json!({"work_item_id": record.work_item_id}),
            occurred_at_ms: now_ms,
        },
    )?;
    record.state = "expired".to_owned();
    record.decided_at_ms = Some(now_ms);
    Ok(())
}

/// Looks up a gate.
pub fn get(store: &ServerStore, approval_id: &str) -> ServerResult<Option<ApprovalRecord>> {
    get_from(store.connection(), approval_id)
}

/// Lists the pending gates of a workspace.
pub fn pending(
    connection: &Connection,
    workspace_id: &str,
    limit: u32,
) -> ServerResult<Vec<ApprovalRecord>> {
    let mut statement = connection.prepare(
        "SELECT approval_id, workspace_id, work_item_id, requester, action_digest,
                summary, sequence, state, requested_at_ms, expires_at_ms,
                decided_at_ms, decided_by, decision_reason, consumed_at_ms
         FROM automation_approvals
         WHERE workspace_id = ?1 AND state = 'pending'
         ORDER BY requested_at_ms ASC LIMIT ?2",
    )?;
    let rows = statement.query_map(
        rusqlite::params![workspace_id, i64::from(limit)],
        map_record,
    )?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(ServerError::from)
}

fn get_from(connection: &Connection, approval_id: &str) -> ServerResult<Option<ApprovalRecord>> {
    connection
        .query_row(
            "SELECT approval_id, workspace_id, work_item_id, requester, action_digest,
                    summary, sequence, state, requested_at_ms, expires_at_ms,
                    decided_at_ms, decided_by, decision_reason, consumed_at_ms
             FROM automation_approvals WHERE approval_id = ?1",
            [approval_id],
            map_record,
        )
        .optional()
        .map_err(ServerError::from)
}

fn map_record(row: &rusqlite::Row<'_>) -> rusqlite::Result<ApprovalRecord> {
    Ok(ApprovalRecord {
        approval_id: row.get(0)?,
        workspace_id: row.get(1)?,
        work_item_id: row.get(2)?,
        requester: row.get(3)?,
        action_digest: row.get(4)?,
        summary: row.get(5)?,
        sequence: row.get(6)?,
        state: row.get(7)?,
        requested_at_ms: row.get(8)?,
        expires_at_ms: row.get(9)?,
        decided_at_ms: row.get(10)?,
        decided_by: row.get(11)?,
        decision_reason: row.get(12)?,
        consumed_at_ms: row.get(13)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::queue::{self, NewWorkItem};

    fn blocked_item(store: &mut ServerStore, _key: &str) -> String {
        let outcome = queue::enqueue(
            store,
            NewWorkItem {
                workspace_id: "ws",
                automation_id: "auto",
                kind: "manual",
                priority: 1,
                dedupe_key: _key,
                available_at_ms: 100,
                start_deadline_at_ms: None,
                deadline_at_ms: None,
                max_attempts: 1,
                payload: &serde_json::json!({"sheep": "reviewer"}),
                now_ms: 100,
            },
        )
        .unwrap();
        let claimed = queue::claim(store, "worker", 110, 30_000).unwrap().unwrap();
        assert_eq!(claimed.item.work_item_id, outcome.id());
        claimed.item.work_item_id
    }

    fn human(name: &str) -> HumanPrincipal {
        HumanPrincipal::from_local_session(format!("human:{name}")).unwrap()
    }

    fn gate<'a>(work_item_id: &'a str, requester: &'a str, digest: &'a str) -> ApprovalRequest<'a> {
        ApprovalRequest {
            workspace_id: "ws",
            work_item_id,
            requester,
            action_digest: digest,
            summary: "push fix/issue-412 to main",
            ttl_ms: 900_000,
        }
    }

    #[test]
    fn first_decision_wins_and_second_is_rejected() {
        let mut store = ServerStore::open_memory().unwrap();
        let work = blocked_item(&mut store, "a");
        let digest = action_digest(&["git.push", "main"]);
        let approval = request(&mut store, gate(&work, "reviewer", &digest), 120).unwrap();
        decide(
            &mut store,
            &human("pastor"),
            &approval.approval_id,
            ApprovalDecision::Approve,
            "ok",
            130,
        )
        .unwrap();
        let error = decide(
            &mut store,
            &human("pastor"),
            &approval.approval_id,
            ApprovalDecision::Deny,
            "late",
            140,
        )
        .unwrap_err();
        assert!(matches!(error, ServerError::ApprovalDecided));
    }

    #[test]
    fn deny_ends_the_work_item_without_effect() {
        let mut store = ServerStore::open_memory().unwrap();
        let work = blocked_item(&mut store, "a");
        let digest = action_digest(&["git.push", "main"]);
        let approval = request(&mut store, gate(&work, "reviewer", &digest), 120).unwrap();
        decide(
            &mut store,
            &human("pastor"),
            &approval.approval_id,
            ApprovalDecision::Deny,
            "not now",
            130,
        )
        .unwrap();
        let item = queue::get(&store, &work).unwrap().unwrap();
        assert_eq!(item.state, "failed");
        assert_eq!(item.last_error.as_deref(), Some("approval_refused"));
    }

    #[test]
    fn different_digest_invalidates_the_gate() {
        let mut store = ServerStore::open_memory().unwrap();
        let work = blocked_item(&mut store, "a");
        let digest = action_digest(&["git.push", "main"]);
        let approval = request(&mut store, gate(&work, "reviewer", &digest), 120).unwrap();
        decide(
            &mut store,
            &human("pastor"),
            &approval.approval_id,
            ApprovalDecision::Approve,
            "ok",
            130,
        )
        .unwrap();
        let changed = action_digest(&["git.push", "force", "main"]);
        let error = consume(&mut store, &approval.approval_id, &changed, 140).unwrap_err();
        assert!(matches!(
            error,
            ServerError::Conflict("action_digest_changed")
        ));
        consume(&mut store, &approval.approval_id, &digest, 150).unwrap();
    }

    #[test]
    fn expired_gate_does_not_resurrect() {
        let mut store = ServerStore::open_memory().unwrap();
        let work = blocked_item(&mut store, "a");
        let digest = action_digest(&["git.push", "main"]);
        let approval = request(&mut store, gate(&work, "reviewer", &digest), 120).unwrap();
        let error = decide(
            &mut store,
            &human("pastor"),
            &approval.approval_id,
            ApprovalDecision::Approve,
            "ok",
            approval.expires_at_ms,
        )
        .unwrap_err();
        assert!(matches!(error, ServerError::ApprovalExpired));
        assert_eq!(
            get(&store, &approval.approval_id).unwrap().unwrap().state,
            "expired"
        );
        assert_eq!(
            queue::get(&store, &work).unwrap().unwrap().state,
            "cancelled"
        );
    }

    #[test]
    fn earlier_denial_blocks_a_later_approval() {
        let mut store = ServerStore::open_memory().unwrap();
        let work_a = blocked_item(&mut store, "a");
        let work_b = blocked_item(&mut store, "b");
        let digest = action_digest(&["git.push", "main"]);
        let first = request(&mut store, gate(&work_a, "reviewer", &digest), 120).unwrap();
        let second = request(&mut store, gate(&work_b, "reviewer", &digest), 121).unwrap();
        decide(
            &mut store,
            &human("pastor"),
            &first.approval_id,
            ApprovalDecision::Deny,
            "no",
            130,
        )
        .unwrap();
        let error = decide(
            &mut store,
            &human("pastor"),
            &second.approval_id,
            ApprovalDecision::Approve,
            "ok",
            140,
        )
        .unwrap_err();
        assert!(matches!(error, ServerError::ApprovalOrderBlocked));
        assert_eq!(
            queue::get(&store, &work_b).unwrap().unwrap().state,
            "blocked"
        );
    }

    #[test]
    fn approval_rejects_a_non_human_actor() {
        assert!(HumanPrincipal::from_local_session("token:abc").is_err());
        assert!(HumanPrincipal::from_local_session("automation:x").is_err());
        assert!(HumanPrincipal::from_local_session("human:").is_ok());
    }
}
