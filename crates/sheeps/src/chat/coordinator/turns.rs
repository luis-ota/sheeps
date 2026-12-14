//! Turn polling: the adapter observation is the only source of a turn state.

use sheeps_core::chat::{AdapterObservation, TurnId, TurnOutcome, TurnState};
use sheeps_core::time::Timestamp;
use sheeps_store::chat_model::ChatConnection;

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
                // Without a binding there is no terminal to observe; nothing
                // about the open turn is provable anymore.
                None => AdapterObservation::Lost,
            };
            let timed_out = turn.started_at.is_some_and(|started| {
                now.as_millis().saturating_sub(started.as_millis()) > TURN_TIMEOUT_MS
            });
            let previous_session = self.session;
            self.session = session.id;
            let result = match observation {
                AdapterObservation::State(TurnState::Succeeded) => {
                    self.finish_turn(turn.id, TurnOutcome::Succeeded, None, None)
                }
                AdapterObservation::State(TurnState::Failed) => {
                    self.finish_turn(turn.id, TurnOutcome::Failed, None, Some("adapter_failed"))
                }
                AdapterObservation::State(TurnState::Cancelled) => {
                    self.finish_turn(turn.id, TurnOutcome::Cancelled, None, None)
                }
                AdapterObservation::State(TurnState::WaitingHuman) => {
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
                AdapterObservation::State(
                    TurnState::Running | TurnState::Unknown | TurnState::Pending,
                ) if timed_out => {
                    self.finish_turn(turn.id, TurnOutcome::Unknown, None, Some("turn_timeout"))
                }
                AdapterObservation::State(
                    TurnState::Running | TurnState::Unknown | TurnState::Pending,
                ) => {
                    // An ack deadline confirms nothing; it only avoids inventing.
                    Ok(())
                }
                // The process ended. The code is recorded as evidence, never
                // translated into success or failure, and the session is gone.
                AdapterObservation::Exited { code } => {
                    self.disconnect(session.id, now).and_then(|()| {
                        self.finish_turn(turn.id, TurnOutcome::Unknown, code, Some("process_exit"))
                    })
                }
                // The terminal or the observation channel is gone; the turn
                // closes now instead of waiting for a deadline.
                AdapterObservation::Lost => self.disconnect(session.id, now).and_then(|()| {
                    self.finish_turn(turn.id, TurnOutcome::Unknown, None, Some("terminal_lost"))
                }),
            };
            self.session = previous_session;
            result?;
        }
        Ok(())
    }

    fn disconnect(
        &mut self,
        session: sheeps_core::chat::SessionId,
        now: Timestamp,
    ) -> Result<(), String> {
        self.store
            .set_chat_connection(session, ChatConnection::Disconnected, now)
            .map(|_| ())
            .map_err(|error| format!("connection: {error}"))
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
        if outcome == TurnOutcome::Failed
            && let Ok(page) = self.store.chat_timeline_latest(self.session, 20)
            && let Some(last_text) = page
                .messages
                .iter()
                .rev()
                .flat_map(|message| message.parts.iter())
                .find_map(|part| match &part.part {
                    sheeps_core::chat::Part::Text { text, .. }
                    | sheeps_core::chat::Part::System { text } => Some(text.as_str()),
                    _ => None,
                })
        {
            let _ = self.observe_limit_text(last_text, None);
        }
        // Best-effort turn log capture and episode sealing.
        let _ = self.capture_log(200, &[]);
        let _ = self.record_and_seal_turn_episode(
            turn,
            outcome,
            &format!("chat turn {turn}"),
            Vec::new(),
            error_class.map(|c| vec![c.to_owned()]).unwrap_or_default(),
        );
        self.system_message(text, Some(turn))
    }
}
