//! Durable delivery queue state machine.
//!
//! The queue is *at-most-once dispatch, at-least-once intent*: an item in
//! `unknown` is never automatically resent. This module is the only queue
//! machine in the workspace; the store loads a [`QueueItem`], applies one of
//! these transitions and persists the result.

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
    /// Canonical stored word; also the serde representation.
    pub const fn word(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::Queued => "queued",
            Self::Dispatching => "dispatching",
            Self::Dispatched => "dispatched",
            Self::Acked => "acked",
            Self::Failed => "failed",
            Self::Unknown => "unknown",
            Self::Cancelled => "cancelled",
        }
    }

    /// Parses the canonical stored word.
    pub fn from_word(raw: &str) -> Option<Self> {
        match raw {
            "created" => Some(Self::Created),
            "queued" => Some(Self::Queued),
            "dispatching" => Some(Self::Dispatching),
            "dispatched" => Some(Self::Dispatched),
            "acked" => Some(Self::Acked),
            "failed" => Some(Self::Failed),
            "unknown" => Some(Self::Unknown),
            "cancelled" => Some(Self::Cancelled),
            _ => None,
        }
    }

    /// Word shown in the queue overlay. It differs from the stored word only
    /// where the human-facing phrasing is clearer.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Dispatching => "sending",
            Self::Dispatched => "delivered",
            other => other.word(),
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

/// Evidence that authorizes `acked`. Without evidence there is no confirmed
/// delivery.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AckEvidence {
    /// How the confirmation was observed.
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

impl AckKind {
    /// Canonical stored word; also the serde representation.
    pub const fn word(self) -> &'static str {
        match self {
            Self::TurnStarted => "turn_started",
            Self::TurnFinished => "turn_finished",
            Self::Exit => "exit",
            Self::Human => "human",
        }
    }

    /// Parses the canonical stored word.
    pub fn from_word(raw: &str) -> Option<Self> {
        match raw {
            "turn_started" => Some(Self::TurnStarted),
            "turn_finished" => Some(Self::TurnFinished),
            "exit" => Some(Self::Exit),
            "human" => Some(Self::Human),
            _ => None,
        }
    }
}

impl AckEvidence {
    /// The evidence only counts if the nonce is the item's, or if it is human.
    pub fn matches_nonce(&self, nonce: &str) -> bool {
        match self.kind {
            AckKind::Human => true,
            _ => self.nonce.as_deref() == Some(nonce),
        }
    }

