//! Attempt: one execution of the run. The MVP creates exactly one attempt per run.

use serde::{Deserialize, Serialize};

use crate::error::{DomainError, DomainResult};
use crate::events::{DomainEvent, EventMeta, EventPayload};
use crate::ids::{AttemptId, RunId};
use crate::ports::runtime::TerminalRef;
use crate::time::Timestamp;

/// Attempt state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttemptState {
    /// Created, waiting for binding and start.
    Starting,
    /// Terminal running.
    Running,
    /// Execution ended.
    Finished,
    /// Unknown state after losing observation.
    Unknown,
}

impl AttemptState {
    /// Returns whether the state is terminal.
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Finished)
    }
}

/// Structured reason for the attempt ending.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "data")]
pub enum FinishReason {
    /// Process exited with a code.
    Exited(i32),
    /// Stop requested.
    Stopped,
    /// Runtime was lost.
    RuntimeLost,
}

/// Execution attempt bound to a runtime terminal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Attempt {
    /// ID do attempt.
    pub id: AttemptId,
    /// Owning run.
    pub run_id: RunId,
    /// Sequential number; always 1 in the MVP.
    pub number: u8,
    /// Current state.
    pub state: AttemptState,
    /// Last known state before `Unknown`.
    pub state_before_unknown: Option<AttemptState>,
    /// Immutable binding once defined.
    pub terminal: Option<TerminalRef>,
    /// Creation instant.
    pub created_at: Timestamp,
    /// Start instant.
    pub started_at: Option<Timestamp>,
    /// End instant.
    pub finished_at: Option<Timestamp>,
    /// Reason for ending.
    pub finish_reason: Option<FinishReason>,
}

impl Attempt {
    /// Creates attempt number 1.
    pub fn new(id: AttemptId, run_id: RunId, created_at: Timestamp) -> Self {
        Self {
            id,
            run_id,
            number: 1,
            state: AttemptState::Starting,
            state_before_unknown: None,
            terminal: None,
            created_at,
            started_at: None,
            finished_at: None,
            finish_reason: None,
        }
    }

    /// Validates a rehydrated attempt.
    pub fn validate(&self) -> DomainResult<()> {
        if self.number != 1 {
            return Err(DomainError::invariant("the MVP only allows attempt 1"));
        }
        match self.state {
            AttemptState::Starting => {
                if self.started_at.is_some()
                    || self.finished_at.is_some()
                    || self.finish_reason.is_some()
                {
                    return Err(DomainError::invariant("attempt Starting is inconsistent"));
                }
            }
            AttemptState::Running => {
                if self.terminal.is_none()
                    || self.started_at.is_none()
                    || self.finished_at.is_some()
                    || self.finish_reason.is_some()
                {
                    return Err(DomainError::invariant("attempt Running is inconsistent"));
                }
            }
            AttemptState::Finished => {
                if self.terminal.is_none()
                    || self.started_at.is_none()
                    || self.finished_at.is_none()
                    || self.finish_reason.is_none()
                {
                    return Err(DomainError::invariant("attempt Finished is inconsistent"));
                }
            }
            AttemptState::Unknown => {
                if !matches!(
                    self.state_before_unknown,
                    Some(AttemptState::Starting | AttemptState::Running)
                ) || self.finished_at.is_some()
                    || self.finish_reason.is_some()
                {
                    return Err(DomainError::invariant("attempt Unknown is inconsistent"));
                }
            }
        }
        if self
            .started_at
            .is_some_and(|started_at| started_at < self.created_at)
            || self
                .finished_at
                .is_some_and(|finished_at| finished_at < self.created_at)
        {
            return Err(DomainError::invalid_value("attempt_timestamp"));
        }
        Ok(())
    }

    /// Binds the terminal returned by the runtime. A second binding to the same
    /// terminal is idempotent; switching terminals is forbidden.
    pub fn bind_terminal(&mut self, terminal: TerminalRef) -> DomainResult<bool> {
        self.validate()?;
        if self.state == AttemptState::Finished {
            return Err(DomainError::invalid_transition(
                "attempt",
                self.state,
                "bind_terminal",
            ));
        }
        match &self.terminal {
            Some(existing) if existing == &terminal => Ok(false),
            Some(_) => Err(DomainError::invariant("attempt terminal is immutable")),
            None => {
                self.terminal = Some(terminal);
                Ok(true)
            }
        }
    }

    /// Confirms the start after binding.
    pub fn start(
        &mut self,
        bot_id: crate::ids::BotId,
        now: Timestamp,
        meta: EventMeta,
    ) -> DomainResult<DomainEvent> {
        self.validate()?;
        if self.state != AttemptState::Starting || self.terminal.is_none() {
            return Err(DomainError::invalid_transition(
                "attempt", self.state, "running",
            ));
        }
        if now < self.created_at {
            return Err(DomainError::invalid_value("started_at"));
        }
        self.state = AttemptState::Running;
        self.started_at = Some(now);
        Ok(DomainEvent::new(
            EventPayload::AttemptStarted {
                attempt_id: self.id,
                number: self.number,
            },
            bot_id,
            meta,
        )
        .for_run(self.run_id)
        .for_attempt(self.id))
    }

