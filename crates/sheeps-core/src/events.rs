//! Append-only domain facts, typed and without free-form payload.

use serde::{Deserialize, Serialize};

use crate::ids::{
    ApprovalId, ArtifactId, AttemptId, BotId, CorrelationId, EventId, MemoryId, RunId, ScheduleId,
};
use crate::model::approval::ApprovalScope;
use crate::model::artifact::ArtifactKind;
use crate::model::attempt::FinishReason;
use crate::model::memory::{MemoryKind, MemoryOrigin, MemoryScope, Verification};
use crate::model::run::RunState;
use crate::model::schedule::{RunTrigger, ScheduleState};
use crate::model::{HumanId, ReasonCode};
use crate::policy::{Action, PolicyVersion};
use crate::time::Timestamp;

/// Metadata supplied by the caller through the clock and the ID generator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventMeta {
    /// Unique ID of the fact.
    pub event_id: EventId,
    /// Instant of the fact.
    pub occurred_at: Timestamp,
    /// Correlation of the operation.
    pub correlation_id: CorrelationId,
}

/// Common envelope of all events.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DomainEvent {
    /// Orderable identity of the event.
    pub event_id: EventId,
    /// Instant in milliseconds since the Unix epoch.
    pub occurred_at: Timestamp,
    /// Correlation of the operation that produced the fact.
    pub correlation_id: CorrelationId,
    /// Bot related to the fact.
    pub bot_id: BotId,
    /// Related run, when applicable.
    pub run_id: Option<RunId>,
    /// Related attempt, when applicable.
    pub attempt_id: Option<AttemptId>,
    /// Policy version in force, when applicable.
    pub policy_version: Option<PolicyVersion>,
    /// Typed content of the fact.
    pub payload: EventPayload,
}

impl DomainEvent {
    /// Creates a bot event with explicit metadata.
    pub fn new(payload: EventPayload, bot_id: BotId, meta: EventMeta) -> Self {
        Self {
            event_id: meta.event_id,
            occurred_at: meta.occurred_at,
            correlation_id: meta.correlation_id,
            bot_id,
            run_id: None,
            attempt_id: None,
            policy_version: None,
            payload,
        }
    }

    /// Links the event to a run.
    pub const fn for_run(mut self, run_id: RunId) -> Self {
        self.run_id = Some(run_id);
        self
    }

    /// Links the event to an attempt.
    pub const fn for_attempt(mut self, attempt_id: AttemptId) -> Self {
        self.attempt_id = Some(attempt_id);
        self
    }

    /// Records the policy version in force.
    pub const fn with_policy(mut self, version: PolicyVersion) -> Self {
        self.policy_version = Some(version);
        self
    }

    /// Returns the stable type of the event.
    pub const fn kind(&self) -> EventKind {
        self.payload.kind()
    }
}

/// Stable type of a fact, useful for filters and metrics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    /// Bot created.
    BotCreated,
    /// Bot updated.
    BotUpdated,
    /// Bot archived.
    BotArchived,
    /// Run created.
    RunCreated,
    /// Run state changed.
    RunStateChanged,
    /// Run accepted by a human.
    RunAccepted,
    /// Attempt iniciou.
    AttemptStarted,
    /// Attempt terminou.
    AttemptFinished,
    /// Approval requested.
    ApprovalRequested,
    /// Approval decided.
    ApprovalDecided,
    /// Approval consumed.
    ApprovalConsumed,
    /// Approval expired.
    ApprovalExpired,
    /// Approval superseded by another payload.
    ApprovalSuperseded,
    /// Artifact recorded.
    ArtifactRecorded,
    /// Memory recorded.
    MemoryRecorded,
    /// Memory verified or rejected.
    MemoryVerified,
    /// Memory archived.
    MemoryArchived,
    /// Schedule created.
    ScheduleCreated,
    /// Schedule state changed.
    ScheduleStateChanged,
    /// Schedule occurrence processed.
    ScheduleFired,
}

