//! DTOs da fronteira do store para o chat.
//!
//! Os enums e estruturas de valor vêm do domínio (`sheeps_core::chat`), então
//! o store não reimplementa a máquina de estados nem a canonicalização do
//! comando. O que muda é apenas o formato persistido.

use sheeps_core::chat::{
    AckEvidence, ActionCommand, ChatApproval, ChatApprovalId, ChatEventId, DecisionScope, Grant,
    MessageId, Origin, Part, PartId, QueueItemId, QueueState, RiskClass, SessionId, SessionState,
    TurnId,
};
use sheeps_core::time::Timestamp;

/// Sessão nova de chat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewChatSession {
    pub id: SessionId,
    pub flock_id: String,
    pub bot_id: String,
    pub title: String,
    pub adapter_id: String,
    pub created_at: Timestamp,
}

/// Sessão persistida.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatSessionRecord {
    pub id: SessionId,
    pub flock_id: String,
    pub bot_id: String,
    pub title: String,
    pub state: SessionState,
    pub paused: bool,
    pub connection: ChatConnection,
    pub adapter_id: String,
    pub terminal_binding: Option<serde_json::Value>,
    pub terminal_generation: u32,
    pub last_seq: u64,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    pub archived_at: Option<Timestamp>,
}

/// Estado explícito do vínculo com o adaptador. Não é inferido da tela.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatConnection {
    Ok,
    Disconnected,
    Unknown,
}

impl ChatConnection {
    pub const fn word(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Disconnected => "disconnected",
            Self::Unknown => "unknown",
        }
    }
}

/// Parte nova de uma mensagem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewChatPart {
    pub id: PartId,
    pub ordinal: u32,
    pub part: Part,
}

/// Parte persistida.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatPartRecord {
    pub id: PartId,
    pub ordinal: u32,
    pub part: Part,
}

/// Mensagem nova, ainda sem sequência.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewChatMessage {
    pub id: MessageId,
    pub turn_id: Option<TurnId>,
    pub origin: Origin,
    pub author_id: Option<String>,
    pub reply_to: Option<MessageId>,
    pub parts: Vec<NewChatPart>,
    pub created_at: Timestamp,
}

/// Mensagem persistida com partes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatMessageRecord {
    pub id: MessageId,
    pub session_id: SessionId,
    pub seq: u64,
    pub turn_id: Option<TurnId>,
    pub origin: Origin,
    pub author_id: Option<String>,
    pub reply_to: Option<MessageId>,
    pub created_at: Timestamp,
    pub parts: Vec<ChatPartRecord>,
}

/// Item novo de entrega; a sequência vem do mesmo contador da mensagem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewQueueItem {
    pub id: QueueItemId,
    pub body: String,
    pub created_at: Timestamp,
    pub retry_of: Option<QueueItemId>,
}

/// Item de entrega persistido.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueItemRecord {
    pub id: QueueItemId,
    pub session_id: SessionId,
    pub seq: u64,
    pub state: QueueState,
    pub body: String,
    pub dispatch_attempts: u32,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    pub dispatched_at: Option<Timestamp>,
    pub acked_at: Option<Timestamp>,
    pub ack_deadline_at: Option<Timestamp>,
    pub cancel_requested_at: Option<Timestamp>,
    pub retry_of: Option<QueueItemId>,
    pub nonce: Option<String>,
    pub ack_evidence: Option<AckEvidence>,
}

/// Pedido de submissão de mensagem humana.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubmitChatMessage {
    pub session_id: SessionId,
    pub message: NewChatMessage,
    /// Presente para mensagens humanas; ausente para sheep/system.
    pub queue: Option<NewQueueItem>,
}

/// Resultado da submissão transacional.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubmitChatOutcome {
    pub message: ChatMessageRecord,
    pub queue_item: Option<QueueItemRecord>,
}

/// Turno novo, criado quando a escrita é aceita.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewChatTurn {
    pub id: TurnId,
    pub session_id: SessionId,
    pub request_message_id: MessageId,
    pub queue_item_id: QueueItemId,
    pub attempt: u32,
    pub nonce: String,
    pub created_at: Timestamp,
}

/// Estado do turno.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnState {
    Pending,
    Running,
    Completed,
    Failed,
    Cancelled,
    Unknown,
}

impl TurnState {
    pub const fn word(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Unknown => "unknown",
        }
    }

    pub const fn is_open(self) -> bool {
        matches!(self, Self::Pending | Self::Running)
    }
}

/// Desfecho declarado de um turno.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnOutcome {
    Succeeded,
    Failed,
    Cancelled,
    Unknown,
}

impl TurnOutcome {
    pub const fn word(self) -> &'static str {
        match self {
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Unknown => "unknown",
        }
    }
}

/// Turno persistido.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatTurnRecord {
    pub id: TurnId,
    pub session_id: SessionId,
    pub request_message_id: MessageId,
    pub queue_item_id: QueueItemId,
    pub attempt: u32,
    pub state: TurnState,
    pub outcome: Option<TurnOutcome>,
    pub nonce: String,
    pub started_at: Option<Timestamp>,
    pub ended_at: Option<Timestamp>,
    pub exit_code: Option<i32>,
    pub error_class: Option<String>,
    pub ack_evidence: Option<AckEvidence>,
    pub created_at: Timestamp,
}

/// Resultado de uma decisão de gate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatDecisionOutcome {
    pub approval: ChatApproval,
    pub grant: Option<Grant>,
}

/// Página de timeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatTimelinePage {
    pub messages: Vec<ChatMessageRecord>,
    pub has_more: bool,
    pub last_seq: u64,
}

/// Rascunho espelhado do composer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatDraftRecord {
    pub session_id: SessionId,
    pub body: String,
    pub cursor: usize,
    pub updated_at: Timestamp,
}

/// Evento de replay da UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatEventRecord {
    pub id: ChatEventId,
    pub session_id: SessionId,
    pub seq: u64,
    pub kind: String,
    pub payload: serde_json::Value,
    pub created_at: Timestamp,
}

/// Linha da trilha de auditoria do chat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatAuditRecord {
    pub id: String,
    pub at: Timestamp,
    pub actor_kind: String,
    pub actor_id: Option<String>,
    pub kind: String,
    pub subject: serde_json::Value,
    pub prev_hash: String,
    pub hash: String,
}

/// Relatório da varredura de reconciliação.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ChatReconcileReport {
    pub items_unknown: u32,
    pub turns_unknown: u32,
    pub approvals_expired: u32,
    pub sessions_touched: u32,
}

/// Dados para uma aprovação nova.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewChatApproval {
    pub approval: ChatApproval,
    pub flock_id: String,
}

/// Comando de decisão de gate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecideChatApproval {
    pub approval_id: ChatApprovalId,
    pub scope: DecisionScope,
    pub decided_by: String,
    pub command_visible: bool,
    pub note: Option<String>,
    pub decided_at: Timestamp,
}

/// Comando de negação.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DenyChatApproval {
    pub approval_id: ChatApprovalId,
    pub decided_by: String,
    pub command_visible: bool,
    pub note: Option<String>,
    pub decided_at: Timestamp,
}

/// Risco e comando para pedir um gate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateRequestRecord {
    pub command: ActionCommand,
    pub risk: RiskClass,
}

/// Reenvio humano de um item `unknown` ou `failed`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResendChatItem {
    pub old_id: QueueItemId,
    pub new_item: NewQueueItem,
    pub message_id: MessageId,
    pub part_id: PartId,
    pub actor_id: String,
}
