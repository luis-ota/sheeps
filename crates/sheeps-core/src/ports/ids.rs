//! Geração centralizada de identidades.

use ulid::Ulid;

use crate::chat::ids::{
    AuditId, ChatApprovalId, ChatEventId, GrantId, MessageId, PartId, QueueItemId, SessionId,
    TurnId,
};
use crate::error::DomainResult;
use crate::ids::{
    ApprovalId, ArtifactId, AttemptId, BotId, CorrelationId, EventId, MemoryId, RunId, ScheduleId,
};

/// Porta object-safe para criar IDs. Persistência e testes devem injetar um
/// gerador determinístico; produção pode usar [`UlidIdGenerator`].
pub trait IdGenerator {
    /// Cria um ID de bot.
    fn bot_id(&mut self) -> DomainResult<BotId>;
    /// Cria um ID de run.
    fn run_id(&mut self) -> DomainResult<RunId>;
    /// Cria um ID de attempt.
    fn attempt_id(&mut self) -> DomainResult<AttemptId>;
    /// Cria um ID de aprovação.
    fn approval_id(&mut self) -> DomainResult<ApprovalId>;
    /// Cria um ID de artefato.
    fn artifact_id(&mut self) -> DomainResult<ArtifactId>;
    /// Cria um ID de memória.
    fn memory_id(&mut self) -> DomainResult<MemoryId>;
    /// Cria um ID de schedule.
    fn schedule_id(&mut self) -> DomainResult<ScheduleId>;
    /// Cria um ID de evento.
    fn event_id(&mut self) -> DomainResult<EventId>;
    /// Cria um ID de correlação.
    fn correlation_id(&mut self) -> DomainResult<CorrelationId>;
    /// Cria um ID de sessão de chat.
    fn session_id(&mut self) -> DomainResult<SessionId>;
    /// Cria um ID de mensagem.
    fn message_id(&mut self) -> DomainResult<MessageId>;
    /// Cria um ID de parte de mensagem.
    fn part_id(&mut self) -> DomainResult<PartId>;
    /// Cria um ID de turno.
    fn turn_id(&mut self) -> DomainResult<TurnId>;
    /// Cria um ID de item de fila.
    fn queue_item_id(&mut self) -> DomainResult<QueueItemId>;
    /// Cria um ID de gate do chat.
    fn chat_approval_id(&mut self) -> DomainResult<ChatApprovalId>;
    /// Cria um ID de grant.
    fn grant_id(&mut self) -> DomainResult<GrantId>;
    /// Cria um ID de evento da UI.
    fn chat_event_id(&mut self) -> DomainResult<ChatEventId>;
    /// Cria um ID de auditoria.
    fn audit_id(&mut self) -> DomainResult<AuditId>;
}

/// Gerador de produção baseado em ULIDs aleatórios.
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