/// Typed payload. The `type` tag and the `data` field close the JSON schema.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type", content = "data")]
pub enum EventPayload {
    /// Bot created.
    BotCreated { bot_id: BotId },
    /// Bot configuration updated.
    BotUpdated {
        /// Bot updated.
        bot_id: BotId,
        /// New policy version.
        policy_version: PolicyVersion,
    },
    /// Bot archived.
    BotArchived {
        /// Bot archived.
        bot_id: BotId,
    },
    /// Run created; records only the canonical spec, never the task.
    RunCreated {
        /// Run created.
        run_id: RunId,
        /// Trigger without prompt.
        trigger: RunTrigger,
        /// Hash of the task, criteria and snapshot.
        spec_hash: crate::hash::ContentHash,
    },
    /// Run state change.
    RunStateChanged {
        /// Previous state.
        from: RunState,
        /// New state.
        to: RunState,
        /// Short reason code.
        reason: ReasonCode,
    },
    /// Human acceptance, separate from technical completion.
    RunAccepted {
        /// Run aceito.
        run_id: RunId,
        /// Human who accepted.
        accepted_by: HumanId,
    },
    /// Attempt iniciou.
    AttemptStarted {
        /// Attempt started.
        attempt_id: AttemptId,
        /// Attempt number.
        number: u8,
    },
    /// Attempt terminou.
    AttemptFinished {
        /// Attempt ended.
        attempt_id: AttemptId,
        /// Structured reason for the end.
        finish_reason: FinishReason,
    },
    /// Approval request without the external payload.
    ApprovalRequested {
        /// Approval requested.
        approval_id: ApprovalId,
        /// Attempt that requested the action.
        attempt_id: AttemptId,
        /// Action type.
        action: Action,
        /// Hash of the exact payload.
        payload_hash: crate::hash::ContentHash,
        /// Requested scope.
        scope: ApprovalScope,
        /// Absolute expiration.
        expires_at: Timestamp,
        /// Short reason code.
        reason_code: ReasonCode,
        /// Policy version.
        policy_version: PolicyVersion,
    },
    /// Human decision recorded.
    ApprovalDecided {
        /// Approval decided.
        approval_id: ApprovalId,
        /// Human who decided.
        decided_by: HumanId,
        /// Status resultante.
        status: crate::model::approval::ApprovalStatus,
        /// Justificativa curta.
        decision_reason: ReasonCode,
    },
    /// Approved payload was consumed.
    ApprovalConsumed {
        /// Approval consumed.
        approval_id: ApprovalId,
        /// Exact hash consumed.
        payload_hash: crate::hash::ContentHash,
        /// Applied scope.
        scope: ApprovalScope,
    },
    /// Approval expired.
    ApprovalExpired {
        /// Approval expired.
        approval_id: ApprovalId,
    },
    /// Approval superseded by a different payload.
    ApprovalSuperseded {
        /// Approval superseded.
        approval_id: ApprovalId,
        /// New approval that supersedes it.
        superseded_by: ApprovalId,
    },
    /// Artifact recorded, without binary content.
    ArtifactRecorded {
        /// Artifact recorded.
        artifact_id: ArtifactId,
        /// Attempt produtor.
        attempt_id: AttemptId,
        /// Artifact type.
        kind: ArtifactKind,
        /// Content hash.
        content_hash: crate::hash::ContentHash,
        /// Size in bytes.
        size_bytes: u64,
    },
    /// Memory recorded, without content.
    MemoryRecorded {
        /// Memory recorded.
        memory_id: MemoryId,
        /// Memory scope.
        scope: MemoryScope,
        /// Memory type.
        kind: MemoryKind,
        /// Source without content.
        origin: MemoryOrigin,
        /// Initial confidence.
        confidence: u8,
        /// Initial verification.
        verification: Verification,
    },
    /// Memory verified or rejected by a human.
    MemoryVerified {
        /// Memory reviewed.
        memory_id: MemoryId,
        /// Reviewing human.
        verified_by: HumanId,
        /// Review result.
        verification: Verification,
    },
    /// Memory archived.
    MemoryArchived {
        /// Memory archived.
        memory_id: MemoryId,
    },
    /// Schedule created.
    ScheduleCreated {
        /// Schedule created.
        schedule_id: ScheduleId,
    },
    /// Schedule state changed.
    ScheduleStateChanged {
        /// Schedule changed.
        schedule_id: ScheduleId,
        /// Previous state.
        from: ScheduleState,
        /// New state.
        to: ScheduleState,
    },
    /// Schedule occurrence processed.
    ScheduleFired {
        /// Unique key of the occurrence.
        occurrence: crate::model::OccurrenceKey,
        /// Processing result.
        outcome: ScheduleOutcome,
    },
}

