//! Durable per-workspace queue, claim with lease and fencing.
//!
//! A work item is executed only by whoever wins the transactional claim. A
//! worker that lost its lease cannot finish: the fencing token and owner are
//! checked on every write (docs/architecture/automation-server.md §3.7).

use rusqlite::{Connection, OptionalExtension, Row};
use serde::Serialize;

use crate::error::{ServerError, ServerResult};
use crate::store::audit::{self, AuditDecision, AuditEntry};
use crate::store::{ServerStore, Tx};

/// States that count as active work (overlap dedupe).
pub const ACTIVE_STATES: &str = "'queued', 'claimed', 'running', 'blocked'";

/// New queue item.
#[derive(Debug, Clone, Copy)]
pub struct NewWorkItem<'a> {
    /// Owning workspace (queue partition).
    pub workspace_id: &'a str,
    /// Automation that originated the item.
    pub automation_id: &'a str,
    /// Kind (`webhook`, `schedule`, `wake`, `manual`).
    pub kind: &'a str,
    /// Priority 0 (p0) to 2 (p2).
    pub priority: u8,
    /// Active dedupe key.
    pub dedupe_key: &'a str,
    /// Earliest eligibility instant.
    pub available_at_ms: i64,
    /// Deadline to leave the queue.
    pub start_deadline_at_ms: Option<i64>,
    /// Run deadline.
    pub deadline_at_ms: Option<i64>,
    /// Allowed attempts.
    pub max_attempts: u32,
    /// Typed payload without secrets.
    pub payload: &'a serde_json::Value,
    /// Creation instant.
    pub now_ms: i64,
}

/// Persisted queue item.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WorkItem {
    /// `wi_...` id.
    pub work_item_id: String,
    /// Workspace.
    pub workspace_id: String,
    /// Automation.
    pub automation_id: String,
    /// Kind.
    pub kind: String,
    /// Priority.
    pub priority: i64,
    /// Dedupe.
    pub dedupe_key: String,
    /// State.
    pub state: String,
    /// Eligible from.
    pub available_at_ms: i64,
    /// Queue deadline.
    pub start_deadline_at_ms: Option<i64>,
    /// Run deadline.
    pub deadline_at_ms: Option<i64>,
    /// Current attempt.
    pub attempt: i64,
    /// Maximum attempts.
    pub max_attempts: i64,
    /// Lease owner.
    pub lease_owner: Option<String>,
    /// Lease expiry.
    pub lease_until_ms: Option<i64>,
    /// Monotonic fencing token.
    pub fencing_token: i64,
    /// JSON payload.
    pub payload_json: String,
    /// Associated gate.
    pub approval_id: Option<String>,
    /// Last error (closed code).
    pub last_error: Option<String>,
    /// Creation.
    pub created_at_ms: i64,
    /// Update.
    pub updated_at_ms: i64,
}

impl WorkItem {
    /// Decodes the JSON payload.
    pub fn payload(&self) -> ServerResult<serde_json::Value> {
        serde_json::from_str(&self.payload_json).map_err(ServerError::from)
    }
}

/// Enqueue result.
#[derive(Debug, Clone, PartialEq)]
pub enum EnqueueOutcome {
    /// New item created.
    Created(WorkItem),
    /// An active item with the same dedupe key already existed (overlap
    /// prevented).
    Existing(WorkItem),
}

impl EnqueueOutcome {
    /// Item id, created or existing.
    pub fn id(&self) -> &str {
        match self {
            Self::Created(item) | Self::Existing(item) => &item.work_item_id,
        }
    }
}

/// Inserts an item inside an already open transaction.
pub fn insert(tx: &Tx<'_>, new: NewWorkItem<'_>) -> ServerResult<EnqueueOutcome> {
    let work_item_id = crate::store::new_id("wi_");
    let payload_json = serde_json::to_string(new.payload)?;
    let inserted = tx.execute(
        "INSERT INTO work_items(
            work_item_id, workspace_id, automation_id, kind, priority, dedupe_key,
            state, available_at_ms, start_deadline_at_ms, deadline_at_ms,
            attempt, max_attempts, fencing_token, payload_json,
            created_at_ms, updated_at_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'queued', ?7, ?8, ?9, 0, ?10, 0, ?11, ?12, ?12)
         ON CONFLICT DO NOTHING",
        rusqlite::params![
            work_item_id,
            new.workspace_id,
            new.automation_id,
            new.kind,
            i64::from(new.priority),
            new.dedupe_key,
            new.available_at_ms,
            new.start_deadline_at_ms,
            new.deadline_at_ms,
            i64::from(new.max_attempts),
            payload_json,
            new.now_ms,
        ],
    );
    match inserted {
        Ok(1) => {
            let item = get_required(tx, &work_item_id)?;
            Ok(EnqueueOutcome::Created(item))
        }
        Ok(_) => {
            // The partial index is the authority on overlap.
            if let Some(existing) = find_active(tx, new.workspace_id, new.dedupe_key)? {
                return Ok(EnqueueOutcome::Existing(existing));
            }
            Err(ServerError::Internal)
        }
        Err(error) => {
            if let Some(existing) = find_active(tx, new.workspace_id, new.dedupe_key)? {
                return Ok(EnqueueOutcome::Existing(existing));
            }
            Err(ServerError::from(error))
        }
    }
}

