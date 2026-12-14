//! Boot and deadline reconciliation. Nothing in flight is provable at boot, so
//! it becomes `unknown` instead of being retried.

use sheeps_core::chat::{QueueItemId, TurnId, TurnState};
use sheeps_core::time::Timestamp;
use ulid::Ulid;

use super::chat_queue::{
    event, item_to_domain, load_item, load_turn, persist_item, refresh_state, transition_error,
};
use super::chat_support::{
    append_audit, ms, parse_queue_item, parse_session, parse_turn, refresh_session_state,
};
use super::chat_turn::close_turn;
use crate::StoreError;
use crate::chat_model::ChatReconcileReport;
use crate::writer::Store;

impl Store {
    /// Marks items whose ack deadline passed as `unknown`.
    pub fn expire_chat_deadlines(
        &mut self,
        now: Timestamp,
    ) -> Result<ChatReconcileReport, StoreError> {
        let transaction = self.transaction()?;
        let mut expired: Vec<(String, String)> = Vec::new();
        {
            let mut statement = transaction
                .prepare(
                    "SELECT id, session_id FROM queue_items WHERE state = 'dispatched'
                     AND ack_deadline_at_ms IS NOT NULL AND ack_deadline_at_ms <= ?1",
                )
                .map_err(StoreError::from_sqlite)?;
            let mut rows = statement
                .query([ms(now)])
                .map_err(StoreError::from_sqlite)?;
            while let Some(row) = rows.next().map_err(StoreError::from_sqlite)? {
                expired.push((row.get(0)?, row.get(1)?));
            }
        }
        let mut report = ChatReconcileReport::default();
        for (raw_item, raw_session) in expired {
            let item = parse_queue_item(&raw_item)?;
            let session = parse_session(&raw_session)?;
            let record = load_item(&transaction, item)?;
            let mut domain = item_to_domain(&record);
            if !domain.ack_expired(now) {
                continue;
            }
            domain.unknown(now).map_err(transition_error)?;
            persist_item(&transaction, &domain)?;
            if super::chat_turn::close_turn_for_item(
                &transaction,
                item,
                TurnState::Unknown,
                Some("ack_timeout"),
                now,
            )? {
                report.turns_unknown += 1;
            }
            event(
                &transaction,
                session,
                "queue.timeout",
                &serde_json::json!({ "queue_item_id": item.to_string() }),
                now,
            )?;
            append_audit(
                &transaction,
                format!("aud_{}", Ulid::new()),
                now,
                "system",
                None,
                "queue.unknown",
                &serde_json::json!({
                    "session_id": session.to_string(),
                    "queue_item_id": item.to_string(),
                    "class": "ack_timeout",
                }),
            )?;
            refresh_state(&transaction, session, now)?;
            report.items_unknown += 1;
            report.sessions_touched += 1;
        }
        transaction.commit()?;
        Ok(report)
    }

