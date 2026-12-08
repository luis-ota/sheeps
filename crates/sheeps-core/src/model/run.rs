//! Run: task with acceptance criteria and an explicit state machine.

use serde::{Deserialize, Serialize};

use crate::error::{ConflictCode, DomainError, DomainResult};
use crate::events::{DomainEvent, EventMeta, EventPayload};
use crate::hash::ContentHash;
use crate::ids::{ApprovalId, AttemptId, BotId, RunId};
use crate::model::bot::{Bot, BotSnapshot, RunLimits};
use crate::model::schedule::RunTrigger;
use crate::model::{ActorId, HumanId, IdempotencyKey, ReasonCode};
use crate::policy::PolicyVersion;
use crate::ports::runtime::{BlockedReason, RuntimeStatus};
use crate::time::Timestamp;

/// Run states, per docs/architecture/target.md §3.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    /// Created, waiting for pre-flight.
    Queued,
    /// Environment being prepared.
    Provisioning,
    /// Environment ready, provider starting.
    Starting,
    /// Attempt running.
    Running,
    /// Waiting for human approval of an action.
    WaitingApproval,
    /// Blocked by a question, authentication or an unstructured block.
    BlockedHuman,
    /// Execution finished, waiting for acceptance/review checks.
    NeedsReview,
    /// Execution and checks completed successfully.
    Succeeded,
    /// Failed.
    Failed,
    /// Cancelled by a human.
    Cancelled,
    /// Observation missing or not trustworthy.
    Unknown,
}

impl RunState {
    /// Returns whether it is a final state.
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Succeeded | Self::Failed | Self::Cancelled)
    }

    /// Returns whether the run can still progress without a new run.
    pub const fn is_active(self) -> bool {
        !self.is_terminal()
    }

    /// Queries the transition table from this state.
    pub const fn can_transition_to(self, to: Self) -> bool {
        Run::can_transition(self, to)
    }
}

/// Structured failure reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureKind {
    /// Task failure.
    Task,
    /// Infrastructure failure.
    Infrastructure,
    /// Timeout.
    TimedOut,
    /// Cancellation.
    Cancelled,
}

/// Failure information, without prompt or terminal output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FailureInfo {
    /// Failure type.
    pub kind: FailureKind,
    /// Exit code, when known.
    pub exit_code: Option<i32>,
    /// Short sanitized code.
    pub reason: ReasonCode,
}

/// Input to create a run from a bot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewRun {
    /// Idempotency key unique per bot.
    pub idempotency_key: IdempotencyKey,
    /// Trigger.
    pub trigger: RunTrigger,
    /// Task.
    pub task: String,
    /// Acceptance criteria.
    pub acceptance_criteria: Vec<String>,
}

/// Result of a runtime observation about the run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuntimeDisposition {
    /// A transition was applied and an event was produced.
    Transitioned(DomainEvent),
    /// Structured action requires creating and deciding an approval before migrating.
    ApprovalRequired(ActionNeed),
    /// Observation does not change the current state.
    Unchanged,
}

/// Approvable action requested by the runtime.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionNeed {
    /// Attempt that requested the action, when known.
    pub attempt_id: Option<AttemptId>,
    /// Exact payload.
    pub payload: crate::model::approval::ActionPayload,
}

