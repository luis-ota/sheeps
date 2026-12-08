//! Centralized identity generation.

use ulid::Ulid;

use crate::chat::ids::{
    AuditId, ChatApprovalId, ChatEventId, GrantId, MessageId, PartId, QueueItemId, SessionId,
    TurnId,
};
use crate::error::DomainResult;
use crate::ids::{
    ApprovalId, ArtifactId, AttemptId, BotId, CorrelationId, EventId, MemoryId, RunId, ScheduleId,
};

/// Object-safe port for creating IDs. Persistence and tests must inject a
/// deterministic generator; production may use [`UlidIdGenerator`].
pub trait IdGenerator {
    /// Creates a bot ID.
    fn bot_id(&mut self) -> DomainResult<BotId>;
    /// Creates a run ID.
    fn run_id(&mut self) -> DomainResult<RunId>;
    /// Creates an attempt ID.
    fn attempt_id(&mut self) -> DomainResult<AttemptId>;
    /// Creates an approval ID.
    fn approval_id(&mut self) -> DomainResult<ApprovalId>;
    /// Creates an artifact ID.
    fn artifact_id(&mut self) -> DomainResult<ArtifactId>;
    /// Creates a memory ID.
    fn memory_id(&mut self) -> DomainResult<MemoryId>;
    /// Creates a schedule ID.
    fn schedule_id(&mut self) -> DomainResult<ScheduleId>;
    /// Creates an event ID.
    fn event_id(&mut self) -> DomainResult<EventId>;
    /// Creates a correlation ID.
    fn correlation_id(&mut self) -> DomainResult<CorrelationId>;
    /// Creates a chat session ID.
    fn session_id(&mut self) -> DomainResult<SessionId>;
    /// Creates a message ID.
    fn message_id(&mut self) -> DomainResult<MessageId>;
    /// Creates a message part ID.
    fn part_id(&mut self) -> DomainResult<PartId>;
    /// Creates a turn ID.
    fn turn_id(&mut self) -> DomainResult<TurnId>;
    /// Creates a queue item ID.
    fn queue_item_id(&mut self) -> DomainResult<QueueItemId>;
    /// Creates a chat gate ID.
    fn chat_approval_id(&mut self) -> DomainResult<ChatApprovalId>;
    /// Creates a grant ID.
    fn grant_id(&mut self) -> DomainResult<GrantId>;
    /// Creates a UI event ID.
    fn chat_event_id(&mut self) -> DomainResult<ChatEventId>;
    /// Creates an audit ID.
    fn audit_id(&mut self) -> DomainResult<AuditId>;
}

/// Production generator based on random ULIDs.
#[derive(Debug, Default, Clone, Copy)]
pub struct UlidIdGenerator;

impl IdGenerator for UlidIdGenerator {
    fn bot_id(&mut self) -> DomainResult<BotId> {
        Ok(BotId::from_ulid(Ulid::new()))
    }

    fn run_id(&mut self) -> DomainResult<RunId> {
        Ok(RunId::from_ulid(Ulid::new()))
    }

    fn attempt_id(&mut self) -> DomainResult<AttemptId> {
        Ok(AttemptId::from_ulid(Ulid::new()))
    }

    fn approval_id(&mut self) -> DomainResult<ApprovalId> {
        Ok(ApprovalId::from_ulid(Ulid::new()))
    }

    fn artifact_id(&mut self) -> DomainResult<ArtifactId> {
        Ok(ArtifactId::from_ulid(Ulid::new()))
    }

    fn memory_id(&mut self) -> DomainResult<MemoryId> {
        Ok(MemoryId::from_ulid(Ulid::new()))
    }

    fn schedule_id(&mut self) -> DomainResult<ScheduleId> {
        Ok(ScheduleId::from_ulid(Ulid::new()))
    }

    fn event_id(&mut self) -> DomainResult<EventId> {
        Ok(EventId::from_ulid(Ulid::new()))
    }

    fn correlation_id(&mut self) -> DomainResult<CorrelationId> {
        Ok(CorrelationId::from_ulid(Ulid::new()))
    }

    fn session_id(&mut self) -> DomainResult<SessionId> {
        Ok(SessionId::from_ulid(Ulid::new()))
    }

    fn message_id(&mut self) -> DomainResult<MessageId> {
        Ok(MessageId::from_ulid(Ulid::new()))
    }

    fn part_id(&mut self) -> DomainResult<PartId> {
        Ok(PartId::from_ulid(Ulid::new()))
    }

    fn turn_id(&mut self) -> DomainResult<TurnId> {
        Ok(TurnId::from_ulid(Ulid::new()))
    }

    fn queue_item_id(&mut self) -> DomainResult<QueueItemId> {
        Ok(QueueItemId::from_ulid(Ulid::new()))
    }

    fn chat_approval_id(&mut self) -> DomainResult<ChatApprovalId> {
        Ok(ChatApprovalId::from_ulid(Ulid::new()))
    }

    fn grant_id(&mut self) -> DomainResult<GrantId> {
        Ok(GrantId::from_ulid(Ulid::new()))
    }

    fn chat_event_id(&mut self) -> DomainResult<ChatEventId> {
        Ok(ChatEventId::from_ulid(Ulid::new()))
    }

    fn audit_id(&mut self) -> DomainResult<AuditId> {
        Ok(AuditId::from_ulid(Ulid::new()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ulid_id_generator_produces_distinct_ids_for_all_types() {
        let mut generator = UlidIdGenerator;

        assert_ne!(generator.bot_id().unwrap(), generator.bot_id().unwrap());
        assert_ne!(generator.run_id().unwrap(), generator.run_id().unwrap());
        assert_ne!(
            generator.attempt_id().unwrap(),
            generator.attempt_id().unwrap()
        );
        assert_ne!(
            generator.approval_id().unwrap(),
            generator.approval_id().unwrap()
        );
        assert_ne!(
            generator.artifact_id().unwrap(),
            generator.artifact_id().unwrap()
        );
        assert_ne!(
            generator.memory_id().unwrap(),
            generator.memory_id().unwrap()
        );
        assert_ne!(
            generator.schedule_id().unwrap(),
            generator.schedule_id().unwrap()
        );
        assert_ne!(generator.event_id().unwrap(), generator.event_id().unwrap());
        assert_ne!(
            generator.correlation_id().unwrap(),
            generator.correlation_id().unwrap()
        );
        assert_ne!(
            generator.session_id().unwrap(),
            generator.session_id().unwrap()
        );
        assert_ne!(
            generator.message_id().unwrap(),
            generator.message_id().unwrap()
        );
        assert_ne!(generator.part_id().unwrap(), generator.part_id().unwrap());
        assert_ne!(generator.turn_id().unwrap(), generator.turn_id().unwrap());
        assert_ne!(
            generator.queue_item_id().unwrap(),
            generator.queue_item_id().unwrap()
        );
        assert_ne!(
            generator.chat_approval_id().unwrap(),
            generator.chat_approval_id().unwrap()
        );
        assert_ne!(generator.grant_id().unwrap(), generator.grant_id().unwrap());
        assert_ne!(
            generator.chat_event_id().unwrap(),
            generator.chat_event_id().unwrap()
        );
        assert_ne!(generator.audit_id().unwrap(), generator.audit_id().unwrap());
    }
}