impl EventPayload {
    /// Returns the stable type of the payload.
    pub const fn kind(&self) -> EventKind {
        match self {
            Self::BotCreated { .. } => EventKind::BotCreated,
            Self::BotUpdated { .. } => EventKind::BotUpdated,
            Self::BotArchived { .. } => EventKind::BotArchived,
            Self::RunCreated { .. } => EventKind::RunCreated,
            Self::RunStateChanged { .. } => EventKind::RunStateChanged,
            Self::RunAccepted { .. } => EventKind::RunAccepted,
            Self::AttemptStarted { .. } => EventKind::AttemptStarted,
            Self::AttemptFinished { .. } => EventKind::AttemptFinished,
            Self::ApprovalRequested { .. } => EventKind::ApprovalRequested,
            Self::ApprovalDecided { .. } => EventKind::ApprovalDecided,
            Self::ApprovalConsumed { .. } => EventKind::ApprovalConsumed,
            Self::ApprovalExpired { .. } => EventKind::ApprovalExpired,
            Self::ApprovalSuperseded { .. } => EventKind::ApprovalSuperseded,
            Self::ArtifactRecorded { .. } => EventKind::ArtifactRecorded,
            Self::MemoryRecorded { .. } => EventKind::MemoryRecorded,
            Self::MemoryVerified { .. } => EventKind::MemoryVerified,
            Self::MemoryArchived { .. } => EventKind::MemoryArchived,
            Self::ScheduleCreated { .. } => EventKind::ScheduleCreated,
            Self::ScheduleStateChanged { .. } => EventKind::ScheduleStateChanged,
            Self::ScheduleFired { .. } => EventKind::ScheduleFired,
        }
    }

    /// Returns the action type, exclusively for approval events.
    pub fn approval_action(&self) -> Option<Action> {
        match self {
            Self::ApprovalRequested { action, .. } => Some(*action),
            _ => None,
        }
    }
}

/// Result of processing a schedule occurrence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleOutcome {
    /// A run must be created for the occurrence.
    Fire,
    /// The occurrence was missed and ignored.
    Skip,
}

