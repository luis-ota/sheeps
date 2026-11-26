//! Bot chat domain: sessions, durable queue, turns, timeline and gates.
//!
//! Nothing here depends on SQLite, `hc`, Tokio or ratatui. The store persists
//! the same transitions and the binary does the composition. The core rule:
//! a durable message before dispatch, delivery confirmed by evidence, and
//! `unknown` always visible — never inferred from screen bytes.
//!
//! There is exactly one queue machine ([`queue`]) and one turn vocabulary
//! ([`turn`]); the store applies both instead of re-implementing them.

pub mod adapter;
pub mod flock;
pub mod gate;
pub mod ids;
pub mod policy;
pub mod queue;
pub mod session;
pub mod timeline;
pub mod turn;

pub use adapter::{
    AdapterError, AdapterErrorClass, AdapterHealth, AdapterObservation, ApprovalMode, Capabilities,
    ChatAdapter, DeliveryEnvelope, DeliveryReceipt, EnsureTerminalRequest, InterruptMode, Manifest,
    ManifestError, RequestedAction, StreamMode, TerminalBinding, TurnEndMode,
};
pub use flock::{flock_id_for_path, validate_flock_id};
pub use gate::{
    ActionCommand, ActionKind, ChatApproval, DecisionKey, DecisionScope, GateError, GateState,
    Grant, HumanActor, RiskClass, decision_key,
};
pub use ids::{
    AuditId, ChatApprovalId, ChatEventId, ChatIdError, GrantId, MessageId, PartId, QueueItemId,
    SessionId, TurnId,
};
pub use policy::{
    AdapterSupport, AllowReason, CommandRule, Fence, FencePolicy, FenceVerdict, PolicyOutcome,
    ResolvedProgram, TrustedExecutables,
};
pub use queue::{
    AckEvidence, AckKind, DispatchBlock, QueueError, QueueItem, QueueState, QueueViolation,
    dispatch_guard, may_transition, validate_items,
};
pub use session::{SessionState, StateInputs, derive_state};
pub use timeline::{ActionCard, ActionStatus, ArtifactRef, Origin, Part};
pub use turn::{Turn, TurnOutcome, TurnState};

#[cfg(test)]
mod vocabulary_tests {
    use super::*;

    /// The stored word and the serde representation must be the same string.
    macro_rules! assert_vocabulary {
        ($ty:ty, $($value:expr),* $(,)?) => {
            for value in [$($value),*] {
                let word = value.word();
                let json = serde_json::to_value(value).expect("enum serializes");
                assert_eq!(
                    json,
                    serde_json::Value::String(word.to_owned()),
                    "serde and word() diverged: {word}"
                );
                assert_eq!(<$ty>::from_word(word), Some(value), "from_word({word})");
            }
        };
    }

    #[test]
    fn vocabulary_is_canonical() {
        assert_vocabulary!(
            SessionState,
            SessionState::Ready,
            SessionState::Working,
            SessionState::Gate,
            SessionState::Queued,
            SessionState::Paused,
            SessionState::Disconnected,
            SessionState::Unknown,
            SessionState::Archived,
        );
        assert_vocabulary!(
            QueueState,
            QueueState::Created,
            QueueState::Queued,
            QueueState::Dispatching,
            QueueState::Dispatched,
            QueueState::Acked,
            QueueState::Failed,
            QueueState::Unknown,
            QueueState::Cancelled,
        );
        assert_vocabulary!(
            TurnState,
            TurnState::Pending,
            TurnState::Running,
            TurnState::WaitingHuman,
            TurnState::Succeeded,
            TurnState::Failed,
            TurnState::Cancelled,
            TurnState::Unknown,
        );
        assert_vocabulary!(
            TurnOutcome,
            TurnOutcome::Succeeded,
            TurnOutcome::Failed,
            TurnOutcome::Cancelled,
            TurnOutcome::Unknown,
        );
        assert_vocabulary!(
            GateState,
            GateState::Pending,
            GateState::Approved,
            GateState::Denied,
            GateState::Expired,
            GateState::Superseded,
            GateState::Cancelled,
        );
        assert_vocabulary!(
            DecisionScope,
            DecisionScope::Once,
            DecisionScope::Turn,
            DecisionScope::Flock,
        );
        assert_vocabulary!(
            RiskClass,
            RiskClass::Read,
            RiskClass::Write,
            RiskClass::Network,
            RiskClass::Execute,
            RiskClass::Destructive,
        );
        assert_vocabulary!(
            ActionKind,
            ActionKind::Push,
            ActionKind::Exec,
            ActionKind::Publish,
            ActionKind::Deploy,
            ActionKind::Delete,
            ActionKind::Grant,
            ActionKind::Other,
        );
        assert_vocabulary!(
            ActionStatus,
            ActionStatus::Running,
            ActionStatus::Ok,
            ActionStatus::Failed,
            ActionStatus::Cancelled,
            ActionStatus::Unknown,
        );
        assert_vocabulary!(
            AckKind,
            AckKind::TurnStarted,
            AckKind::TurnFinished,
            AckKind::Exit,
            AckKind::Human,
        );
    }

    #[test]
    fn labels_never_invent_stored_words() {
        assert_eq!(QueueState::Dispatched.word(), "dispatched");
        assert_eq!(QueueState::Dispatched.label(), "delivered");
        assert_eq!(QueueState::Dispatching.word(), "dispatching");
        assert_eq!(QueueState::Dispatching.label(), "sending");
    }
}
