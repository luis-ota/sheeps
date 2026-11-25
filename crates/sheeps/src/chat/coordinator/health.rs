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
                    // Adapter readiness only clears an unconfirmable state. A
                    // session marked disconnected lost its terminal, and only a
                    // successful dispatch can prove a new one exists.
                    if session.connection == ChatConnection::Unknown {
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
