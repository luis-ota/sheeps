//! Bot chat domain: sessions, durable queue, turns, timeline and gates.
//!
//! Nothing here depends on SQLite, `hc`, Tokio or ratatui. The store persists
//! the same transitions and the binary does the composition. The core rule:
//! a durable message before dispatch, delivery confirmed by evidence, and
//! `unknown` always visible — never inferred from screen bytes.

pub mod adapter;
pub mod engine;
pub mod gate;
pub mod ids;
pub mod policy;
pub mod queue;
pub mod session;
pub mod timeline;

pub use adapter::{
    AdapterError, AdapterErrorClass, AdapterHealth, ApprovalMode, Capabilities, ChatAdapter,
    DeliveryEnvelope, DeliveryReceipt, EnsureTerminalRequest, InterruptMode, Manifest,
    ManifestError, RequestedAction, StreamMode, TerminalBinding, TurnEndMode, TurnObservation,
};
pub use gate::{
    ActionCommand, ActionKind, ChatApproval, DecisionKey, DecisionScope, GateError, GateState,
    Grant, HumanActor, RiskClass, decision_key,
};
pub use ids::{
    AuditId, ChatApprovalId, ChatEventId, ChatIdError, GrantId, MessageId, PartId, QueueItemId,
    SessionId, TurnId,
};
pub use policy::{CommandRule, FencePolicy, PolicyOutcome};
pub use queue::{
    AckEvidence, AckKind, DispatchBlock, QueueError, QueueItem, QueueState, QueueViolation,
    dispatch_guard, may_transition, validate_items,
};
pub use session::{SessionState, StateInputs, derive_state};
pub use timeline::{
    ActionCard, ActionStatus, ArtifactRef, Origin, Part, TimelineMessage, TimelinePage,
    TurnSeparator,
};