/// Enqueues in its own transaction.
pub fn enqueue(store: &mut ServerStore, new: NewWorkItem<'_>) -> ServerResult<EnqueueOutcome> {
    let tx = store.transaction()?;
    let outcome = insert(&tx, new)?;
    audit::append(
        &tx,
        AuditEntry {
            workspace_id: new.workspace_id,
            actor: "system:autonomy",
            action: "queue.enqueue",
            decision: AuditDecision::Accepted,
            object_kind: "work_item",
            object_id: outcome.id(),
            reason_code: None,
            detail: &serde_json::json!({
                "kind": new.kind,
                "priority": new.priority,
                "dedupe_key": new.dedupe_key,
                "existing": matches!(outcome, EnqueueOutcome::Existing(_)),
            }),
            occurred_at_ms: new.now_ms,
        },
    )?;
    tx.commit()?;
    Ok(outcome)
}

/// Work item claimed by a worker, including the exact lease identity used by
/// every later fenced transition.
#[derive(Debug, Clone, PartialEq)]
pub struct Lease {
    /// Full item.
    pub item: WorkItem,
    /// Owner recorded in the claim.
    pub owner: String,
    /// Fence issued in this claim.
    pub fencing_token: i64,
}

/// Claims an eligible item and issues a new fencing token.
///
/// An expired queue deadline becomes `failed(queue_timeout)` in the same
/// transaction, without starting a run. With no eligible item, returns `None`
/// without an error.
pub fn claim(
    store: &mut ServerStore,
    owner: &str,
    now_ms: i64,
    lease_ttl_ms: i64,
) -> ServerResult<Option<Lease>> {
    let tx = store.transaction()?;
    // An expired queue deadline becomes `failed(queue_timeout)` in the same
    // transaction, without starting a run.
    tx.execute(
        "UPDATE work_items
         SET state = 'failed', last_error = 'queue_timeout', updated_at_ms = ?1
         WHERE state = 'queued' AND start_deadline_at_ms IS NOT NULL
           AND start_deadline_at_ms < ?1",
        [now_ms],
    )?;

    let lease_until = now_ms.saturating_add(lease_ttl_ms);
    let claimed: Option<WorkItem> = tx
        .query_row(
            "UPDATE work_items
             SET state = 'claimed', lease_owner = ?1, lease_until_ms = ?2,
                 fencing_token = fencing_token + 1, attempt = attempt + 1,
                 updated_at_ms = ?3
             WHERE work_item_id = (
                 SELECT work_item_id FROM work_items
                 WHERE state = 'queued' AND available_at_ms <= ?3
                 ORDER BY priority DESC, available_at_ms, work_item_id
                 LIMIT 1
             ) AND state = 'queued'
             RETURNING work_item_id, workspace_id, automation_id, kind, priority,
                       dedupe_key, state, available_at_ms, start_deadline_at_ms,
                       deadline_at_ms, attempt, max_attempts, lease_owner,
                       lease_until_ms, fencing_token, payload_json, approval_id,
                       last_error, created_at_ms, updated_at_ms",
            rusqlite::params![owner, lease_until, now_ms],
            map_item,
        )
        .optional()?;

    if let Some(item) = &claimed {
        audit::append(
            &tx,
            AuditEntry {
                workspace_id: &item.workspace_id,
                actor: owner,
                action: "queue.claim",
                decision: AuditDecision::Observed,
                object_kind: "work_item",
                object_id: &item.work_item_id,
                reason_code: None,
                detail: &serde_json::json!({
                    "attempt": item.attempt,
                    "fencing_token": item.fencing_token,
                }),
                occurred_at_ms: now_ms,
            },
        )?;
    }
    tx.commit()?;
    Ok(claimed.map(|item| {
        let fencing_token = item.fencing_token;
        Lease {
            item,
            owner: owner.to_owned(),
            fencing_token,
        }
    }))
}

