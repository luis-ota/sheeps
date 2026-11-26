//! Adapter health: one sweep updates every session's explicit connection state.

use sheeps_core::chat::AdapterHealth;
use sheeps_store::chat_model::ChatConnection;

use super::ChatCoordinator;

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
            AdapterHealth::Ready { .. } => {
                self.notice = None;
                for session in sessions {
                    // Readiness proves the adapter is reachable, not that the
                    // old terminal survived. Clearing `disconnected` lets the
                    // next dispatch call `ensure_terminal`, which either reuses
                    // a live terminal or creates a new one before writing.
                    // Without this, a lost terminal would absorb the session.
                    if session.connection != ChatConnection::Ok {
                        let _ = self
                            .store
                            .set_chat_connection(session.id, ChatConnection::Ok, now);
                    }
                }
            }
            AdapterHealth::Unavailable { class, message } => {
                self.notice = Some(format!("adapter unavailable ({class:?}): {message}"));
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
}