/// Persistent run. Snapshot and hash are immutable after creation.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Run {
    /// Run ID.
    pub id: RunId,
    /// Owning bot.
    pub bot_id: BotId,
    /// Idempotency key.
    pub idempotency_key: IdempotencyKey,
    /// Trigger.
    pub trigger: RunTrigger,
    /// Frozen task.
    pub task: String,
    /// Frozen criteria.
    pub acceptance_criteria: Vec<String>,
    /// Bot and policy snapshot.
    pub bot_snapshot: BotSnapshot,
    /// Canonical hash of the spec.
    pub spec_hash: ContentHash,
    /// Current state.
    pub state: RunState,
    /// Last active state before `Unknown`.
    pub state_before_unknown: Option<RunState>,
    /// Current attempt.
    pub current_attempt_id: Option<AttemptId>,
    /// Pending approval; only exists in `WaitingApproval`.
    pub pending_approval_id: Option<ApprovalId>,
    /// Creation.
    pub created_at: Timestamp,
    /// First entry into `Running`.
    pub started_at: Option<Timestamp>,
    /// Entry into a terminal state.
    pub finished_at: Option<Timestamp>,
    /// Human acceptance.
    pub accepted_at: Option<Timestamp>,
    /// Human who accepted.
    pub accepted_by: Option<HumanId>,
    /// Failure.
    pub failure: Option<FailureInfo>,
}

impl std::fmt::Debug for Run {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Run")
            .field("id", &self.id)
            .field("bot_id", &self.bot_id)
            .field("idempotency_key", &self.idempotency_key)
            .field("trigger", &self.trigger)
            .field("task", &"[REDACTED]")
            .field("acceptance_criteria", &"[REDACTED]")
            .field("bot_snapshot", &self.bot_snapshot)
            .field("spec_hash", &self.spec_hash)
            .field("state", &self.state)
            .field("state_before_unknown", &self.state_before_unknown)
            .field("current_attempt_id", &self.current_attempt_id)
            .field("pending_approval_id", &self.pending_approval_id)
            .field("created_at", &self.created_at)
            .field("started_at", &self.started_at)
            .field("finished_at", &self.finished_at)
            .field("accepted_at", &self.accepted_at)
            .field("accepted_by", &self.accepted_by)
            .field("failure", &self.failure)
            .finish()
    }
}

impl Run {
    /// Creates a run from the bot, computing the snapshot and the spec hash.
    pub fn create(
        id: RunId,
        bot: &Bot,
        request: NewRun,
        created_at: Timestamp,
    ) -> DomainResult<Self> {
        if bot.is_archived() {
            return Err(DomainError::Conflict(ConflictCode::BotArchived));
        }
        let bot_snapshot = bot.snapshot();
        let spec_hash =
            Self::compute_spec_hash(&request.task, &request.acceptance_criteria, &bot_snapshot)?;
        Self::from_snapshot(
            id,
            bot.id,
            request.idempotency_key,
            request.trigger,
            request.task,
            request.acceptance_criteria,
            bot_snapshot,
            spec_hash,
            created_at,
        )
    }

    /// Rebuilds/validates a run with explicit snapshot and hash.
    #[allow(clippy::too_many_arguments)]
    pub fn from_snapshot(
        id: RunId,
        bot_id: BotId,
        idempotency_key: IdempotencyKey,
        trigger: RunTrigger,
        task: String,
        acceptance_criteria: Vec<String>,
        bot_snapshot: BotSnapshot,
        spec_hash: ContentHash,
        created_at: Timestamp,
    ) -> DomainResult<Self> {
        Self::validate_task(&task, &acceptance_criteria)?;
        bot_snapshot.validate()?;
        if Self::compute_spec_hash(&task, &acceptance_criteria, &bot_snapshot)? != spec_hash {
            return Err(DomainError::invariant(
                "spec_hash does not cover task/criteria/snapshot",
            ));
        }
        Ok(Self {
            id,
            bot_id,
            idempotency_key,
            trigger,
            task,
            acceptance_criteria,
            bot_snapshot,
            spec_hash,
            state: RunState::Queued,
            state_before_unknown: None,
            current_attempt_id: None,
            pending_approval_id: None,
            created_at,
            started_at: None,
            finished_at: None,
            accepted_at: None,
            accepted_by: None,
            failure: None,
        })
    }

