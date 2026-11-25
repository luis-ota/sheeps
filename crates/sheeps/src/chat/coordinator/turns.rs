//! Turn polling: the adapter observation is the only source of a turn state.

use sheeps_core::chat::{TurnId, TurnOutcome, TurnState};
use sheeps_core::time::Timestamp;

use super::{ChatCoordinator, TURN_TIMEOUT_MS};

impl ChatCoordinator {
    pub(crate) fn poll_turns(&mut self, now: Timestamp) -> Result<(), String> {
        let sessions = self
            .store
            .list_chat_sessions(&self.flock_id)
            .map_err(|error| format!("sessions: {error}"))?;
        for session in sessions {
            let Some(turn) = self
                .store
                .running_chat_turn(session.id)
                .map_err(|error| format!("turn: {error}"))?
            else {
                continue;
            };
            let binding = session
                .terminal_binding
                .as_ref()
                .and_then(|value| serde_json::from_value(value.clone()).ok());
            let observation = match binding {
                Some(binding) => self.adapter.observe(&binding, &turn.nonce),
                None => TurnState::Unknown,
            };
            let timed_out = turn.started_at.is_some_and(|started| {
                now.as_millis().saturating_sub(started.as_millis()) > TURN_TIMEOUT_MS
            });
            let previous_session = self.session;
            self.session = session.id;
            let result = match observation {
                TurnState::Succeeded => {
                    self.finish_turn(turn.id, TurnOutcome::Succeeded, None, None)
                }
                TurnState::Failed => {
                    self.finish_turn(turn.id, TurnOutcome::Failed, None, Some("adapter_failed"))
                }
                TurnState::Cancelled => {
                    self.finish_turn(turn.id, TurnOutcome::Cancelled, None, None)
                }
                TurnState::WaitingHuman => {
                    if self.waiting_notified.insert(turn.id) {
                        match self.store.mark_chat_turn_waiting(turn.id, now) {
                            Ok(()) => self.system_message(
                                "waiting for you in the terminal; attach to answer",
                                Some(turn.id),
                            ),
                            Err(error) => Err(format!("waiting turn: {error}")),
                        }
                    } else {
                        Ok(())
                    }
                }
                TurnState::Running | TurnState::Unknown | TurnState::Pending if timed_out => {
                    self.finish_turn(turn.id, TurnOutcome::Unknown, None, Some("turn_timeout"))
                }
                TurnState::Running | TurnState::Unknown | TurnState::Pending => {
                    // An ack deadline confirms nothing; it only avoids inventing.
                    Ok(())
                }
            };
            self.session = previous_session;
            result?;
        }
        Ok(())
    }

    pub(crate) fn finish_turn(
        &mut self,
        turn: TurnId,
        outcome: TurnOutcome,
        exit_code: Option<i32>,
        error_class: Option<&'static str>,
    ) -> Result<(), String> {
        let now = self.now();
        self.store
            .finish_chat_turn(turn, outcome, exit_code, error_class, now)
            .map_err(|error| format!("finish turn: {error}"))?;
        let text = match outcome {
            TurnOutcome::Succeeded => "turn completed by the adapter",
            TurnOutcome::Failed => "turn failed by the adapter",
            TurnOutcome::Cancelled => "turn cancelled",
            TurnOutcome::Unknown => "turn outcome unknown; the adapter did not confirm completion",
        };
        self.system_message(text, Some(turn))
    }
}