    /// Ends the attempt. The result does not decide the run's success.
    pub fn finish(
        &mut self,
        bot_id: crate::ids::BotId,
        reason: FinishReason,
        now: Timestamp,
        meta: EventMeta,
    ) -> DomainResult<DomainEvent> {
        self.validate()?;
        if self.state != AttemptState::Running {
            return Err(DomainError::invalid_transition(
                "attempt", self.state, "finished",
            ));
        }
        if now < self.started_at.expect("running attempt has a start") {
            return Err(DomainError::invalid_value("finished_at"));
        }
        self.state = AttemptState::Finished;
        self.finished_at = Some(now);
        self.finish_reason = Some(reason);
        Ok(DomainEvent::new(
            EventPayload::AttemptFinished {
                attempt_id: self.id,
                finish_reason: reason,
            },
            bot_id,
            meta,
        )
        .for_run(self.run_id)
        .for_attempt(self.id))
    }

    /// Records loss of observation without inventing an end.
    pub fn mark_unknown(&mut self) -> DomainResult<()> {
        self.validate()?;
        if matches!(self.state, AttemptState::Starting | AttemptState::Running) {
            self.state_before_unknown = Some(self.state);
            self.state = AttemptState::Unknown;
        }
        Ok(())
    }

    /// Restores the last known state after authoritative observation.
    pub fn resolve_unknown(&mut self, observed: AttemptState) -> DomainResult<()> {
        self.validate()?;
        if self.state != AttemptState::Unknown {
            return Ok(());
        }
        if !matches!(observed, AttemptState::Starting | AttemptState::Running) {
            return Err(DomainError::invalid_transition(
                "attempt", self.state, observed,
            ));
        }
        self.state = observed;
        self.state_before_unknown = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::{BotId, CorrelationId, EventId};
    use ulid::Ulid;

    fn meta(now: u64) -> EventMeta {
        EventMeta {
            event_id: EventId::from(Ulid::from_parts(1, now.into())),
            occurred_at: Timestamp::from_millis(now),
            correlation_id: CorrelationId::from(Ulid::from_parts(1, (now + 1).into())),
        }
    }

    fn terminal() -> TerminalRef {
        TerminalRef::new("term-1", None).unwrap()
    }

    #[test]
    fn attempt_requires_binding_before_start() {
        let run = RunId::from(Ulid::from_parts(1, 1));
        let mut attempt = Attempt::new(
            AttemptId::from(Ulid::from_parts(1, 2)),
            run,
            Timestamp::from_millis(1),
        );
        let bot = BotId::from(Ulid::from_parts(1, 3));
        assert!(
            attempt
                .start(bot, Timestamp::from_millis(2), meta(2))
                .is_err()
        );
        assert!(attempt.bind_terminal(terminal()).unwrap());
        let event = attempt
            .start(bot, Timestamp::from_millis(2), meta(2))
            .unwrap();
        assert_eq!(event.bot_id, bot);
        assert_eq!(attempt.state, AttemptState::Running);
    }

    #[test]
    fn terminal_cannot_be_swapped() {
        let mut attempt = Attempt::new(
            AttemptId::from(Ulid::from_parts(1, 1)),
            RunId::from(Ulid::from_parts(1, 2)),
            Timestamp::from_millis(1),
        );
        attempt.bind_terminal(terminal()).unwrap();
        assert!(
            attempt
                .bind_terminal(TerminalRef::new("term-2", None).unwrap())
                .is_err()
        );
    }

    #[test]
    fn unknown_returns_to_last_known_state() {
        let mut attempt = Attempt::new(
            AttemptId::from(Ulid::from_parts(1, 1)),
            RunId::from(Ulid::from_parts(1, 2)),
            Timestamp::from_millis(1),
        );
        attempt.bind_terminal(terminal()).unwrap();
        attempt
            .start(
                BotId::from(Ulid::from_parts(1, 3)),
                Timestamp::from_millis(2),
                meta(2),
            )
            .unwrap();
        attempt.mark_unknown().unwrap();
        assert_eq!(attempt.state, AttemptState::Unknown);
        assert_eq!(attempt.state_before_unknown, Some(AttemptState::Running));
        attempt.resolve_unknown(AttemptState::Running).unwrap();
        assert_eq!(attempt.state, AttemptState::Running);
        assert_eq!(attempt.state_before_unknown, None);
    }

    #[test]
    fn finish_is_terminal_and_does_not_imply_run_success() {
        let mut attempt = Attempt::new(
            AttemptId::from(Ulid::from_parts(1, 1)),
            RunId::from(Ulid::from_parts(1, 2)),
            Timestamp::from_millis(1),
        );
        attempt.bind_terminal(terminal()).unwrap();
        attempt
            .start(
                BotId::from(Ulid::from_parts(1, 3)),
                Timestamp::from_millis(2),
                meta(2),
            )
            .unwrap();
        let event = attempt
            .finish(
                BotId::from(Ulid::from_parts(1, 3)),
                FinishReason::Exited(0),
                Timestamp::from_millis(3),
                meta(3),
            )
            .unwrap();
        assert_eq!(event.kind(), crate::events::EventKind::AttemptFinished);
        assert!(attempt.state.is_terminal());
        assert!(
            attempt
                .finish(
                    BotId::from(Ulid::from_parts(1, 3)),
                    FinishReason::Stopped,
                    Timestamp::from_millis(4),
                    meta(4),
                )
                .is_err()
        );
    }
}
