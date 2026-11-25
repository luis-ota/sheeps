//! Session state derived from facts, never read from the terminal screen.
//!
//! The persisted column is only a cache: [`derive_state`] is the authority and
//! the precedence order is total. `disconnected` beats `queued` and `gate`
//! beats `working`, because a session without a terminal cannot deliver and a
//! gate holds the queue until the human decision.

use serde::{Deserialize, Serialize};

/// State word the human sees.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    /// Idle and ready to receive a message.
    Ready,
    /// A turn is in progress.
    Working,
    /// Waiting for a human decision in a gate.
    Gate,
    /// Idle, with queued items.
    Queued,
    /// Intentionally paused by the human; the queue holds.
    Paused,
    /// Adapter or terminal disappeared; the work did not continue.
    Disconnected,
    /// The adapter cannot confirm the state.
    Unknown,
    /// Out of the default list, recoverable.
    Archived,
}

impl SessionState {
    /// Displayed word, always lowercase. Also the canonical stored word.
    pub const fn word(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Working => "working",
            Self::Gate => "gate",
            Self::Queued => "queued",
            Self::Paused => "paused",
            Self::Disconnected => "disconnected",
            Self::Unknown => "unknown",
            Self::Archived => "archived",
        }
    }

    /// Parses the canonical stored word.
    pub fn from_word(raw: &str) -> Option<Self> {
        match raw {
            "ready" => Some(Self::Ready),
            "working" => Some(Self::Working),
            "gate" => Some(Self::Gate),
            "queued" => Some(Self::Queued),
            "paused" => Some(Self::Paused),
            "disconnected" => Some(Self::Disconnected),
            "unknown" => Some(Self::Unknown),
            "archived" => Some(Self::Archived),
            _ => None,
        }
    }

    /// Whether the session can accept a delivery right now.
    pub const fn accepts_dispatch(self) -> bool {
        matches!(self, Self::Ready | Self::Queued | Self::Unknown)
    }

    /// Whether the human can send without resolving a gate.
    pub const fn composer_blocked(self) -> Option<&'static str> {
        match self {
            Self::Gate => Some("resolve the gate"),
            Self::Disconnected => Some("adapter disconnected"),
            Self::Archived => Some("session archived"),
            Self::Paused => Some("session paused"),
            _ => None,
        }
    }
}

/// Facts that take part in the state derivation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StateInputs {
    /// `archived_at` is set.
    pub archived: bool,
    /// The human paused the session.
    pub paused: bool,
    /// A pending approval exists.
    pub gate_pending: bool,
    /// A turn in the `running` state exists.
    pub turn_running: bool,
    /// An item in `dispatching` exists.
    pub dispatching: bool,
    /// An item in `queued` exists.
    pub queued: bool,
    /// The terminal or adapter was lost.
    pub disconnected: bool,
    /// The adapter does not confirm the state.
    pub unconfirmable: bool,
}

/// Derives the state word. Total function, no I/O.
pub const fn derive_state(inputs: StateInputs) -> SessionState {
    if inputs.archived {
        return SessionState::Archived;
    }
    if inputs.gate_pending {
        return SessionState::Gate;
    }
    if inputs.turn_running || inputs.dispatching {
        return SessionState::Working;
    }
    if inputs.disconnected {
        return SessionState::Disconnected;
    }
    if inputs.paused {
        return SessionState::Paused;
    }
    if inputs.unconfirmable {
        return SessionState::Unknown;
    }
    if inputs.queued {
        return SessionState::Queued;
    }
    SessionState::Ready
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn precedence_is_total_and_explicit() {
        let all = StateInputs {
            archived: true,
            paused: true,
            gate_pending: true,
            turn_running: true,
            dispatching: true,
            queued: true,
            disconnected: true,
            unconfirmable: true,
        };
        assert_eq!(derive_state(all), SessionState::Archived);
        assert_eq!(
            derive_state(StateInputs {
                archived: false,
                ..all
            }),
            SessionState::Gate
        );
        assert_eq!(
            derive_state(StateInputs {
                archived: false,
                gate_pending: false,
                ..all
            }),
            SessionState::Working
        );
        assert_eq!(
            derive_state(StateInputs {
                turn_running: false,
                dispatching: false,
                ..StateInputs {
                    gate_pending: false,
                    queued: true,
                    disconnected: true,
                    ..StateInputs::default()
                }
            }),
            SessionState::Disconnected,
            "disconnected beats queued"
        );
        assert_eq!(
            derive_state(StateInputs {
                paused: true,
                ..StateInputs::default()
            }),
            SessionState::Paused
        );
        assert_eq!(
            derive_state(StateInputs {
                queued: true,
                ..StateInputs::default()
            }),
            SessionState::Queued
        );
        assert_eq!(
            derive_state(StateInputs {
                unconfirmable: true,
                ..StateInputs::default()
            }),
            SessionState::Unknown
        );
        assert_eq!(derive_state(StateInputs::default()), SessionState::Ready);
    }

    #[test]
    fn only_ready_queued_unknown_dispatch() {
        for state in [
            SessionState::Ready,
            SessionState::Working,
            SessionState::Gate,
            SessionState::Queued,
            SessionState::Paused,
            SessionState::Disconnected,
            SessionState::Unknown,
            SessionState::Archived,
        ] {
            assert_eq!(
                state.accepts_dispatch(),
                matches!(
                    state,
                    SessionState::Ready | SessionState::Queued | SessionState::Unknown
                ),
                "{state:?}"
            );
        }
    }

    #[test]
    fn words_are_lowercase() {
        for state in [
            SessionState::Ready,
            SessionState::Working,
            SessionState::Gate,
            SessionState::Queued,
            SessionState::Paused,
            SessionState::Disconnected,
            SessionState::Unknown,
            SessionState::Archived,
        ] {
            assert_eq!(state.word(), state.word().to_lowercase());
        }
    }
}
