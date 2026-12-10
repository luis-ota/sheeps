//! Domain events and durable wake requests.
//!
//! A committed event produces at most one pending wake per
//! `(workspace, automation, wake_key)`; coalescing preserves the latest cursor
//! and the count. The worker re-reads authoritative state before acting, so a
//! wake is a hint, never authority (docs/architecture/
//! automation-server.md §3.5).

use rusqlite::{Connection, OptionalExtension};

use crate::error::{ServerError, ServerResult};
use crate::store::audit::{self, AuditDecision, AuditEntry};
use crate::store::queue::{self, NewWorkItem};
use crate::store::{ServerStore, Tx, new_id};

/// Domain event to publish.
#[derive(Debug, Clone)]
pub struct EventInput<'a> {
    /// Owning workspace.
    pub workspace_id: &'a str,
    /// Kind (`run.succeeded`, `gate.approved`, ...).
    pub kind: &'a str,
    /// Originating aggregate.
    pub aggregate_id: &'a str,
    /// Payload without sensitive content.
    pub payload: &'a serde_json::Value,
    /// Instant of the fact.
    pub occurred_at_ms: i64,
}

/// Wake subscription.
#[derive(Debug, Clone, Copy)]
pub struct WakeSubscription<'a> {
    /// Subscription workspace.
    pub workspace_id: &'a str,
    /// Woken automation.
    pub automation_id: &'a str,
    /// Coalescing key (e.g. `run.succeeded`).
    pub wake_key: &'a str,
    /// Debounce window.
    pub debounce_ms: i64,
}

/// Published event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishedEvent {
    /// Global sequence.
    pub seq: i64,
    /// Per-workspace sequence.
    pub workspace_seq: i64,
    /// `evt_...` id.
    pub event_id: String,
}

/// Pending wake claimed by the worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WakeClaim {
    /// `wk_...` id.
    pub wake_id: String,
    /// Workspace.
    pub workspace_id: String,
    /// Automation.
    pub automation_id: String,
    /// Coalescing key.
    pub wake_key: String,
    /// Latest preserved cursor.
    pub cursor_seq: i64,
    /// Number of coalesced events.
    pub count: i64,
}