    /// Every confirmation needs a source and an observation; human evidence
    /// needs a note from whoever decided, which is exactly `observed`.
    pub fn validate(&self) -> Result<(), QueueError> {
        if self.source.trim().is_empty() || self.observed.trim().is_empty() {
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
    /// Evidence belongs to a different delivery.
    NonceMismatch,
    /// The item has no delivery nonce to correlate.
    NoNonce,
}

impl std::fmt::Display for QueueError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::InvalidTransition => "invalid queue transition",
            Self::MissingEvidence => "delivery without evidence",
            Self::AlreadyInFlight => "an item is already in flight",
            Self::Terminal => "item is in a terminal state",
            Self::WrongSession => "item belongs to another session",
            Self::NonceMismatch => "delivery evidence does not match the nonce",
            Self::NoNonce => "delivery has no nonce",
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
    /// Instant of the confirmation.
    pub acked_at: Option<Timestamp>,
    /// Confirmation deadline.
    pub ack_deadline_at: Option<Timestamp>,
    /// Cancellation request, which is not a state.
    pub cancel_requested_at: Option<Timestamp>,
    /// Delivery nonce, written on dispatch.
    pub nonce: Option<String>,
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

    /// Claims the item for one dispatch attempt.
    pub fn claim(&mut self, now: Timestamp) -> Result<(), QueueError> {
        self.transition(QueueState::Dispatching, now)?;
        self.dispatch_attempts = self.dispatch_attempts.saturating_add(1);
        Ok(())
    }

    /// Records that the adapter accepted the write, with its nonce.
    pub fn confirm_dispatch(
        &mut self,
        nonce: impl Into<String>,
        deadline: Timestamp,
        now: Timestamp,
    ) -> Result<(), QueueError> {
        self.transition(QueueState::Dispatched, now)?;
        self.dispatched_at = Some(now);
        self.ack_deadline_at = Some(deadline);
        self.nonce = Some(nonce.into());
        Ok(())
    }

    /// Confirms delivery. This is the only path to `acked`.
    pub fn ack(&mut self, evidence: AckEvidence, now: Timestamp) -> Result<(), QueueError> {
        evidence.validate()?;
        if evidence.kind != AckKind::Human {
            let nonce = self.nonce.as_deref().ok_or(QueueError::NoNonce)?;
            if !evidence.matches_nonce(nonce) {
                return Err(QueueError::NonceMismatch);
            }
        }
        let previous = self.ack_evidence.replace(evidence);
        if let Err(error) = self.transition(QueueState::Acked, now) {
            if let Some(previous) = previous {
                self.ack_evidence = Some(previous);
            } else {
                self.ack_evidence = None;
            }
            return Err(error);
        }
        self.acked_at = Some(now);
        Ok(())
    }

    /// Definitive failure before acceptance.
    pub fn fail(&mut self, now: Timestamp) -> Result<(), QueueError> {
        self.transition(QueueState::Failed, now)
    }

    /// Unknown result; never retried automatically.
    pub fn unknown(&mut self, now: Timestamp) -> Result<(), QueueError> {
        self.transition(QueueState::Unknown, now)
    }

    /// Records a cancellation request without changing state.
    pub fn request_cancel(&mut self, now: Timestamp) -> Result<(), QueueError> {
        if !self.state.in_flight() {
            return Err(QueueError::InvalidTransition);
        }
        self.cancel_requested_at = Some(now);
        self.updated_at = now;
        Ok(())
    }

    /// Cancels the item; the caller must hold evidence when it is in flight.
    pub fn cancel(&mut self, now: Timestamp) -> Result<(), QueueError> {
        if self.cancel_requested_at.is_none() {
            self.cancel_requested_at = Some(now);
        }
        self.transition(QueueState::Cancelled, now)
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

impl std::fmt::Display for DispatchBlock {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Session(state) => write!(formatter, "session is {}", state.word()),
            Self::InFlight => formatter.write_str("an item is already in flight"),
            Self::Adapter => formatter.write_str("adapter cannot accept messages"),
        }
    }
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
    use proptest::prelude::*;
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
            acked_at: None,
            ack_deadline_at: None,
            cancel_requested_at: None,
            nonce: nonce.map(str::to_owned),
            retry_of: None,
            ack_evidence: nonce.map(evidence_for),
        }
    }

    fn evidence_for(nonce: &str) -> AckEvidence {
        AckEvidence {
            kind: AckKind::TurnStarted,
            source: "test".into(),
            observed: "started".into(),
            nonce: Some(nonce.into()),
            observed_at: Timestamp::from_millis(1),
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
    fn typed_machine_rejects_forbidden_transitions() {
        let now = Timestamp::from_millis(1);
        let mut queued = item(QueueState::Queued, None);
        assert_eq!(
            queued.ack(evidence_for("n1"), now),
            Err(QueueError::NoNonce)
        );
        assert_eq!(queued.state, QueueState::Queued);
        assert_eq!(
            queued.confirm_dispatch("n1", now, now),
            Err(QueueError::InvalidTransition)
        );

        let mut acked = item(QueueState::Acked, Some("n1"));
        assert_eq!(acked.claim(now), Err(QueueError::Terminal));
        assert_eq!(
            acked.cancel(now),
            Err(QueueError::Terminal),
            "a terminal item never moves"
        );

        let mut dispatching = item(QueueState::Dispatching, Some("n1"));
        assert_eq!(
            dispatching.ack(evidence_for("n1"), now),
            Err(QueueError::InvalidTransition)
        );
    }

    #[test]
    fn acked_requires_matching_nonce() {
        let now = Timestamp::from_millis(1);
        let mut dispatched = item(QueueState::Dispatched, Some("n1"));
        assert_eq!(
            dispatched.ack(evidence_for("n2"), now),
            Err(QueueError::NonceMismatch)
        );
        assert_eq!(dispatched.state, QueueState::Dispatched);
        dispatched.ack(evidence_for("n1"), now).unwrap();
        assert_eq!(dispatched.state, QueueState::Acked);
        assert!(dispatched.acked_at.is_some());
    }

    #[test]
    fn human_evidence_needs_a_note() {
        let mut dispatched = item(QueueState::Dispatched, Some("n1"));
        let empty_note = AckEvidence {
            kind: AckKind::Human,
            source: "human:luis".into(),
            observed: " ".into(),
            nonce: None,
            observed_at: Timestamp::from_millis(2),
        };
        assert_eq!(
            dispatched.ack(empty_note, Timestamp::from_millis(2)),
            Err(QueueError::MissingEvidence)
        );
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

    #[derive(Debug, Clone, Copy)]
    enum Step {
        Claim,
        Dispatch,
        Ack,
        HumanAck,
        WrongAck,
        Fail,
        Unknown,
        RequestCancel,
        Cancel,
        Timeout,
    }

    fn step(raw: u8) -> Step {
        match raw % 10 {
            0 => Step::Claim,
            1 => Step::Dispatch,
            2 => Step::Ack,
            3 => Step::HumanAck,
            4 => Step::WrongAck,
            5 => Step::Fail,
            6 => Step::Unknown,
            7 => Step::RequestCancel,
            8 => Step::Cancel,
            _ => Step::Timeout,
        }
    }

    fn apply(item: &mut QueueItem, step: Step, now: Timestamp, nonce: &str) {
        let _ = match step {
            Step::Claim => item.claim(now),
            Step::Dispatch => item.confirm_dispatch(nonce, now, now),
            Step::Ack => item.ack(evidence_for(nonce), now),
            Step::HumanAck => item.ack(
                AckEvidence {
                    kind: AckKind::Human,
                    source: "human:test".into(),
                    observed: "confirmed in the terminal".into(),
                    nonce: None,
                    observed_at: now,
                },
                now,
            ),
            Step::WrongAck => item.ack(evidence_for("other"), now),
            Step::Fail => item.fail(now),
            Step::Unknown => item.unknown(now),
            Step::RequestCancel => item.request_cancel(now),
            Step::Cancel => item.cancel(now),
            Step::Timeout => {
                if item.ack_expired(now) {
                    item.unknown(now)
                } else {
                    Ok(())
                }
            }
        };
    }

    proptest! {
        #[test]
        fn single_machine_keeps_invariants(raw_steps in prop::collection::vec(0u8..10, 0..100)) {
            let mut queue_item = item(QueueState::Queued, None);
            let mut claims = 0_u32;
            for (index, raw) in raw_steps.into_iter().enumerate() {
                let now = Timestamp::from_millis(index as u64 + 1);
                let before = queue_item.state;
                apply(&mut queue_item, step(raw), now, "n_prop");
                if before == QueueState::Queued && queue_item.state == QueueState::Dispatching {
                    claims += 1;
                }
                prop_assert!(validate_items(std::slice::from_ref(&queue_item)).is_ok());
                prop_assert_eq!(queue_item.dispatch_attempts, claims);
                if before.is_terminal() {
                    prop_assert_eq!(queue_item.state, before);
                }
            }
        }
    }
}
