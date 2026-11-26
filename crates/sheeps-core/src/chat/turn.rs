//! Turns: one accepted delivery and everything the sheep did in response.
//!
//! A turn has exactly one state vocabulary. The adapter reports a state; the
//! store persists the same enum. An exit code is evidence, never a verdict, so
//! it is not a state and cannot turn silence into success.

use serde::{Deserialize, Serialize};

use crate::chat::ids::{MessageId, QueueItemId, SessionId, TurnId};
use crate::chat::queue::AckEvidence;
use crate::time::Timestamp;

/// Lifecycle of a turn. `waiting_human` means the sheep asked in its own
/// terminal; the human still owes an answer there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnState {
    /// The delivery was recorded but the adapter has not confirmed the start.
    Pending,
    /// The adapter confirmed the turn is running.
    Running,
    /// The sheep is blocked on a human in its own terminal.
    WaitingHuman,
    /// The adapter declared success.
    Succeeded,
    /// The adapter declared failure.
    Failed,
    /// Evidence confirmed the turn was cancelled.
    Cancelled,
    /// The adapter cannot confirm the outcome.
    Unknown,
}

impl TurnState {
    /// Canonical stored word; also the serde representation.
    pub const fn word(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::WaitingHuman => "waiting_human",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Unknown => "unknown",
        }
    }

    /// Parses the canonical stored word.
    pub fn from_word(raw: &str) -> Option<Self> {
        match raw {
            "pending" => Some(Self::Pending),
            "running" => Some(Self::Running),
            "waiting_human" => Some(Self::WaitingHuman),
            "succeeded" => Some(Self::Succeeded),
            "failed" => Some(Self::Failed),
            "cancelled" => Some(Self::Cancelled),
            "unknown" => Some(Self::Unknown),
            _ => None,
        }
    }

    /// A turn that can still change state.
    pub const fn is_open(self) -> bool {
        matches!(self, Self::Pending | Self::Running | Self::WaitingHuman)
    }

    /// A turn that already has a final state.
    pub const fn is_terminal(self) -> bool {
        !self.is_open()
    }

    /// Displayed word; identical to the stored word so logs and UI agree.
    pub const fn label(self) -> &'static str {
        self.word()
    }
}

/// Declared ending of a turn: what the adapter asserted, not what the store
/// inferred.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnOutcome {
    /// The adapter declared success.
    Succeeded,
    /// The adapter declared failure.
    Failed,
    /// Cancellation with evidence.
    Cancelled,
    /// The adapter could not confirm the outcome.
    Unknown,
}

impl TurnOutcome {
    /// Canonical stored word; also the serde representation.
    pub const fn word(self) -> &'static str {
        match self {
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Unknown => "unknown",
        }
    }

    /// Parses the canonical stored word.
    pub fn from_word(raw: &str) -> Option<Self> {
        match raw {
            "succeeded" => Some(Self::Succeeded),
            "failed" => Some(Self::Failed),
            "cancelled" => Some(Self::Cancelled),
            "unknown" => Some(Self::Unknown),
            _ => None,
        }
    }

    /// Final state implied by this declared outcome.
    pub const fn final_state(self) -> TurnState {
        match self {
            Self::Succeeded => TurnState::Succeeded,
            Self::Failed => TurnState::Failed,
            Self::Cancelled => TurnState::Cancelled,
            Self::Unknown => TurnState::Unknown,
        }
    }
}

/// A persisted turn, created when an item is dispatched with a nonce.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Turn {
    /// Durable identity.
    pub id: TurnId,
    /// Owning session.
    pub session_id: SessionId,
    /// Message that requested the work.
    pub request_message_id: MessageId,
    /// Queue item that carried the request.
    pub queue_item_id: QueueItemId,
    /// Dispatch attempt for this queue item.
    pub attempt: u32,
    /// Current state.
    pub state: TurnState,
    /// Delivery nonce correlated with the adapter.
    pub nonce: String,
    /// Start confirmation.
    pub started_at: Option<Timestamp>,
    /// Final observation.
    pub ended_at: Option<Timestamp>,
    /// Exit code, when the adapter reported one. Never a success proof.
    pub exit_code: Option<i32>,
    /// Stable error class, when the turn ended abnormally.
    pub error_class: Option<String>,
    /// Delivery evidence that opened the turn.
    pub ack_evidence: Option<AckEvidence>,
    /// Creation instant.
    pub created_at: Timestamp,
}

impl Turn {
    /// Builds a `pending` turn for a dispatch that was just recorded.
    pub fn pending(
        id: TurnId,
        session_id: SessionId,
        request_message_id: MessageId,
        queue_item_id: QueueItemId,
        attempt: u32,
        nonce: impl Into<String>,
        created_at: Timestamp,
    ) -> Self {
        Self {
            id,
            session_id,
            request_message_id,
            queue_item_id,
            attempt,
            state: TurnState::Pending,
            nonce: nonce.into(),
            started_at: None,
            ended_at: None,
            exit_code: None,
            error_class: None,
            ack_evidence: None,
            created_at,
        }
    }

    /// Whether the turn can still receive a final state.
    pub const fn is_open(&self) -> bool {
        self.state.is_open()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_states_are_explicit() {
        for state in [
            TurnState::Pending,
            TurnState::Running,
            TurnState::WaitingHuman,
            TurnState::Succeeded,
            TurnState::Failed,
            TurnState::Cancelled,
            TurnState::Unknown,
        ] {
            assert_eq!(state.is_open(), !state.is_terminal());
            assert_eq!(state.label(), state.word());
            assert_eq!(TurnState::from_word(state.word()), Some(state));
        }
    }

    #[test]
    fn outcomes_map_to_final_states() {
        assert_eq!(TurnOutcome::Succeeded.final_state(), TurnState::Succeeded);
        assert_eq!(TurnOutcome::Failed.final_state(), TurnState::Failed);
        assert_eq!(TurnOutcome::Cancelled.final_state(), TurnState::Cancelled);
        assert_eq!(TurnOutcome::Unknown.final_state(), TurnState::Unknown);
        for outcome in [
            TurnOutcome::Succeeded,
            TurnOutcome::Failed,
            TurnOutcome::Cancelled,
            TurnOutcome::Unknown,
        ] {
            assert_eq!(TurnOutcome::from_word(outcome.word()), Some(outcome));
            assert!(outcome.final_state().is_terminal());
        }
    }
}