/// Renews the lease of an owned item.
pub fn renew(
    store: &mut ServerStore,
    work_item_id: &str,
    owner: &str,
    fencing_token: i64,
    now_ms: i64,
    lease_ttl_ms: i64,
) -> ServerResult<()> {
    let changed = store.connection().execute(
        "UPDATE work_items
         SET lease_until_ms = ?4, updated_at_ms = ?3
         WHERE work_item_id = ?1 AND lease_owner = ?2
           AND fencing_token = ?5 AND state IN ('claimed', 'running')",
        rusqlite::params![
            work_item_id,
            owner,
            now_ms,
            now_ms.saturating_add(lease_ttl_ms),
            fencing_token,
        ],
    )?;
    if changed != 1 {
        return Err(ServerError::FenceDenied);
    }
    Ok(())
}

/// Recovers items whose lease expired, without losing their history. An item
/// that has already consumed `max_attempts` fails terminally instead of being
/// placed back on the queue forever.
pub fn recover_expired(store: &mut ServerStore, now_ms: i64) -> ServerResult<u32> {
    let tx = store.transaction()?;
    let expired: Vec<(String, String, i64, i64)> = {
        let mut statement = tx.prepare(
            "SELECT work_item_id, workspace_id, attempt, max_attempts
             FROM work_items
             WHERE state IN ('claimed', 'running')
               AND lease_until_ms IS NOT NULL AND lease_until_ms < ?1
             ORDER BY work_item_id",
        )?;
        let rows = statement.query_map([now_ms], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let mut recovered = 0_u32;
    for (work_item_id, workspace_id, attempt, max_attempts) in expired {
        let (state, reason_code) = if attempt >= max_attempts {
            ("failed", "attempts_exhausted")
        } else {
            ("queued", "lease_lost")
        };
        let changed = tx.execute(
            "UPDATE work_items
             SET state = ?2, lease_owner = NULL, lease_until_ms = NULL,
                 available_at_ms = ?3, last_error = ?4, updated_at_ms = ?3
             WHERE work_item_id = ?1 AND state IN ('claimed', 'running')",
            rusqlite::params![work_item_id, state, now_ms, reason_code],
        )?;
        if changed != 1 {
            return Err(ServerError::Conflict("lease changed during recovery"));
        }
        audit::append(
            &tx,
            AuditEntry {
                workspace_id: &workspace_id,
                actor: "system:autonomy",
                action: "queue.recover",
                decision: AuditDecision::Observed,
                object_kind: "work_item",
                object_id: &work_item_id,
                reason_code: Some(reason_code),
                detail: &serde_json::json!({
                    "attempt": attempt,
                    "max_attempts": max_attempts,
                }),
                occurred_at_ms: now_ms,
            },
        )?;
        recovered += 1;
    }
    tx.commit()?;
    Ok(recovered)
}

/// Final outcome of a work item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkOutcome {
    /// Finished with evidence.
    Succeeded,
    /// Failed terminally.
    Failed,
    /// Cancelled by a human/deadline.
    Cancelled,
}

impl WorkOutcome {
    /// Persisted state.
    pub const fn as_state(self) -> &'static str {
        match self {
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }
}

/// Finishes an item; requires the current owner and fence.
pub fn complete(
    store: &mut ServerStore,
    work_item_id: &str,
    owner: &str,
    fencing_token: i64,
    outcome: WorkOutcome,
    reason_code: Option<&str>,
    now_ms: i64,
) -> ServerResult<()> {
    let tx = store.transaction()?;
    let item = get_required(&tx, work_item_id)?;
    if item.lease_owner.as_deref() != Some(owner) || item.fencing_token != fencing_token {
        return Err(ServerError::FenceDenied);
    }
    if !matches!(item.state.as_str(), "claimed" | "running") {
        return Err(ServerError::Conflict("work item is not active"));
    }
    tx.execute(
        "UPDATE work_items
         SET state = ?2, lease_owner = NULL, lease_until_ms = NULL,
             last_error = ?3, updated_at_ms = ?4
         WHERE work_item_id = ?1 AND lease_owner = ?5 AND fencing_token = ?6
           AND state IN ('claimed', 'running')",
        rusqlite::params![
            work_item_id,
            outcome.as_state(),
            reason_code,
            now_ms,
            owner,
            fencing_token,
        ],
    )?;
    audit::append(
        &tx,
        AuditEntry {
            workspace_id: &item.workspace_id,
            actor: owner,
            action: "queue.complete",
            decision: if outcome == WorkOutcome::Succeeded {
                AuditDecision::Accepted
            } else {
                AuditDecision::Observed
            },
            object_kind: "work_item",
            object_id: work_item_id,
            reason_code,
            detail: &serde_json::json!({"state": outcome.as_state()}),
            occurred_at_ms: now_ms,
        },
    )?;
    tx.commit()?;
    Ok(())
}

/// A retryable failure returns to the queue with backoff; otherwise it is
/// terminal.
#[allow(clippy::too_many_arguments)]
pub fn fail(
    store: &mut ServerStore,
    work_item_id: &str,
    owner: &str,
    fencing_token: i64,
    reason_code: &str,
    retryable: bool,
    retry_after_ms: i64,
    now_ms: i64,
) -> ServerResult<bool> {
    let tx = store.transaction()?;
    let item = get_required(&tx, work_item_id)?;
    if item.lease_owner.as_deref() != Some(owner) || item.fencing_token != fencing_token {
        return Err(ServerError::FenceDenied);
    }
    let retry = retryable && item.attempt < item.max_attempts;
    if retry {
        tx.execute(
            "UPDATE work_items
             SET state = 'queued', lease_owner = NULL, lease_until_ms = NULL,
                 available_at_ms = ?2, last_error = ?3, updated_at_ms = ?4
             WHERE work_item_id = ?1 AND lease_owner = ?5 AND fencing_token = ?6",
            rusqlite::params![
                work_item_id,
                now_ms.saturating_add(retry_after_ms),
                reason_code,
                now_ms,
                owner,
                fencing_token,
            ],
        )?;
    } else {
        tx.execute(
            "UPDATE work_items
             SET state = 'failed', lease_owner = NULL, lease_until_ms = NULL,
                 last_error = ?2, updated_at_ms = ?3
             WHERE work_item_id = ?1 AND lease_owner = ?4 AND fencing_token = ?5",
            rusqlite::params![work_item_id, reason_code, now_ms, owner, fencing_token],
        )?;
    }
    audit::append(
        &tx,
        AuditEntry {
            workspace_id: &item.workspace_id,
            actor: owner,
            action: "queue.fail",
            decision: AuditDecision::Observed,
            object_kind: "work_item",
            object_id: work_item_id,
            reason_code: Some(reason_code),
            detail: &serde_json::json!({"retry": retry}),
            occurred_at_ms: now_ms,
        },
    )?;
    tx.commit()?;
    Ok(retry)
}

/// Resolution of a blocked work item after a human gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ApprovalResolution {
    /// Return the item to the queue.
    Queued,
    /// Fail terminally.
    Failed,
    /// Cancel after expiry or another terminal gate outcome.
    Cancelled,
}

