//! Durable delivery queue state machine.
//!
//! The queue is *at-most-once dispatch, at-least-once intent*: an item in
//! `unknown` is never automatically resent. Every transition is pure and
//! testable; the store persists exactly the same rules.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::chat::ids::{QueueItemId, SessionId};
use crate::chat::session::SessionState;
use crate::time::Timestamp;

/// Delivery item state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueueState {
    /// Created, not yet accepted into the queue.
    Created,
    /// Waiting for dispatch.
    Queued,
    /// Claimed by the dispatcher; may not have been written yet.
    Dispatching,
    /// Written to the adapter; awaiting confirmation.
    Dispatched,
    /// Delivery confirmed with evidence.
    Acked,
    /// Definitive failure before acceptance.
    Failed,
    /// The result of the write cannot be known.
    Unknown,
    /// Cancelled before dispatch or confirmed by the adapter.
    Cancelled,
}

impl QueueState {
    /// Word displayed in the queue.
    pub const fn word(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::Queued => "queued",
            Self::Dispatching => "sending",
            Self::Dispatched => "delivered",
            Self::Acked => "acked",
            Self::Failed => "failed",
            Self::Unknown => "unknown",
            Self::Cancelled => "cancelled",
        }
    }

    /// Finished item; never returns to `queued`.
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Acked | Self::Failed | Self::Cancelled)
    }

    /// The item may be in flight.
    pub const fn in_flight(self) -> bool {
        matches!(self, Self::Dispatching | Self::Dispatched)
    }

    /// Item that must never be dispatched automatically.
    pub const fn is_blocked_for_dispatch(self) -> bool {
        matches!(
            self,
            Self::Failed | Self::Cancelled | Self::Unknown | Self::Acked
        )
    }
}

/// Evidência que autoriza `acked`. Sem evidência não existe entrega confirmada.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AckEvidence {
    /// Como a confirmação foi observada.
    pub kind: AckKind,
    /// Stable source (adapter method, event, human).
    pub source: String,
    /// Observed value, already sanitized.
    pub observed: String,
    /// Delivery nonce, when the adapter correlates it.
    pub nonce: Option<String>,
    /// Instant of the observation.
    pub observed_at: Timestamp,
}

/// Origin of the delivery evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AckKind {
    /// The adapter confirmed the turn started.
    TurnStarted,
    /// The adapter confirmed the turn ended with the right nonce.
    TurnFinished,
    /// The process exited after the write.
    Exit,
    /// A human marked it delivered with a note.
    Human,
}

impl AckEvidence {
    /// The evidence only counts if the nonce is the item's, or if it is human.
    pub fn matches_nonce(&self, nonce: &str) -> bool {
        match self.kind {
            AckKind::Human => true,
            _ => self.nonce.as_deref() == Some(nonce),
        }
    }

    /// Human evidence requires a note from whoever decided.
    pub fn validate(&self) -> Result<(), QueueError> {
        if self.source.trim().is_empty() || self.observed.trim().is_empty() {
            return Err(QueueError::MissingEvidence);
        }
        if self.kind == AckKind::Human && self.source.trim().is_empty() {
            return Err(QueueError::MissingEvidence);
        }
        Ok(())
    }
}

/// Queue machine errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueError {
    /// Transition not allowed.
    InvalidTransition,
    /// `acked` without valid evidence.
    MissingEvidence,
    /// An item is already in flight in the session.
    AlreadyInFlight,
    /// The item is in a terminal state and cannot change.
    Terminal,
    /// The item does not belong to the given session.
    WrongSession,
}

impl std::fmt::Display for QueueError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::InvalidTransition => "invalid queue transition",
            Self::MissingEvidence => "delivery without evidence",
            Self::AlreadyInFlight => "an item is already in flight",
            Self::Terminal => "item is in a terminal state",
            Self::WrongSession => "item belongs to another session",
        })
    }
}

impl std::error::Error for QueueError {}