    /// Validates all invariants of a rehydrated run.
    pub fn validate(&self) -> DomainResult<()> {
        Self::validate_task(&self.task, &self.acceptance_criteria)?;
        self.bot_snapshot.validate()?;
        if Self::compute_spec_hash(&self.task, &self.acceptance_criteria, &self.bot_snapshot)?
            != self.spec_hash
        {
            return Err(DomainError::invariant("invalid spec_hash"));
        }
        if self.state_before_unknown.is_some() != (self.state == RunState::Unknown) {
            return Err(DomainError::invariant(
                "run in `Unknown` state is inconsistent",
            ));
        }
        if self.pending_approval_id.is_some() != (self.state == RunState::WaitingApproval) {
            return Err(DomainError::invariant(
                "pending_approval_id is inconsistent",
            ));
        }
        if self.state.is_terminal() {
            if self.finished_at.is_none() {
                return Err(DomainError::invariant("terminal run without finished_at"));
            }
        } else if self.finished_at.is_some() || self.failure.is_some() {
            return Err(DomainError::invariant("non-terminal run has an end"));
        }
        if self.state == RunState::Queued && self.started_at.is_some() {
            return Err(DomainError::invariant("queued run cannot have started"));
        }
        if self.accepted_at.is_some() {
            if self.accepted_by.is_none() || self.state != RunState::Succeeded {
                return Err(DomainError::invariant(
                    "acceptance requires a succeeded run",
                ));
            }
        } else if self.accepted_by.is_some() {
            return Err(DomainError::invariant("acceptance without an instant"));
        }
        if let Some(failure) = &self.failure {
            if self.state != RunState::Failed
                || failure.kind == FailureKind::Cancelled
                || failure.reason.as_str().is_empty()
            {
                return Err(DomainError::invariant("run failure is inconsistent"));
            }
        }
        Ok(())
    }

    /// Validates task and criteria.
    pub fn validate_task(task: &str, acceptance_criteria: &[String]) -> DomainResult<()> {
        crate::model::validate_nonempty("task", task, 65_536)?;
        if acceptance_criteria.is_empty() || acceptance_criteria.len() > 64 {
            return Err(DomainError::invalid_value("acceptance_criteria"));
        }
        for criterion in acceptance_criteria {
            crate::model::validate_nonempty("acceptance_criteria", criterion, 4_096)?;
        }
        Ok(())
    }