impl ApprovalResolution {
    const fn state(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }
}

/// Blocks a claimed item for a human gate in the caller's transaction.
pub(crate) fn block_tx(
    tx: &Tx<'_>,
    work_item_id: &str,
    owner: &str,
    fencing_token: i64,
    approval_id: &str,
    now_ms: i64,
) -> ServerResult<()> {
    let changed = tx.execute(
        "UPDATE work_items
         SET state = 'blocked', approval_id = ?3, lease_owner = NULL,
             lease_until_ms = NULL, updated_at_ms = ?4
         WHERE work_item_id = ?1 AND lease_owner = ?2 AND fencing_token = ?5
           AND state IN ('claimed', 'running')",
        rusqlite::params![work_item_id, owner, approval_id, now_ms, fencing_token],
    )?;
    if changed != 1 {
        return Err(ServerError::FenceDenied);
    }
    Ok(())
}

/// Resolves a blocked gate transition in the caller's transaction.
pub(crate) fn resolve_approval_tx(
    tx: &Tx<'_>,
    work_item_id: &str,
    approval_id: &str,
    resolution: ApprovalResolution,
    reason_code: &str,
    now_ms: i64,
) -> ServerResult<()> {
    let changed = tx.execute(
        "UPDATE work_items
         SET state = ?2,
             available_at_ms = CASE WHEN ?2 = 'queued' THEN ?3 ELSE available_at_ms END,
             last_error = CASE WHEN ?2 IN ('failed', 'cancelled') THEN ?4 ELSE last_error END,
             updated_at_ms = ?3
         WHERE work_item_id = ?1 AND state = 'blocked' AND approval_id = ?5",
        rusqlite::params![
            work_item_id,
            resolution.state(),
            now_ms,
            reason_code,
            approval_id
        ],
    )?;
    if changed != 1 {
        return Err(ServerError::Conflict(
            "work item is not awaiting this approval",
        ));
    }
    Ok(())
}