/// Delivery item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueItem {
    /// Durable id.
    pub id: QueueItemId,
    /// Owning session.
    pub session_id: SessionId,
    /// Sequence of the matching message.
    pub seq: u64,
    /// Current state.
    pub state: QueueState,
    /// Accepted body; immutable after submit.
    pub body: String,
    /// Dispatch attempts.
    pub dispatch_attempts: u32,
    /// Creation.
    pub created_at: Timestamp,
    /// Last change.
    pub updated_at: Timestamp,
    /// Instant of the accepted write.
    pub dispatched_at: Option<Timestamp>,
    /// Confirmation deadline.
    pub ack_deadline_at: Option<Timestamp>,
    /// Cancellation request, which is not a state.
    pub cancel_requested_at: Option<Timestamp>,
    /// Original item, on a human resend.
    pub retry_of: Option<QueueItemId>,
    /// Delivery evidence.
    pub ack_evidence: Option<AckEvidence>,
}

impl QueueItem {
    /// Whether this item can be claimed now.
    pub fn claimable(&self, session_state: SessionState) -> bool {
        self.state == QueueState::Queued && session_state.accepts_dispatch()
    }

    /// Applies a guarded transition.
    pub fn transition(&mut self, next: QueueState, now: Timestamp) -> Result<(), QueueError> {
        if self.state.is_terminal() && self.state != next {
            return Err(QueueError::Terminal);
        }
        if !may_transition(self.state, next) {
            return Err(QueueError::InvalidTransition);
        }
        if next == QueueState::Acked && self.ack_evidence.is_none() {
            return Err(QueueError::MissingEvidence);
        }
        self.state = next;
        self.updated_at = now;
        Ok(())
    }

    /// Whether the confirmation deadline has passed.
    pub fn ack_expired(&self, now: Timestamp) -> bool {
        self.state == QueueState::Dispatched
            && self.ack_deadline_at.is_some_and(|deadline| deadline <= now)
    }
}

/// Queue transition rules (plan section 6.2).
pub const fn may_transition(from: QueueState, to: QueueState) -> bool {
    use QueueState::{Acked, Cancelled, Created, Dispatched, Dispatching, Failed, Queued, Unknown};
    matches!(
        (from, to),
        (Created, Queued)
            | (Created, Cancelled)
            | (Queued, Dispatching)
            | (Queued, Cancelled)
            | (Queued, Failed)
            | (Dispatching, Dispatched)
            | (Dispatching, Failed)
            | (Dispatching, Unknown)
            | (Dispatching, Cancelled)
            | (Dispatched, Acked)
            | (Dispatched, Failed)
            | (Dispatched, Unknown)
            | (Dispatched, Cancelled)
            | (Unknown, Acked)
            | (Unknown, Failed)
    )
}

/// Why a session cannot dispatch right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DispatchBlock {
    /// Session paused, archived, or without a terminal.
    Session(SessionState),
    /// An item is already in flight.
    InFlight,
    /// Incompatible adapter.
    Adapter,
}

/// Dispatch guard: at most one item in flight per session.
pub fn dispatch_guard(session_state: SessionState, in_flight: usize) -> Result<(), DispatchBlock> {
    if !session_state.accepts_dispatch() {
        return Err(DispatchBlock::Session(session_state));
    }
    if in_flight > 0 {
        return Err(DispatchBlock::InFlight);
    }
    Ok(())
}

/// Invariant violation detected by the consistency check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueueViolation {
    /// More than one item in flight in the same session.
    MultipleInFlight,
    /// `acked` without evidence.
    AckWithoutEvidence,
    /// Repeated sequences.
    DuplicateSeq,
    /// Sequences out of ascending order.
    UnorderedSeq,
}