    /// Boot sweep: nothing in flight can be proven without evidence.
    pub fn reconcile_chat(&mut self, now: Timestamp) -> Result<ChatReconcileReport, StoreError> {
        let transaction = self.transaction()?;
        let mut in_flight: Vec<(String, String)> = Vec::new();
        {
            let mut statement = transaction
                .prepare(
                    "SELECT id, session_id FROM queue_items
                     WHERE state IN ('dispatching', 'dispatched')",
                )
                .map_err(StoreError::from_sqlite)?;
            let mut rows = statement.query([]).map_err(StoreError::from_sqlite)?;
            while let Some(row) = rows.next().map_err(StoreError::from_sqlite)? {
                in_flight.push((row.get(0)?, row.get(1)?));
            }
        }
        let mut report = ChatReconcileReport::default();
        for (raw_item, raw_session) in in_flight {
            let item: QueueItemId = parse_queue_item(&raw_item)?;
            let session = parse_session(&raw_session)?;
            let record = load_item(&transaction, item)?;
            let mut domain = item_to_domain(&record);
            if !domain.state.in_flight() {
                continue;
            }
            domain.unknown(now).map_err(transition_error)?;
            persist_item(&transaction, &domain)?;
            if super::chat_turn::close_turn_for_item(
                &transaction,
                item,
                TurnState::Unknown,
                Some("unproven"),
                now,
            )? {
                report.turns_unknown += 1;
            }
            event(
                &transaction,
                session,
                "reconcile.unknown",
                &serde_json::json!({ "queue_item_id": item.to_string() }),
                now,
            )?;
            append_audit(
                &transaction,
                format!("aud_{}", Ulid::new()),
                now,
                "system",
                None,
                "reconcile.unknown",
                &serde_json::json!({
                    "session_id": session.to_string(),
                    "queue_item_id": item.to_string(),
                }),
            )?;
            refresh_state(&transaction, session, now)?;
            report.items_unknown += 1;
            report.sessions_touched += 1;
        }
        // A turn can stay open after its item was already acked. At boot nothing
        // about it is provable either, so it becomes `unknown` instead of
        // blocking the session as `working` forever.
        let mut open_turns: Vec<(String, String)> = Vec::new();
        {
            let mut statement = transaction
                .prepare(
                    "SELECT id, session_id FROM turns
                     WHERE state IN ('pending', 'running', 'waiting_human')",
                )
                .map_err(StoreError::from_sqlite)?;
            let mut rows = statement.query([]).map_err(StoreError::from_sqlite)?;
            while let Some(row) = rows.next().map_err(StoreError::from_sqlite)? {
                open_turns.push((row.get(0)?, row.get(1)?));
            }
        }
        for (raw_turn, raw_session) in open_turns {
            let turn: TurnId = parse_turn(&raw_turn)?;
            let session = parse_session(&raw_session)?;
            let record = load_turn(&transaction, turn)?;
            if !record.state.is_open() {
                continue;
            }
            close_turn(
                &transaction,
                &record,
                TurnState::Unknown,
                Some("unproven"),
                now,
            )?;
            event(
                &transaction,
                session,
                "turn.unknown",
                &serde_json::json!({ "turn_id": turn.to_string() }),
                now,
            )?;
            append_audit(
                &transaction,
                format!("aud_{}", Ulid::new()),
                now,
                "system",
                None,
                "turn.unknown",
                &serde_json::json!({
                    "session_id": session.to_string(),
                    "turn_id": turn.to_string(),
                }),
            )?;
            refresh_state(&transaction, session, now)?;
            report.turns_unknown += 1;
        }
        // Gates of turns closed in an earlier boot can still be pending when
        // this sweep starts; cancel them so nothing decidable outlives its turn.
        super::chat_gates::cancel_orphaned_turn_gates(&transaction, now)?;
        // A lost terminal is not provable across a restart either. Reset the
        // stale `disconnected` fact to `unknown` so the health sweep can
        // confirm the adapter and dispatch can call `ensure_terminal` again.
        // Otherwise a single lost terminal would absorb the session forever.
        let mut disconnected: Vec<String> = Vec::new();
        {
            let mut statement = transaction
                .prepare("SELECT id FROM chat_sessions WHERE connection = 'disconnected'")
                .map_err(StoreError::from_sqlite)?;
            let mut rows = statement.query([]).map_err(StoreError::from_sqlite)?;
            while let Some(row) = rows.next().map_err(StoreError::from_sqlite)? {
                disconnected.push(row.get(0)?);
            }
        }
        for raw_session in disconnected {
            let session = parse_session(&raw_session)?;
            transaction.execute(
                "UPDATE chat_sessions SET connection = 'unknown', updated_at_ms = ?2
                 WHERE id = ?1",
                rusqlite::params![session.to_string(), ms(now)],
            )?;
            refresh_state(&transaction, session, now)?;
            append_audit(
                &transaction,
                format!("aud_{}", Ulid::new()),
                now,
                "system",
                None,
                "session.connection_reset",
                &serde_json::json!({
                    "session_id": session.to_string(),
                    "from": "disconnected",
                    "to": "unknown",
                    "reason": "boot reconcile",
                }),
            )?;
            report.sessions_touched += 1;
        }
        transaction.commit()?;
        Ok(report)
    }

