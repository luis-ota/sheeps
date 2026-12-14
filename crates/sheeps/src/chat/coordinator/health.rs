//! Adapter health: one sweep updates every session's explicit connection state,
//! tracks `core_id` changes (invalidating bindings & cursors), and manages
//! reconnect exponential backoff.

use sheeps_core::chat::{AdapterHealth, TurnOutcome};
use sheeps_core::time::Timestamp;
use sheeps_store::chat_model::ChatConnection;

use super::ChatCoordinator;

/// Base reconnect backoff in milliseconds (doubles per attempt up to 30s).
pub(crate) const RECONNECT_BASE_MS: u64 = 1_000;
pub(crate) const RECONNECT_MAX_MS: u64 = 30_000;

impl ChatCoordinator {
    pub(crate) fn refresh_health(&mut self) {
        let sessions = match self.store.list_chat_sessions(&self.flock_id) {
            Ok(sessions) => sessions,
            Err(error) => {
                self.notice = Some(format!("sessions: {error}"));
                return;
            }
        };
        let health = self.adapter.health();
        let now = self.now();
        match health {
            AdapterHealth::Ready { core_id } => {
                self.reconnect_attempts = 0;
                self.next_reconnect_at = None;
                let core_changed = self
                    .last_core_id
                    .as_deref()
                    .is_some_and(|prev| prev != core_id);
                if core_changed {
                    let _ = self.handle_core_id_change(&core_id, now);
                } else {
                    self.notice = None;
                }
                self.last_core_id = Some(core_id.clone());
                let _ = self
                    .store
                    .set_event_cursor(self.session, &core_id, self.event_seq);

                for session in sessions {
                    if !core_changed && session.connection != ChatConnection::Ok {
                        let _ = self
                            .store
                            .set_chat_connection(session.id, ChatConnection::Ok, now);
                    }
                }
            }
            AdapterHealth::Unavailable { class, message } => {
                self.reconnect_attempts = self.reconnect_attempts.saturating_add(1);
                let shift = self.reconnect_attempts.saturating_sub(1).min(5);
                let backoff_ms = RECONNECT_BASE_MS
                    .saturating_mul(1u64 << shift)
                    .min(RECONNECT_MAX_MS);
                self.next_reconnect_at = Some(Timestamp::from_millis(
                    now.as_millis().saturating_add(backoff_ms),
                ));
                self.notice = Some(format!(
                    "adapter unavailable ({class:?}): {message}; retry in {}s",
                    backoff_ms / 1_000
                ));
                for session in sessions {
                    if session.connection != ChatConnection::Disconnected {
                        let _ = self.store.set_chat_connection(
                            session.id,
                            ChatConnection::Disconnected,
                            now,
                        );
                    }
                }
            }
        }
    }

    /// Handles a `core_id` change mid-session: invalidates `event_cursors` and
    /// `terminal_binding`s, marks open turns `unknown`, and freezes violating
    /// sessions without duplicate dispatches.
    pub(crate) fn handle_core_id_change(
        &mut self,
        new_core_id: &str,
        now: Timestamp,
    ) -> Result<(), String> {
        let _ = self
            .store
            .reconcile_chat_boot(Some(new_core_id), now)
            .map_err(|error| format!("boot reconcile on core_id change: {error}"))?;
        let sessions = self
            .store
            .list_chat_sessions(&self.flock_id)
            .map_err(|error| format!("sessions: {error}"))?;
        let previous = self.session;
        for session in sessions {
            if let Ok(Some(turn)) = self.store.running_chat_turn(session.id) {
                self.session = session.id;
                let _ =
                    self.finish_turn(turn.id, TurnOutcome::Unknown, None, Some("core_id_changed"));
            }
            let next_gen = session.terminal_generation.saturating_add(1);
            let _ = self.store.set_chat_binding(
                session.id,
                None,
                next_gen,
                ChatConnection::Disconnected,
                now,
            );
        }
        self.session = previous;
        self.event_seq = 0;
        self.notice = Some(
            "core restarted (core_id changed); bindings invalidated — resume session to continue"
                .to_owned(),
        );
        Ok(())
    }
}