/// Validates I3, I4 and I6 for the items of a session.
pub fn validate_items(items: &[QueueItem]) -> Result<(), QueueViolation> {
    let mut in_flight = 0;
    let mut seen_seq = BTreeSet::new();
    let mut previous = 0;
    for item in items {
        if item.state.in_flight() {
            in_flight += 1;
        }
        if item.state == QueueState::Acked && item.ack_evidence.is_none() {
            return Err(QueueViolation::AckWithoutEvidence);
        }
        if !seen_seq.insert(item.seq) {
            return Err(QueueViolation::DuplicateSeq);
        }
        if item.seq < previous {
            return Err(QueueViolation::UnorderedSeq);
        }
        previous = item.seq;
    }
    if in_flight > 1 {
        return Err(QueueViolation::MultipleInFlight);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ulid::Ulid;

    fn item(state: QueueState, nonce: Option<&str>) -> QueueItem {
        QueueItem {
            id: QueueItemId::from_ulid(Ulid::new()),
            session_id: SessionId::from_ulid(Ulid::new()),
            seq: 1,
            state,
            body: "hello".into(),
            dispatch_attempts: 0,
            created_at: Timestamp::from_millis(0),
            updated_at: Timestamp::from_millis(0),
            dispatched_at: None,
            ack_deadline_at: None,
            cancel_requested_at: None,
            retry_of: None,
            ack_evidence: nonce.map(|nonce| AckEvidence {
                kind: AckKind::TurnStarted,
                source: "test".into(),
                observed: "started".into(),
                nonce: Some(nonce.into()),
                observed_at: Timestamp::from_millis(1),
            }),
        }
    }

    #[test]
    fn legal_transitions_match_plan() {
        assert!(may_transition(QueueState::Queued, QueueState::Dispatching));
        assert!(may_transition(
            QueueState::Dispatching,
            QueueState::Dispatched
        ));
        assert!(may_transition(QueueState::Dispatched, QueueState::Acked));
        assert!(may_transition(QueueState::Unknown, QueueState::Acked));
        assert!(!may_transition(QueueState::Acked, QueueState::Queued));
        assert!(!may_transition(QueueState::Failed, QueueState::Queued));
        assert!(!may_transition(QueueState::Unknown, QueueState::Queued));
        assert!(!may_transition(QueueState::Queued, QueueState::Acked));
        assert!(!may_transition(
            QueueState::Created,
            QueueState::Dispatching
        ));
    }

    #[test]
    fn acked_requires_evidence() {
        let mut queued = item(QueueState::Queued, None);
        queued
            .transition(QueueState::Dispatching, Timestamp::from_millis(1))
            .unwrap();
        queued
            .transition(QueueState::Dispatched, Timestamp::from_millis(2))
            .unwrap();
        assert_eq!(
            queued.transition(QueueState::Acked, Timestamp::from_millis(3)),
            Err(QueueError::MissingEvidence)
        );
        queued.ack_evidence = item(QueueState::Acked, Some("n1")).ack_evidence;
        assert!(
            queued
                .transition(QueueState::Acked, Timestamp::from_millis(3))
                .is_ok()
        );
    }

    #[test]
    fn evidence_requires_exact_nonce() {
        let evidence = item(QueueState::Acked, Some("n1")).ack_evidence.unwrap();
        assert!(evidence.matches_nonce("n1"));
        assert!(!evidence.matches_nonce("n2"));
        let mut human = evidence.clone();
        human.kind = AckKind::Human;
        assert!(human.matches_nonce("anything"));
    }

    #[test]
    fn guard_prevents_two_in_flight() {
        assert_eq!(dispatch_guard(SessionState::Ready, 0), Ok(()));
        assert_eq!(
            dispatch_guard(SessionState::Ready, 1),
            Err(DispatchBlock::InFlight)
        );
        assert_eq!(
            dispatch_guard(SessionState::Gate, 0),
            Err(DispatchBlock::Session(SessionState::Gate))
        );
    }

    #[test]
    fn invariants_detect_impossible_state() {
        let mut first = item(QueueState::Dispatched, Some("n1"));
        first.state = QueueState::Dispatched;
        let mut second = item(QueueState::Dispatching, Some("n2"));
        second.seq = 2;
        assert_eq!(
            validate_items(&[first, second]),
            Err(QueueViolation::MultipleInFlight)
        );

        let mut acked = item(QueueState::Acked, None);
        acked.state = QueueState::Acked;
        assert_eq!(
            validate_items(&[acked]),
            Err(QueueViolation::AckWithoutEvidence)
        );
    }
}