/// Looks up an active item by dedupe key.
pub fn find_active(
    connection: &Connection,
    workspace_id: &str,
    dedupe_key: &str,
) -> ServerResult<Option<WorkItem>> {
    connection
        .query_row(
            &format!(
                "SELECT work_item_id, workspace_id, automation_id, kind, priority,
                        dedupe_key, state, available_at_ms, start_deadline_at_ms,
                        deadline_at_ms, attempt, max_attempts, lease_owner,
                        lease_until_ms, fencing_token, payload_json, approval_id,
                        last_error, created_at_ms, updated_at_ms
                 FROM work_items
                 WHERE workspace_id = ?1 AND dedupe_key = ?2
                   AND state IN ({states})",
                states = ACTIVE_STATES
            ),
            rusqlite::params![workspace_id, dedupe_key],
            map_item,
        )
        .optional()
        .map_err(ServerError::from)
}

/// Is there active work for the automation? (overlap policy).
pub fn has_active_for_automation(
    connection: &Connection,
    workspace_id: &str,
    automation_id: &str,
) -> ServerResult<bool> {
    let count: i64 = connection.query_row(
        &format!(
            "SELECT COUNT(*) FROM work_items
             WHERE workspace_id = ?1 AND automation_id = ?2
               AND state IN ({states})",
            states = ACTIVE_STATES
        ),
        rusqlite::params![workspace_id, automation_id],
        |row| row.get(0),
    )?;
    Ok(count > 0)
}

/// Looks up an item by id.
pub fn get(store: &ServerStore, work_item_id: &str) -> ServerResult<Option<WorkItem>> {
    get_from(store.connection(), work_item_id)
}

fn get_from(connection: &Connection, work_item_id: &str) -> ServerResult<Option<WorkItem>> {
    connection
        .query_row(
            "SELECT work_item_id, workspace_id, automation_id, kind, priority,
                    dedupe_key, state, available_at_ms, start_deadline_at_ms,
                    deadline_at_ms, attempt, max_attempts, lease_owner,
                    lease_until_ms, fencing_token, payload_json, approval_id,
                    last_error, created_at_ms, updated_at_ms
             FROM work_items WHERE work_item_id = ?1",
            [work_item_id],
            map_item,
        )
        .optional()
        .map_err(ServerError::from)
}

fn get_required(connection: &Connection, work_item_id: &str) -> ServerResult<WorkItem> {
    get_from(connection, work_item_id)?.ok_or(ServerError::NotFound("work_item"))
}