/// Helper for tests and adapters to build metadata without global IDs.
pub fn event_meta(
    event_id: EventId,
    occurred_at: Timestamp,
    correlation_id: CorrelationId,
) -> EventMeta {
    EventMeta {
        event_id,
        occurred_at,
        correlation_id,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hash::ContentHash;
    use crate::model::approval::{ActionPayload, ApprovalStatus};
    use crate::model::memory::{MemoryKind, MemoryScope, Verification};
    use ulid::Ulid;

    fn id<T: From<Ulid>>(value: u64) -> T {
        T::from(Ulid::from_parts(1, value.into()))
    }

    #[test]
    fn all_payloads_roundtrip_json() {
        let bot: BotId = id(1);
        let run: RunId = id(2);
        let attempt: AttemptId = id(3);
        let approval: ApprovalId = id(4);
        let artifact: ArtifactId = id(5);
        let memory: MemoryId = id(6);
        let schedule: ScheduleId = id(7);
        let human = HumanId::new("user-1").unwrap();
        let reason = ReasonCode::new("requested").unwrap();
        let payloads = [
            EventPayload::BotCreated { bot_id: bot },
            EventPayload::BotUpdated {
                bot_id: bot,
                policy_version: PolicyVersion::new(1),
            },
            EventPayload::BotArchived { bot_id: bot },
            EventPayload::RunCreated {
                run_id: run,
                trigger: RunTrigger::Manual,
                spec_hash: ContentHash::compute_bytes(b"spec"),
            },
            EventPayload::RunStateChanged {
                from: RunState::Running,
                to: RunState::NeedsReview,
                reason: reason.clone(),
            },
            EventPayload::RunAccepted {
                run_id: run,
                accepted_by: human.clone(),
            },
            EventPayload::AttemptStarted {
                attempt_id: attempt,
                number: 1,
            },
            EventPayload::AttemptFinished {
                attempt_id: attempt,
                finish_reason: FinishReason::Exited(0),
            },
            EventPayload::ApprovalRequested {
                approval_id: approval,
                attempt_id: attempt,
                action: Action::Deploy,
                payload_hash: ContentHash::compute_bytes(b"payload"),
                scope: ApprovalScope::Once,
                expires_at: Timestamp::from_millis(20),
                reason_code: reason.clone(),
                policy_version: PolicyVersion::new(1),
            },
            EventPayload::ApprovalDecided {
                approval_id: approval,
                decided_by: human.clone(),
                status: ApprovalStatus::ApprovedOnce,
                decision_reason: reason.clone(),
            },
            EventPayload::ApprovalConsumed {
                approval_id: approval,
                payload_hash: ContentHash::compute_bytes(b"payload"),
                scope: ApprovalScope::Once,
            },
            EventPayload::ApprovalExpired {
                approval_id: approval,
            },
            EventPayload::ApprovalSuperseded {
                approval_id: approval,
                superseded_by: id(8),
            },
            EventPayload::ArtifactRecorded {
                artifact_id: artifact,
                attempt_id: attempt,
                kind: ArtifactKind::Report,
                content_hash: ContentHash::compute_bytes(b"artifact"),
                size_bytes: 10,
            },
            EventPayload::MemoryRecorded {
                memory_id: memory,
                scope: MemoryScope::Bot(bot),
                kind: MemoryKind::Fact,
                origin: MemoryOrigin::External,
                confidence: 10,
                verification: Verification::Unverified,
            },
            EventPayload::MemoryVerified {
                memory_id: memory,
                verified_by: human,
                verification: Verification::Verified,
            },
            EventPayload::MemoryArchived { memory_id: memory },
            EventPayload::ScheduleCreated {
                schedule_id: schedule,
            },
            EventPayload::ScheduleStateChanged {
                schedule_id: schedule,
                from: ScheduleState::Enabled,
                to: ScheduleState::Paused,
            },
            EventPayload::ScheduleFired {
                occurrence: crate::model::OccurrenceKey {
                    schedule_id: schedule,
                    scheduled_for: Timestamp::from_millis(10),
                },
                outcome: ScheduleOutcome::Skip,
            },
        ];
        let meta = event_meta(id(100), Timestamp::from_millis(1), id(101));
        for payload in payloads {
            let event = DomainEvent::new(payload.clone(), bot, meta).for_run(run);
            let encoded = serde_json::to_string(&event).unwrap();
            let decoded: DomainEvent = serde_json::from_str(&encoded).unwrap();
            assert_eq!(decoded, event);
            assert_eq!(decoded.kind(), payload.kind());
        }
    }

    #[test]
    fn event_debug_does_not_leak_external_payload() {
        let payload = ActionPayload::Push {
            workspace: "/workspace/private".into(),
            remote: "origin".into(),
            branch: "secret-branch".into(),
            commit: "a".repeat(40),
        };
        let event = EventPayload::ApprovalRequested {
            approval_id: id(1),
            attempt_id: id(2),
            action: payload.action(),
            payload_hash: ContentHash::compute_json(&payload).unwrap(),
            scope: ApprovalScope::Run,
            expires_at: Timestamp::from_millis(10),
            reason_code: ReasonCode::new("external_write").unwrap(),
            policy_version: PolicyVersion::new(1),
        };
        let rendered = format!("{event:?}");
        assert!(!rendered.contains("secret-branch"));
        assert!(!rendered.contains("/workspace/private"));
    }
}