    /// Full boot reconciliation: runs `reconcile_chat`, invalidates stale `core_id`
    /// event cursors, and checks invariants I1–I10 across all non-archived sessions,
    /// freezing any violating session as `unknown`.
    pub fn reconcile_chat_boot(
        &mut self,
        active_core_id: Option<&str>,
        now: Timestamp,
    ) -> Result<crate::chat_model::ChatBootReconcileReport, StoreError> {
        let base = self.reconcile_chat(now)?;
        let mut report = crate::chat_model::ChatBootReconcileReport {
            base,
            ..Default::default()
        };

        let transaction = self.transaction()?;

        // I8: Invalidate event_cursors belonging to a retired/previous core_id and
        // freeze those sessions as `unknown` until the new core confirms them.
        if let Some(core_id) = active_core_id {
            crate::validation::validate_text(core_id, "active_core_id", 200)?;
            let mut stale_sessions: Vec<String> = Vec::new();
            {
                let mut stmt = transaction
                    .prepare("SELECT session_id FROM event_cursors WHERE core_id <> ?1")
                    .map_err(StoreError::from_sqlite)?;
                let mut rows = stmt.query([core_id]).map_err(StoreError::from_sqlite)?;
                while let Some(row) = rows.next().map_err(StoreError::from_sqlite)? {
                    stale_sessions.push(row.get(0)?);
                }
            }
            for raw_session in stale_sessions {
                let session = parse_session(&raw_session)?;
                transaction.execute(
                    "UPDATE event_cursors SET core_id = ?2, last_core_seq = 0 WHERE session_id = ?1",
                    rusqlite::params![session.to_string(), core_id],
                )?;
                report.cursors_invalidated += 1;
                freeze_session_unknown(
                    &transaction,
                    session,
                    "I8:stale_core_id",
                    now,
                    &mut report,
                )?;
            }
        }

        // Check invariants I1–I10 across all non-archived sessions.
        let mut sessions: Vec<String> = Vec::new();
        {
            let mut stmt = transaction
                .prepare("SELECT id FROM chat_sessions WHERE archived_at_ms IS NULL")
                .map_err(StoreError::from_sqlite)?;
            let mut rows = stmt.query([]).map_err(StoreError::from_sqlite)?;
            while let Some(row) = rows.next().map_err(StoreError::from_sqlite)? {
                sessions.push(row.get(0)?);
            }
        }

        for raw_session in sessions {
            let session = parse_session(&raw_session)?;
            if let Some(code) = check_session_invariants(&transaction, session)? {
                report.violations_detected += 1;
                freeze_session_unknown(&transaction, session, code, now, &mut report)?;
            }
        }

        transaction.commit()?;
        Ok(report)
    }
}