fn map_item(row: &Row<'_>) -> rusqlite::Result<WorkItem> {
    Ok(WorkItem {
        work_item_id: row.get(0)?,
        workspace_id: row.get(1)?,
        automation_id: row.get(2)?,
        kind: row.get(3)?,
        priority: row.get(4)?,
        dedupe_key: row.get(5)?,
        state: row.get(6)?,
        available_at_ms: row.get(7)?,
        start_deadline_at_ms: row.get(8)?,
        deadline_at_ms: row.get(9)?,
        attempt: row.get(10)?,
        max_attempts: row.get(11)?,
        lease_owner: row.get(12)?,
        lease_until_ms: row.get(13)?,
        fencing_token: row.get(14)?,
        payload_json: row.get(15)?,
        approval_id: row.get(16)?,
        last_error: row.get(17)?,
        created_at_ms: row.get(18)?,
        updated_at_ms: row.get(19)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new_item<'a>(
        key: &'a str,
        priority: u8,
        now: i64,
        payload: &'a serde_json::Value,
    ) -> NewWorkItem<'a> {
        NewWorkItem {
            workspace_id: "ws",
            automation_id: "auto",
            kind: "manual",
            priority,
            dedupe_key: key,
            available_at_ms: now,
            start_deadline_at_ms: Some(now + 900_000),
            deadline_at_ms: Some(now + 3_600_000),
            max_attempts: 3,
            payload,
            now_ms: now,
        }
    }

    #[test]
    fn active_dedupe_returns_the_same_item() {
        let mut store = ServerStore::open_memory().unwrap();
        let payload = serde_json::json!({"sheep": "reviewer"});
        let first = enqueue(&mut store, new_item("a", 1, 100, &payload)).unwrap();
        let second = enqueue(&mut store, new_item("a", 1, 101, &payload)).unwrap();
        assert_eq!(first.id(), second.id());
        assert!(matches!(second, EnqueueOutcome::Existing(_)));
        assert_eq!(store.count(crate::store::Table::WorkItems).unwrap(), 1);
    }

    #[test]
    fn claim_issues_a_fence_and_a_second_claim_cannot_take_the_item() {
        let mut store = ServerStore::open_memory().unwrap();
        let payload = serde_json::json!({"sheep": "reviewer"});
        enqueue(&mut store, new_item("a", 1, 100, &payload)).unwrap();
        let first = claim(&mut store, "worker-1", 110, 30_000)
            .unwrap()
            .expect("first claim");
        assert_eq!(first.fencing_token, 1);
        assert_eq!(first.item.attempt, 1);
        assert!(
            claim(&mut store, "worker-2", 111, 30_000)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn old_fence_cannot_finish_after_a_takeover() {
        let mut store = ServerStore::open_memory().unwrap();
        let payload = serde_json::json!({"sheep": "reviewer"});
        enqueue(&mut store, new_item("a", 1, 100, &payload)).unwrap();
        let first = claim(&mut store, "worker-1", 110, 1_000).unwrap().unwrap();
        recover_expired(&mut store, 2_000).unwrap();
        let second = claim(&mut store, "worker-2", 2_010, 1_000)
            .unwrap()
            .unwrap();
        assert!(second.fencing_token > first.fencing_token);
        let error = complete(
            &mut store,
            &first.item.work_item_id,
            "worker-1",
            first.fencing_token,
            WorkOutcome::Succeeded,
            None,
            2_020,
        )
        .unwrap_err();
        assert!(matches!(error, ServerError::FenceDenied));
        complete(
            &mut store,
            &second.item.work_item_id,
            "worker-2",
            second.fencing_token,
            WorkOutcome::Succeeded,
            None,
            2_030,
        )
        .unwrap();
    }

    #[test]
    fn retryable_failure_requeues_with_backoff() {
        let mut store = ServerStore::open_memory().unwrap();
        let payload = serde_json::json!({"sheep": "reviewer"});
        enqueue(&mut store, new_item("a", 1, 100, &payload)).unwrap();
        let claimed = claim(&mut store, "worker", 110, 30_000).unwrap().unwrap();
        let retry = fail(
            &mut store,
            &claimed.item.work_item_id,
            "worker",
            claimed.fencing_token,
            "provider_timeout",
            true,
            5_000,
            120,
        )
        .unwrap();
        assert!(retry);
        let item = get(&store, &claimed.item.work_item_id).unwrap().unwrap();
        assert_eq!(item.state, "queued");
        assert_eq!(item.available_at_ms, 5_120);
    }

    #[test]
    fn recovery_respects_max_attempts() {
        let mut store = ServerStore::open_memory().unwrap();
        let payload = serde_json::json!({"sheep": "reviewer"});
        let mut new = new_item("single-attempt", 1, 100, &payload);
        new.max_attempts = 1;
        enqueue(&mut store, new).unwrap();
        let claimed = claim(&mut store, "worker", 110, 1_000).unwrap().unwrap();
        assert_eq!(claimed.item.attempt, 1);
        assert_eq!(recover_expired(&mut store, 2_000).unwrap(), 1);
        let item = get(&store, &claimed.item.work_item_id).unwrap().unwrap();
        assert_eq!(item.state, "failed");
        assert_eq!(item.last_error.as_deref(), Some("attempts_exhausted"));
        assert!(
            claim(&mut store, "other-worker", 2_010, 1_000)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn queue_deadline_fails_without_starting() {
        let mut store = ServerStore::open_memory().unwrap();
        let payload = serde_json::json!({"sheep": "reviewer"});
        let mut item = new_item("late", 1, 100, &payload);
        item.start_deadline_at_ms = Some(150);
        enqueue(&mut store, item).unwrap();
        assert!(claim(&mut store, "worker", 200, 30_000).unwrap().is_none());
        let failed = store
            .connection()
            .query_row(
                "SELECT last_error FROM work_items WHERE dedupe_key = 'late'",
                [],
                |row| row.get::<_, String>(0),
            )
            .unwrap();
        assert_eq!(failed, "queue_timeout");
    }
}