/// Publishes an event and coalesces the subscription wakes.
pub fn publish(
    store: &mut ServerStore,
    event: EventInput<'_>,
    subscriptions: &[WakeSubscription<'_>],
) -> ServerResult<PublishedEvent> {
    let tx = store.transaction()?;
    let workspace_seq: i64 = tx.query_row(
        "SELECT COALESCE(MAX(workspace_seq), 0) + 1
             FROM automation_events WHERE workspace_id = ?1",
        [event.workspace_id],
        |row| row.get(0),
    )?;
    let event_id = new_id("evt_");
    let payload_json = serde_json::to_string(event.payload)?;
    tx.execute(
        "INSERT INTO automation_events(
            workspace_id, workspace_seq, event_id, kind, aggregate_id,
            payload_json, occurred_at_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        rusqlite::params![
            event.workspace_id,
            workspace_seq,
            event_id,
            event.kind,
            event.aggregate_id,
            payload_json,
            event.occurred_at_ms,
        ],
    )?;
    let seq: i64 = tx.last_insert_rowid();

    for subscription in subscriptions {
        if subscription.workspace_id != event.workspace_id {
            continue;
        }
        upsert_wake(&tx, subscription, workspace_seq, event.occurred_at_ms)?;
    }

    audit::append(
        &tx,
        AuditEntry {
            workspace_id: event.workspace_id,
            actor: "system:autonomy",
            action: "event.published",
            decision: AuditDecision::Observed,
            object_kind: "event",
            object_id: &event_id,
            reason_code: None,
            detail: &serde_json::json!({
                "kind": event.kind,
                "workspace_seq": workspace_seq,
                "wakes": subscriptions.len(),
            }),
            occurred_at_ms: event.occurred_at_ms,
        },
    )?;
    tx.commit()?;
    Ok(PublishedEvent {
        seq,
        workspace_seq,
        event_id,
    })
}

fn upsert_wake(
    tx: &Tx<'_>,
    subscription: &WakeSubscription<'_>,
    cursor_seq: i64,
    now_ms: i64,
) -> ServerResult<()> {
    let existing: Option<(String, i64, i64)> = tx
        .query_row(
            "SELECT wake_id, cursor_seq, available_at_ms
             FROM wake_requests
             WHERE workspace_id = ?1 AND automation_id = ?2 AND wake_key = ?3
               AND state = 'pending'",
            rusqlite::params![
                subscription.workspace_id,
                subscription.automation_id,
                subscription.wake_key,
            ],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    match existing {
        Some((wake_id, _cursor, available)) => {
            let available = available.min(now_ms.saturating_add(subscription.debounce_ms));
            tx.execute(
                "UPDATE wake_requests
                 SET cursor_seq = MAX(cursor_seq, ?2), count = count + 1,
                     available_at_ms = ?3, updated_at_ms = ?4
                 WHERE wake_id = ?1",
                rusqlite::params![wake_id, cursor_seq, available, now_ms],
            )?;
        }
        None => {
            let wake_id = new_id("wk_");
            tx.execute(
                "INSERT INTO wake_requests(
                    wake_id, workspace_id, automation_id, wake_key, cursor_seq,
                    count, state, available_at_ms, created_at_ms, updated_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, 1, 'pending', ?6, ?7, ?7)",
                rusqlite::params![
                    wake_id,
                    subscription.workspace_id,
                    subscription.automation_id,
                    subscription.wake_key,
                    cursor_seq,
                    now_ms.saturating_add(subscription.debounce_ms),
                    now_ms,
                ],
            )?;
        }
    }
    Ok(())
}

/// Claims due wakes.
pub fn claim_due(store: &mut ServerStore, now_ms: i64, limit: u32) -> ServerResult<Vec<WakeClaim>> {
    let tx = store.transaction()?;
    // A worker that crashed between claim and materialization returns the wake
    // to the queue; a committed wake is never lost by a crash.
    tx.execute(
        "UPDATE wake_requests SET state = 'pending', updated_at_ms = ?1
         WHERE state = 'claimed' AND updated_at_ms < ?2",
        rusqlite::params![now_ms, now_ms.saturating_sub(60_000)],
    )?;
    let mut statement = tx.prepare(
        "SELECT wake_id, workspace_id, automation_id, wake_key, cursor_seq, count
         FROM wake_requests
         WHERE state = 'pending' AND available_at_ms <= ?1
         ORDER BY available_at_ms, wake_id LIMIT ?2",
    )?;
    let rows = statement.query_map(rusqlite::params![now_ms, i64::from(limit)], |row| {
        Ok(WakeClaim {
            wake_id: row.get(0)?,
            workspace_id: row.get(1)?,
            automation_id: row.get(2)?,
            wake_key: row.get(3)?,
            cursor_seq: row.get(4)?,
            count: row.get(5)?,
        })
    })?;
    let claims = rows.collect::<Result<Vec<_>, _>>()?;
    drop(statement);
    for claim in &claims {
        tx.execute(
            "UPDATE wake_requests SET state = 'claimed', updated_at_ms = ?2
             WHERE wake_id = ?1 AND state = 'pending'",
            rusqlite::params![claim.wake_id, now_ms],
        )?;
    }
    tx.commit()?;
    Ok(claims)
}

/// Materializes wakes into work items and finishes them in the same
/// transaction.
pub fn materialize_due(
    store: &mut ServerStore,
    now_ms: i64,
    limit: u32,
) -> ServerResult<Vec<String>> {
    let claims = claim_due(store, now_ms, limit)?;
    if claims.is_empty() {
        return Ok(Vec::new());
    }
    let mut work_item_ids = Vec::with_capacity(claims.len());
    for claim in claims {
        let tx = store.transaction()?;
        let payload = serde_json::json!({
            "automation_id": &claim.automation_id,
            "source": "wake",
            "wake_key": &claim.wake_key,
            "cursor_seq": claim.cursor_seq,
            "coalesced_count": claim.count,
        });
        let outcome = queue::insert(
            &tx,
            NewWorkItem {
                workspace_id: &claim.workspace_id,
                automation_id: &claim.automation_id,
                kind: "wake",
                priority: 2,
                dedupe_key: &format!("wake:{id}", id = claim.wake_id),
                available_at_ms: now_ms,
                start_deadline_at_ms: Some(now_ms + 15 * 60_000),
                deadline_at_ms: Some(now_ms + 60 * 60_000),
                max_attempts: 3,
                payload: &payload,
                now_ms,
            },
        )?;
        tx.execute(
            "UPDATE wake_requests SET state = 'done', updated_at_ms = ?2
             WHERE wake_id = ?1 AND state = 'claimed'",
            rusqlite::params![claim.wake_id, now_ms],
        )?;
        audit::append(
            &tx,
            AuditEntry {
                workspace_id: &claim.workspace_id,
                actor: "system:autonomy",
                action: "wake.materialized",
                decision: AuditDecision::Accepted,
                object_kind: "wake",
                object_id: &claim.wake_id,
                reason_code: None,
                detail: &serde_json::json!({
                    "count": claim.count,
                    "cursor_seq": claim.cursor_seq,
                    "work_item_id": outcome.id(),
                }),
                occurred_at_ms: now_ms,
            },
        )?;
        tx.commit()?;
        work_item_ids.push(outcome.id().to_owned());
    }
    Ok(work_item_ids)
}

/// Workspace events after a cursor (read API).
pub fn events_after(
    connection: &Connection,
    workspace_id: &str,
    after_seq: i64,
    limit: u32,
) -> ServerResult<Vec<serde_json::Value>> {
    let mut statement = connection.prepare(
        "SELECT workspace_seq, event_id, kind, aggregate_id, payload_json, occurred_at_ms
         FROM automation_events
         WHERE workspace_id = ?1 AND workspace_seq > ?2
         ORDER BY workspace_seq ASC LIMIT ?3",
    )?;
    let rows = statement.query_map(
        rusqlite::params![workspace_id, after_seq, i64::from(limit)],
        |row| {
            let payload: String = row.get(4)?;
            Ok(serde_json::json!({
                "seq": row.get::<_, i64>(0)?,
                "event_id": row.get::<_, String>(1)?,
                "kind": row.get::<_, String>(2)?,
                "aggregate_id": row.get::<_, String>(3)?,
                "payload": serde_json::from_str::<serde_json::Value>(&payload)
                    .unwrap_or(serde_json::Value::Null),
                "occurred_at_ms": row.get::<_, i64>(5)?,
            }))
        },
    )?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(ServerError::from)
}

/// Minimum and maximum retained `workspace_seq` for a workspace.
pub fn retention_bounds(
    connection: &Connection,
    workspace_id: &str,
) -> ServerResult<(Option<i64>, Option<i64>)> {
    connection
        .query_row(
            "SELECT MIN(workspace_seq), MAX(workspace_seq)
             FROM automation_events
             WHERE workspace_id = ?1",
            [workspace_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(ServerError::from)
}

/// Workspace events for a specific aggregate (e.g. a run) after a cursor.
pub fn events_after_for_aggregate(
    connection: &Connection,
    workspace_id: &str,
    aggregate_id: &str,
    after_seq: i64,
    limit: u32,
) -> ServerResult<Vec<serde_json::Value>> {
    let mut statement = connection.prepare(
        "SELECT workspace_seq, event_id, kind, aggregate_id, payload_json, occurred_at_ms
         FROM automation_events
         WHERE workspace_id = ?1 AND aggregate_id = ?2 AND workspace_seq > ?3
         ORDER BY workspace_seq ASC LIMIT ?4",
    )?;
    let rows = statement.query_map(
        rusqlite::params![workspace_id, aggregate_id, after_seq, i64::from(limit)],
        |row| {
            let payload: String = row.get(4)?;
            Ok(serde_json::json!({
                "seq": row.get::<_, i64>(0)?,
                "event_id": row.get::<_, String>(1)?,
                "kind": row.get::<_, String>(2)?,
                "aggregate_id": row.get::<_, String>(3)?,
                "payload": serde_json::from_str::<serde_json::Value>(&payload)
                    .unwrap_or(serde_json::Value::Null),
                "occurred_at_ms": row.get::<_, i64>(5)?,
            }))
        },
    )?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(ServerError::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event<'a>(kind: &'a str, payload: &'a serde_json::Value) -> EventInput<'a> {
        EventInput {
            workspace_id: "ws",
            kind,
            aggregate_id: "run_1",
            payload,
            occurred_at_ms: 100,
        }
    }

    fn subscription<'a>(debounce_ms: i64) -> WakeSubscription<'a> {
        WakeSubscription {
            workspace_id: "ws",
            automation_id: "auto",
            wake_key: "run.succeeded",
            debounce_ms,
        }
    }

    #[test]
    fn coalescing_preserves_the_latest_cursor_and_count() {
        let mut store = crate::testing::open_store();
        let payload = serde_json::json!({"state": "succeeded"});
        let first = publish(
            &mut store,
            event("run.succeeded", &payload),
            &[subscription(0)],
        )
        .unwrap();
        let second = publish(
            &mut store,
            event("run.succeeded", &payload),
            &[subscription(0)],
        )
        .unwrap();
        assert!(second.workspace_seq > first.workspace_seq);
        let claims = claim_due(&mut store, 200, 10).unwrap();
        assert_eq!(claims.len(), 1);
        assert_eq!(claims[0].count, 2);
        assert_eq!(claims[0].cursor_seq, second.workspace_seq);
    }

    #[test]
    fn materializing_a_wake_creates_one_work_item() {
        let mut store = crate::testing::open_store();
        let payload = serde_json::json!({"state": "succeeded"});
        publish(
            &mut store,
            event("run.succeeded", &payload),
            &[subscription(0)],
        )
        .unwrap();
        let ids = materialize_due(&mut store, 200, 10).unwrap();
        assert_eq!(ids.len(), 1);
        assert_eq!(store.count(crate::store::Table::WorkItems).unwrap(), 1);
        assert!(materialize_due(&mut store, 201, 10).unwrap().is_empty());
    }

    #[test]
    fn debounce_holds_the_wake_until_the_window() {
        let mut store = crate::testing::open_store();
        let payload = serde_json::json!({"state": "succeeded"});
        publish(
            &mut store,
            event("run.succeeded", &payload),
            &[subscription(5_000)],
        )
        .unwrap();
        assert!(claim_due(&mut store, 100, 10).unwrap().is_empty());
        assert_eq!(claim_due(&mut store, 5_100, 10).unwrap().len(), 1);
    }

    #[test]
    fn events_are_ordered_per_workspace() {
        let mut store = crate::testing::open_store();
        let payload = serde_json::json!({"state": "succeeded"});
        let first = publish(&mut store, event("a", &payload), &[]).unwrap();
        let second = publish(&mut store, event("b", &payload), &[]).unwrap();
        let listed = events_after(store.connection(), "ws", 0, 10).unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0]["seq"], first.workspace_seq);
        assert_eq!(listed[1]["seq"], second.workspace_seq);
    }
}