    /// Canonical spec hash; any change requires a new run.
    pub fn compute_spec_hash(
        task: &str,
        acceptance_criteria: &[String],
        bot_snapshot: &BotSnapshot,
    ) -> DomainResult<ContentHash> {
        #[derive(Serialize)]
        struct RunSpec<'a> {
            task: &'a str,
            acceptance_criteria: &'a [String],
            bot_snapshot: &'a BotSnapshot,
        }
        ContentHash::compute_json(&RunSpec {
            task,
            acceptance_criteria,
            bot_snapshot,
        })
    }

    /// Applies a state machine transition and emits exactly one event.
    pub fn transition(
        &mut self,
        to: RunState,
        reason: ReasonCode,
        meta: EventMeta,
    ) -> DomainResult<DomainEvent> {
        self.validate()?;
        self.transition_validated(to, reason, meta)
    }

    fn transition_validated(
        &mut self,
        to: RunState,
        reason: ReasonCode,
        meta: EventMeta,
    ) -> DomainResult<DomainEvent> {
        if !Self::can_transition(self.state, to) {
            return Err(DomainError::invalid_transition("run", self.state, to));
        }
        let from = self.state;
        let previous_before_unknown = self.state_before_unknown;
        if to == RunState::Running && self.current_attempt_id.is_none() {
            return Err(DomainError::invariant(
                "Running requires a created and bound attempt",
            ));
        }
        self.state = to;
        if from == RunState::Unknown {
            self.state_before_unknown = None;
        } else if to == RunState::Unknown {
            self.state_before_unknown = Some(from);
        }
        if to == RunState::WaitingApproval && self.pending_approval_id.is_none() {
            self.state = from;
            self.state_before_unknown = previous_before_unknown;
            return Err(DomainError::invariant(
                "WaitingApproval requires a pending approval",
            ));
        }
        if from == RunState::WaitingApproval {
            self.pending_approval_id = None;
        }
        if to == RunState::Running && self.started_at.is_none() {
            self.started_at = Some(meta.occurred_at);
        }
        if to.is_terminal() {
            self.finished_at = Some(meta.occurred_at);
        }
        let mut event = DomainEvent::new(
            EventPayload::RunStateChanged { from, to, reason },
            self.bot_id,
            meta,
        )
        .for_run(self.id)
        .with_policy(self.bot_snapshot.policy.version);
        if let Some(attempt_id) = self.current_attempt_id {
            event = event.for_attempt(attempt_id);
        }
        Ok(event)
    }

    /// Explicit transition table.
    pub const fn can_transition(from: RunState, to: RunState) -> bool {
        use RunState::*;
        matches!(
            (from, to),
            (Queued, Provisioning)
                | (Queued, Failed)
                | (Queued, Cancelled)
                | (Provisioning, Starting)
                | (Provisioning, Failed)
                | (Provisioning, Cancelled)
                | (Starting, Running)
                | (Starting, Failed)
                | (Starting, Cancelled)
                | (Starting, Unknown)
                | (Running, WaitingApproval)
                | (Running, BlockedHuman)
                | (Running, NeedsReview)
                | (Running, Failed)
                | (Running, Cancelled)
                | (Running, Unknown)
                | (WaitingApproval, Running)
                | (WaitingApproval, BlockedHuman)
                | (WaitingApproval, Failed)
                | (WaitingApproval, Cancelled)
                | (WaitingApproval, Unknown)
                | (BlockedHuman, Running)
                | (BlockedHuman, Failed)
                | (BlockedHuman, Cancelled)
                | (BlockedHuman, Unknown)
                | (NeedsReview, Succeeded)
                | (NeedsReview, Running)
                | (NeedsReview, Failed)
                | (NeedsReview, Cancelled)
                | (NeedsReview, Unknown)
                | (
                    Unknown,
                    Provisioning
                        | Starting
                        | Running
                        | WaitingApproval
                        | BlockedHuman
                        | NeedsReview
                        | Failed
                        | Cancelled
                )
        )
    }

    /// Records the current attempt when `Starting -> Running`.
    pub fn start_attempt(
        &mut self,
        attempt_id: AttemptId,
        reason: ReasonCode,
        meta: EventMeta,
    ) -> DomainResult<DomainEvent> {
        if let Some(current) = self.current_attempt_id {
            if current != attempt_id {
                return Err(DomainError::invariant("the MVP allows one attempt per run"));
            }
        } else {
            self.current_attempt_id = Some(attempt_id);
        }
        match self.transition(RunState::Running, reason, meta) {
            Ok(event) => Ok(event),
            Err(error) => {
                if self.current_attempt_id == Some(attempt_id) {
                    self.current_attempt_id = None;
                }
                Err(error)
            }
        }
    }

    /// Starts the approval flow; the approval must already exist in the transaction.
    pub fn begin_approval(
        &mut self,
        approval_id: ApprovalId,
        meta: EventMeta,
    ) -> DomainResult<DomainEvent> {
        if self.pending_approval_id.is_some() {
            return Err(DomainError::Conflict(ConflictCode::ApprovalAlreadyDecided));
        }
        if self.state != RunState::Running {
            return Err(DomainError::invalid_transition(
                "run",
                self.state,
                RunState::WaitingApproval,
            ));
        }
        self.validate()?;
        self.pending_approval_id = Some(approval_id);
        match self.transition_validated(
            RunState::WaitingApproval,
            ReasonCode::new("approval_requested")?,
            meta,
        ) {
            Ok(event) => Ok(event),
            Err(error) => {
                self.pending_approval_id = None;
                Err(error)
            }
        }
    }

    /// Resumes the run after the approval decision or expiration.
    pub fn resolve_approval(&mut self, meta: EventMeta) -> DomainResult<DomainEvent> {
        self.transition(
            RunState::Running,
            ReasonCode::new("approval_resolved")?,
            meta,
        )
    }

    /// Resumes the run after a human input was recorded.
    pub fn provide_human_input(&mut self, meta: EventMeta) -> DomainResult<DomainEvent> {
        self.transition(RunState::Running, ReasonCode::new("human_input")?, meta)
    }

    /// Resumes the run after review requested changes.
    pub fn request_changes(&mut self, meta: EventMeta) -> DomainResult<DomainEvent> {
        self.transition(
            RunState::Running,
            ReasonCode::new("changes_requested")?,
            meta,
        )
    }

    /// Completes successfully after artifacts and checks pass.
    pub fn succeed(&mut self, meta: EventMeta) -> DomainResult<DomainEvent> {
        self.transition(RunState::Succeeded, ReasonCode::new("checks_passed")?, meta)
    }

    /// Failure with sanitized type and code. Timeout uses `TimedOut`.
    pub fn fail(
        &mut self,
        kind: FailureKind,
        exit_code: Option<i32>,
        reason: ReasonCode,
        meta: EventMeta,
    ) -> DomainResult<DomainEvent> {
        if kind == FailureKind::Cancelled {
            return Err(DomainError::invalid_value("failure_kind"));
        }
        if !self.state.is_active() {
            return Err(DomainError::invalid_transition(
                "run",
                self.state,
                RunState::Failed,
            ));
        }
        let event = self.transition(RunState::Failed, reason.clone(), meta)?;
        self.failure = Some(FailureInfo {
            kind,
            exit_code,
            reason,
        });
        Ok(event)
    }

    /// Human cancellation; the coordinator emits a runtime stop.
    pub fn cancel(&mut self, actor: ActorId, meta: EventMeta) -> DomainResult<DomainEvent> {
        if matches!(actor, ActorId::Bot(_)) {
            return Err(DomainError::invalid_value("actor"));
        }
        if !self.state.is_active() {
            return Err(DomainError::invalid_transition(
                "run",
                self.state,
                RunState::Cancelled,
            ));
        }
        let event = self.transition(
            RunState::Cancelled,
            ReasonCode::new("cancelled_by_human")?,
            meta,
        )?;
        self.failure = Some(FailureInfo {
            kind: FailureKind::Cancelled,
            exit_code: None,
            reason: ReasonCode::new("cancelled_by_human")?,
        });
        Ok(event)
    }

    /// Loss of observation. Never terminal and never means success.
    pub fn mark_unknown(
        &mut self,
        reason: ReasonCode,
        meta: EventMeta,
    ) -> DomainResult<DomainEvent> {
        self.transition(RunState::Unknown, reason, meta)
    }

    /// Translates a typed runtime observation into a transition or approval request.
    pub fn observe_runtime(
        &mut self,
        observation: RuntimeStatus,
        meta: EventMeta,
    ) -> DomainResult<RuntimeDisposition> {
        match observation {
            RuntimeStatus::Working => {
                if self.state == RunState::Running {
                    return Ok(RuntimeDisposition::Unchanged);
                }
                Ok(RuntimeDisposition::Transitioned(self.transition(
                    RunState::Running,
                    ReasonCode::new("runtime_working")?,
                    meta,
                )?))
            }
            RuntimeStatus::Done | RuntimeStatus::Idle => {
                if self.state == RunState::NeedsReview {
                    return Ok(RuntimeDisposition::Unchanged);
                }
                Ok(RuntimeDisposition::Transitioned(self.transition(
                    RunState::NeedsReview,
                    ReasonCode::new("runtime_done")?,
                    meta,
                )?))
            }
            RuntimeStatus::Exited { code } => {
                if code == 0 {
                    Ok(RuntimeDisposition::Transitioned(self.transition(
                        RunState::NeedsReview,
                        ReasonCode::new("runtime_exited_zero")?,
                        meta,
                    )?))
                } else {
                    Ok(RuntimeDisposition::Transitioned(self.fail(
                        FailureKind::Task,
                        Some(code),
                        ReasonCode::new("runtime_exited_nonzero")?,
                        meta,
                    )?))
                }
            }
            RuntimeStatus::Blocked(reason) => match reason {
                BlockedReason::StructuredAction(payload) => {
                    Ok(RuntimeDisposition::ApprovalRequired(ActionNeed {
                        attempt_id: self.current_attempt_id,
                        payload,
                    }))
                }
                BlockedReason::Question | BlockedReason::Auth | BlockedReason::Unknown => {
                    Ok(RuntimeDisposition::Transitioned(self.transition(
                        RunState::BlockedHuman,
                        ReasonCode::new("runtime_blocked")?,
                        meta,
                    )?))
                }
            },
            RuntimeStatus::Error => Ok(RuntimeDisposition::Transitioned(self.fail(
                FailureKind::Infrastructure,
                None,
                ReasonCode::new("runtime_error")?,
                meta,
            )?)),
            RuntimeStatus::Lost => Ok(RuntimeDisposition::Transitioned(
                self.mark_unknown(ReasonCode::new("runtime_lost")?, meta)?,
            )),
        }
    }

    /// Observed timeout.
    pub fn timed_out(&mut self, meta: EventMeta) -> DomainResult<DomainEvent> {
        self.fail(
            FailureKind::TimedOut,
            None,
            ReasonCode::new("timeout")?,
            meta,
        )
    }

    /// Human acceptance separate from technical completion. It is idempotent when
    /// the same human repeats the command.
    pub fn accept(
        &mut self,
        actor: ActorId,
        now: Timestamp,
        meta: EventMeta,
    ) -> DomainResult<Option<DomainEvent>> {
        let human = match actor {
            ActorId::Human(human) => human,
            ActorId::Bot(_) => return Err(DomainError::invalid_value("actor")),
        };
        if self.state != RunState::Succeeded {
            return Err(DomainError::invalid_transition(
                "run", self.state, "accepted",
            ));
        }
        if let Some(accepted_by) = &self.accepted_by {
            if accepted_by == &human {
                return Ok(None);
            }
            return Err(DomainError::Conflict(ConflictCode::ApprovalAlreadyDecided));
        }
        if now < self.finished_at.expect("succeeded has an end") {
            return Err(DomainError::invalid_value("accepted_at"));
        }
        self.accepted_at = Some(now);
        self.accepted_by = Some(human.clone());
        Ok(Some(
            DomainEvent::new(
                EventPayload::RunAccepted {
                    run_id: self.id,
                    accepted_by: human,
                },
                self.bot_id,
                meta,
            )
            .for_run(self.id)
            .with_policy(self.bot_snapshot.policy.version),
        ))
    }

    /// Frozen policy version.
    pub const fn policy_version(&self) -> PolicyVersion {
        self.bot_snapshot.policy.version
    }

    /// Frozen limits.
    pub const fn limits(&self) -> &RunLimits {
        &self.bot_snapshot.limits
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::{CorrelationId, EventId};
    use crate::policy::{Fence, PolicySnapshot};
    use std::collections::BTreeSet;
    use std::path::PathBuf;
    use ulid::Ulid;

    fn bot() -> Bot {
        Bot::new(
            BotId::from(Ulid::from_parts(1, 1)),
            "helper".into(),
            HumanId::new("user-1").unwrap(),
            "Bot instructions".into(),
            crate::model::ProviderConfig::new(
                "generic".into(),
                vec!["provider".into()],
                "small".into(),
            )
            .unwrap(),
            PathBuf::from("/workspace"),
            PolicySnapshot::new(PolicyVersion::new(1), Fence::Act, BTreeSet::new()),
            RunLimits::default(),
            Timestamp::from_millis(1),
        )
        .unwrap()
    }

    fn run() -> Run {
        Run::create(
            RunId::from(Ulid::from_parts(1, 2)),
            &bot(),
            NewRun {
                idempotency_key: IdempotencyKey::new("key-1").unwrap(),
                trigger: RunTrigger::Manual,
                task: "Task".into(),
                acceptance_criteria: vec!["Criterion".into()],
            },
            Timestamp::from_millis(2),
        )
        .unwrap()
    }

    fn meta(now: u64) -> EventMeta {
        EventMeta {
            event_id: EventId::from(Ulid::from_parts(1, now.into())),
            occurred_at: Timestamp::from_millis(now),
            correlation_id: CorrelationId::from(Ulid::from_parts(1, (now + 1).into())),
        }
    }

    #[test]
    fn run_rejects_empty_task_and_inconsistent_snapshot() {
        let bot = bot();
        let invalid = Run::create(
            RunId::from(Ulid::from_parts(1, 3)),
            &bot,
            NewRun {
                idempotency_key: IdempotencyKey::new("key-2").unwrap(),
                trigger: RunTrigger::Manual,
                task: " ".into(),
                acceptance_criteria: vec!["Criterion".into()],
            },
            Timestamp::from_millis(2),
        );
        assert!(invalid.is_err());
        let mut inconsistent = run();
        inconsistent.task = "Other task".into();
        assert!(inconsistent.validate().is_err());
    }

    #[test]
    fn transition_table_blocks_forbidden_paths() {
        assert!(RunState::Queued.can_transition_to(RunState::Provisioning));
        assert!(!RunState::Queued.can_transition_to(RunState::Running));
        assert!(!RunState::Queued.can_transition_to(RunState::Succeeded));
        assert!(!RunState::NeedsReview.can_transition_to(RunState::WaitingApproval));
        assert!(!RunState::Succeeded.can_transition_to(RunState::NeedsReview));
        assert!(RunState::Unknown.can_transition_to(RunState::Running));
        assert!(RunState::Unknown.can_transition_to(RunState::Failed));
        assert!(!RunState::Unknown.can_transition_to(RunState::Succeeded));
        assert!(!RunState::Unknown.can_transition_to(RunState::Queued));
    }

    fn to_running(value: &mut Run, now: u64) {
        value
            .transition(
                RunState::Provisioning,
                ReasonCode::new("p").unwrap(),
                meta(now),
            )
            .unwrap();
        value
            .transition(
                RunState::Starting,
                ReasonCode::new("s").unwrap(),
                meta(now + 1),
            )
            .unwrap();
        value
            .start_attempt(
                AttemptId::from(Ulid::from_parts(1, 8)),
                ReasonCode::new("r").unwrap(),
                meta(now + 2),
            )
            .unwrap();
    }

    #[test]
    fn critical_flow_changes_state_and_emits_one_event() {
        let mut value = run();
        value
            .transition(
                RunState::Provisioning,
                ReasonCode::new("preflight").unwrap(),
                meta(3),
            )
            .unwrap();
        value
            .transition(
                RunState::Starting,
                ReasonCode::new("ready").unwrap(),
                meta(4),
            )
            .unwrap();
        value
            .start_attempt(
                AttemptId::from(Ulid::from_parts(1, 8)),
                ReasonCode::new("started").unwrap(),
                meta(5),
            )
            .unwrap();
        assert_eq!(value.started_at, Some(Timestamp::from_millis(5)));
        let approval = ApprovalId::from(Ulid::from_parts(1, 9));
        value.begin_approval(approval, meta(6)).unwrap();
        assert_eq!(value.pending_approval_id, Some(approval));
        value.resolve_approval(meta(7)).unwrap();
        assert_eq!(value.pending_approval_id, None);
        value
            .transition(
                RunState::NeedsReview,
                ReasonCode::new("done").unwrap(),
                meta(8),
            )
            .unwrap();
        value.succeed(meta(9)).unwrap();
        assert!(value.state.is_terminal());
        let human = HumanId::new("user-1").unwrap();
        assert!(
            value
                .accept(
                    ActorId::Human(human.clone()),
                    Timestamp::from_millis(10),
                    meta(10)
                )
                .unwrap()
                .is_some()
        );
        assert!(
            value
                .accept(ActorId::Human(human), Timestamp::from_millis(11), meta(11))
                .unwrap()
                .is_none()
        );
        assert!(
            value
                .accept(
                    ActorId::Human(HumanId::new("user-2").unwrap()),
                    Timestamp::from_millis(11),
                    meta(11),
                )
                .is_err()
        );
    }

    #[test]
    fn idle_done_and_exit_zero_go_to_needs_review() {
        for status in [
            RuntimeStatus::Done,
            RuntimeStatus::Idle,
            RuntimeStatus::Exited { code: 0 },
        ] {
            let mut value = run();
            to_running(&mut value, 3);
            value.observe_runtime(status, meta(6)).unwrap();
            assert_eq!(value.state, RunState::NeedsReview);
        }
    }

    #[test]
    fn unclassified_block_becomes_blocked_human() {
        let mut value = run();
        to_running(&mut value, 3);
        let disposition = value
            .observe_runtime(RuntimeStatus::Blocked(BlockedReason::Unknown), meta(6))
            .unwrap();
        assert!(matches!(disposition, RuntimeDisposition::Transitioned(_)));
        assert_eq!(value.state, RunState::BlockedHuman);
    }

    #[test]
    fn structured_action_requires_approval_without_direct_transition() {
        let mut value = run();
        to_running(&mut value, 3);
        let payload = crate::model::approval::ActionPayload::Push {
            workspace: "/workspace".into(),
            remote: "origin".into(),
            branch: "main".into(),
            commit: "a".repeat(40),
        };
        let disposition = value
            .observe_runtime(
                RuntimeStatus::Blocked(BlockedReason::StructuredAction(payload.clone())),
                meta(6),
            )
            .unwrap();
        let RuntimeDisposition::ApprovalRequired(need) = disposition else {
            panic!("structured action should request an approval");
        };
        assert_eq!(need.payload, payload);
        assert_eq!(value.state, RunState::Running);
        assert!(
            value
                .transition(
                    RunState::WaitingApproval,
                    ReasonCode::new("forced").unwrap(),
                    meta(7),
                )
                .is_err()
        );
        let approval = ApprovalId::from(Ulid::from_parts(1, 9));
        value.begin_approval(approval, meta(7)).unwrap();
        assert_eq!(value.state, RunState::WaitingApproval);
    }

    #[test]
    fn timeout_results_in_failed_timed_out() {
        let mut value = run();
        value
            .transition(
                RunState::Provisioning,
                ReasonCode::new("p").unwrap(),
                meta(3),
            )
            .unwrap();
        value.timed_out(meta(4)).unwrap();
        assert_eq!(value.state, RunState::Failed);
        assert_eq!(value.failure.expect("failure").kind, FailureKind::TimedOut);
    }

    #[test]
    fn terminal_does_not_change_and_unknown_is_not_success() {
        let mut value = run();
        value
            .transition(
                RunState::Provisioning,
                ReasonCode::new("p").unwrap(),
                meta(3),
            )
            .unwrap();
        value
            .transition(RunState::Starting, ReasonCode::new("s").unwrap(), meta(4))
            .unwrap();
        value
            .mark_unknown(ReasonCode::new("lost").unwrap(), meta(5))
            .unwrap();
        assert_eq!(value.state_before_unknown, Some(RunState::Starting));
        value
            .transition(
                RunState::Starting,
                ReasonCode::new("observed").unwrap(),
                meta(6),
            )
            .unwrap();
        assert_eq!(value.state, RunState::Starting);
        assert_eq!(value.state_before_unknown, None);
        value.timed_out(meta(7)).unwrap();
        assert!(
            value
                .transition(
                    RunState::NeedsReview,
                    ReasonCode::new("illegal").unwrap(),
                    meta(8),
                )
                .is_err()
        );
    }
}
