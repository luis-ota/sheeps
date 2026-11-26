//! Turns: open-turn queries and closing with a declared outcome.

use sheeps_core::chat::{Turn, TurnId, TurnOutcome, TurnState};
use sheeps_core::time::Timestamp;
use ulid::Ulid;

use super::chat_queue::{event, load_turn, refresh_state, turn_for_item};
use super::chat_support::{TURN_COLUMNS, append_audit, ms};
use crate::StoreError;
use crate::writer::Store;

/// Closes an open turn. The caller must have loaded the turn in this
/// transaction so a stale open state is never overwritten.
pub(crate) fn close_turn(
    transaction: &rusqlite::Transaction<'_>,
    turn: &Turn,
    state: TurnState,
    error_class: Option<&str>,
    now: Timestamp,
) -> Result<(), StoreError> {
    if !turn.state.is_open() {
        return Err(StoreError::Conflict("turn is already closed".to_owned()));
    }
    if !state.is_terminal() {
        return Err(StoreError::InvalidValue(
            "a turn only closes with a final state".to_owned(),
        ));
    }
    transaction.execute(
        "UPDATE turns SET state = ?2, ended_at_ms = ?3, error_class = COALESCE(?4, error_class)
         WHERE id = ?1 AND state IN ('pending', 'running', 'waiting_human')",
        rusqlite::params![turn.id.to_string(), state.word(), ms(now), error_class],
    )?;
    // A gate belongs to the turn that asked for the action. Once that turn is
    // closed the human can no longer authorize it, so it is cancelled instead
    // of staying visible and decidable.
    super::chat_gates::cancel_pending_gates_for_turn(transaction, turn.id, now)?;
    // A decision made for this turn cannot authorize work after it closes.
    // Revoke unused single-attempt and turn-scoped grants in the same commit.
    super::chat_gates::revoke_turn_grants(transaction, turn.id, now)?;
    Ok(())
}

impl Store {
    /// Open turn of the session, if any.
    pub fn running_chat_turn(
        &mut self,
        session: sheeps_core::chat::SessionId,
    ) -> Result<Option<Turn>, StoreError> {
        let sql = format!(
            "SELECT {TURN_COLUMNS} FROM turns WHERE session_id = ?1
             AND state IN ('pending', 'running', 'waiting_human')
             ORDER BY created_at_ms DESC LIMIT 1"
        );
        super::find_optional(
            self.connection(),
            &sql,
            &[&session.to_string()],
            super::chat_support::map_turn,
        )
    }

    /// Turn by id.
    pub fn chat_turn(&mut self, turn: TurnId) -> Result<Turn, StoreError> {
        load_turn(self.connection(), turn)
    }

    /// Records that the sheep is waiting for the human in its own terminal.
    pub fn mark_chat_turn_waiting(
        &mut self,
        turn: TurnId,
        now: Timestamp,
    ) -> Result<(), StoreError> {
        let transaction = self.transaction()?;
        let current = load_turn(&transaction, turn)?;
        if !current.state.is_open() {
            return Err(StoreError::Conflict("turn is already closed".to_owned()));
        }
        transaction.execute(
            "UPDATE turns SET state = ?2
             WHERE id = ?1 AND state IN ('pending', 'running', 'waiting_human')",
            rusqlite::params![turn.to_string(), TurnState::WaitingHuman.word()],
        )?;
        refresh_state(&transaction, current.session_id, now)?;
        transaction.commit()?;
        Ok(())
    }

    /// Closes a turn with a declared outcome.
    pub fn finish_chat_turn(
        &mut self,
        turn: TurnId,
        outcome: TurnOutcome,
        exit_code: Option<i32>,
        error_class: Option<&str>,
        now: Timestamp,
    ) -> Result<Turn, StoreError> {
        let final_state = outcome.final_state();
        let transaction = self.transaction()?;
        let current = load_turn(&transaction, turn)?;
        close_turn(&transaction, &current, final_state, error_class, now)?;
        transaction.execute(
            "UPDATE turns SET exit_code = ?2 WHERE id = ?1",
            rusqlite::params![turn.to_string(), exit_code],
        )?;
        event(
            &transaction,
            current.session_id,
            "turn.finished",
            &serde_json::json!({
                "turn_id": turn.to_string(),
                "outcome": outcome.word(),
                "exit_code": exit_code,
            }),
            now,
        )?;
        append_audit(
            &transaction,
            format!("aud_{}", Ulid::new()),
            now,
            "system",
            None,
            "turn.finished",
            &serde_json::json!({
                "session_id": current.session_id.to_string(),
                "turn_id": turn.to_string(),
                "outcome": outcome.word(),
            }),
        )?;
        refresh_state(&transaction, current.session_id, now)?;
        transaction.commit()?;
        load_turn(self.connection(), turn)
    }
}

/// Closes the open turn attached to an item, when it exists.
pub(crate) fn close_turn_for_item(
    transaction: &rusqlite::Transaction<'_>,
    item: sheeps_core::chat::QueueItemId,
    state: TurnState,
    error_class: Option<&str>,
    now: Timestamp,
) -> Result<bool, StoreError> {
    if let Some(turn) = turn_for_item(transaction, item)? {
        if turn.state.is_open() {
            close_turn(transaction, &turn, state, error_class, now)?;
            return Ok(true);
        }
    }
    Ok(false)
}