fn freeze_session_unknown(
    transaction: &rusqlite::Transaction<'_>,
    session: sheeps_core::chat::SessionId,
    reason: &str,
    now: Timestamp,
    report: &mut crate::chat_model::ChatBootReconcileReport,
) -> Result<(), StoreError> {
    let (state, archived): (String, Option<i64>) = transaction.query_row(
        "SELECT state, archived_at_ms FROM chat_sessions WHERE id = ?1",
        [session.to_string()],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if archived.is_some() {
        return Ok(());
    }
    transaction.execute(
        "UPDATE chat_sessions SET connection = 'unknown', updated_at_ms = ?2 WHERE id = ?1",
        rusqlite::params![session.to_string(), ms(now)],
    )?;
    let new_state = refresh_session_state(transaction, session, now)?;
    if state != "unknown" && new_state == sheeps_core::chat::SessionState::Unknown {
        report.sessions_frozen_unknown += 1;
    } else if new_state == sheeps_core::chat::SessionState::Unknown {
        report.sessions_frozen_unknown += 1;
    }
    event(
        transaction,
        session,
        "reconcile.invariant_violation",
        &serde_json::json!({ "reason": reason }),
        now,
    )?;
    append_audit(
        transaction,
        format!("aud_{}", Ulid::new()),
        now,
        "system",
        None,
        "reconcile.freeze_unknown",
        &serde_json::json!({
            "session_id": session.to_string(),
            "reason": reason,
        }),
    )?;
    Ok(())
}

fn check_session_invariants(
    transaction: &rusqlite::Transaction<'_>,
    session: sheeps_core::chat::SessionId,
) -> Result<Option<&'static str>, StoreError> {
    let sid = session.to_string();
    let (state, paused, connection, last_seq): (String, i64, String, i64) = transaction.query_row(
        "SELECT state, paused, connection, last_seq FROM chat_sessions WHERE id = ?1",
        [&sid],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    )?;
    let open_turns: i64 = transaction.query_row(
        "SELECT count(*) FROM turns WHERE session_id = ?1 AND state IN ('pending', 'running', 'waiting_human')",
        [&sid],
        |row| row.get(0),
    )?;
    let inflight_items: i64 = transaction.query_row(
        "SELECT count(*) FROM queue_items WHERE session_id = ?1 AND state IN ('dispatching', 'dispatched')",
        [&sid],
        |row| row.get(0),
    )?;
    let queued_items: i64 = transaction.query_row(
        "SELECT count(*) FROM queue_items WHERE session_id = ?1 AND state = 'queued'",
        [&sid],
        |row| row.get(0),
    )?;
    let pending_gates: i64 = transaction.query_row(
        "SELECT count(*) FROM chat_approvals WHERE session_id = ?1 AND state = 'pending'",
        [&sid],
        |row| row.get(0),
    )?;
    let max_msg_seq: i64 = transaction.query_row(
        "SELECT COALESCE(MAX(seq), 0) FROM messages WHERE session_id = ?1",
        [&sid],
        |row| row.get(0),
    )?;

    // I1: At most 1 open turn per session, and no open turn if paused.
    if open_turns > 1 || (open_turns > 0 && paused != 0) {
        return Ok(Some("I1:open_turn_conflict"));
    }
    // I2: At most 1 in-flight queue item per session.
    if inflight_items > 1 {
        return Ok(Some("I2:inflight_item_conflict"));
    }
    // I3: Dispatched item missing dispatched_at_ms.
    let bad_dispatched: i64 = transaction.query_row(
        "SELECT count(*) FROM queue_items WHERE session_id = ?1 AND state = 'dispatched' AND dispatched_at_ms IS NULL",
        [&sid],
        |row| row.get(0),
    )?;
    if bad_dispatched > 0 {
        return Ok(Some("I3:dispatched_missing_timestamp"));
    }
    // I4: Acked item missing ack_evidence_json.
    let bad_acked: i64 = transaction.query_row(
        "SELECT count(*) FROM queue_items WHERE session_id = ?1 AND state = 'acked' AND ack_evidence_json IS NULL",
        [&sid],
        |row| row.get(0),
    )?;
    if bad_acked > 0 {
        return Ok(Some("I4:acked_missing_evidence"));
    }
    // I5: Queued item with dispatched_at_ms set.
    let bad_queued: i64 = transaction.query_row(
        "SELECT count(*) FROM queue_items WHERE session_id = ?1 AND state = 'queued' AND dispatched_at_ms IS NOT NULL",
        [&sid],
        |row| row.get(0),
    )?;
    if bad_queued > 0 {
        return Ok(Some("I5:queued_has_dispatched_at"));
    }
    // I6: Open turn linked to a terminal/unknown queue item.
    let orphan_turn: i64 = transaction.query_row(
        "SELECT count(*) FROM turns t
         LEFT JOIN queue_items q ON q.id = t.queue_item_id
         WHERE t.session_id = ?1
           AND t.state IN ('pending', 'running', 'waiting_human')
           AND (q.id IS NULL OR q.state IN ('failed', 'cancelled', 'unknown'))",
        [&sid],
        |row| row.get(0),
    )?;
    if orphan_turn > 0 {
        return Ok(Some("I6:open_turn_terminal_item"));
    }
    // I7: Session state matches underlying rows.
    if (state == "working" && open_turns == 0)
        || (state == "gate" && pending_gates == 0)
        || (state == "queued" && queued_items == 0)
        || (state == "ready"
            && (open_turns > 0 || pending_gates > 0 || queued_items > 0 || paused != 0))
    {
        return Ok(Some("I7:derived_state_mismatch"));
    }
    // I9: Pending approval whose turn is closed.
    let orphan_gate: i64 = transaction.query_row(
        "SELECT count(*) FROM chat_approvals a
         JOIN turns t ON t.id = a.turn_id
         WHERE a.session_id = ?1 AND a.state = 'pending'
           AND t.state NOT IN ('pending', 'running', 'waiting_human')",
        [&sid],
        |row| row.get(0),
    )?;
    if orphan_gate > 0 {
        return Ok(Some("I9:pending_gate_closed_turn"));
    }
    // I10: Disconnected connection or last_seq behind messages.
    if connection == "disconnected" || last_seq < max_msg_seq {
        return Ok(Some("I10:connection_or_seq_mismatch"));
    }
    Ok(None)
}
