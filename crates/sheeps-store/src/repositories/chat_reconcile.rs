//! Boot and deadline reconciliation. Nothing in flight is provable at boot, so
//! it becomes `unknown` instead of being retried.

use sheeps_core::chat::{QueueItemId, TurnId, TurnState};
use sheeps_core::time::Timestamp;
use ulid::Ulid;

use super::chat_queue::{
    event, item_to_domain, load_item, load_turn, persist_item, refresh_state, transition_error,
};
use super::chat_support::{append_audit, ms, parse_queue_item, parse_session, parse_turn};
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
}
