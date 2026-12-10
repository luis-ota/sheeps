//! Store boundary DTOs for chat.
//!
//! Value types and enums come from the domain (`sheeps_core::chat`), so the
//! store never re-implements the queue machine, the turn lifecycle or the
//! canonical command. Only the persisted shape differs.

use serde::{Deserialize, Serialize};
use sheeps_chat_proof::CommandEvidence;
use sheeps_core::chat::{
    AckEvidence, ChatApproval, ChatApprovalId, ChatEventId, DecisionScope, Grant, MessageId,
    Origin, Part, PartId, QueueItemId, QueueState, SessionId, SessionState,
};
use sheeps_core::ids::BotId;
use sheeps_core::time::Timestamp;

/// New chat session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewChatSession {
    pub id: SessionId,
    pub flock_id: String,
    pub bot_id: String,
    pub title: String,
    pub adapter_id: String,
    pub created_at: Timestamp,
}

/// Persisted session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatSessionRecord {
    pub id: SessionId,
    pub flock_id: String,
    /// Display name of the sheep (the `--bot` value). Not an identity.
    pub bot_id: String,
    /// Registered identity of the sheep, pinned when the session was opened
    /// while the sheep existed in `bots`. Never overwritten once set.
    pub sheep_bot_id: Option<BotId>,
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

/// Explicit state of the adapter binding. Never inferred from the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatConnection {
    Ok,
    Disconnected,
    Unknown,
}

impl ChatConnection {
    /// Canonical stored word; also the serde representation.
    pub const fn word(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Disconnected => "disconnected",
            Self::Unknown => "unknown",
        }
    }

    /// Parses the canonical stored word.
    pub fn from_word(raw: &str) -> Option<Self> {
        match raw {
            "ok" => Some(Self::Ok),
            "disconnected" => Some(Self::Disconnected),
            "unknown" => Some(Self::Unknown),
            _ => None,
        }
    }
}

/// New part of a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewChatPart {
    pub id: PartId,
    pub ordinal: u32,
    pub part: Part,
}

/// Persisted part.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatPartRecord {
    pub id: PartId,
    pub ordinal: u32,
    pub part: Part,
}

/// New message, still without a sequence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewChatMessage {
    pub id: MessageId,
    pub turn_id: Option<sheeps_core::chat::TurnId>,
    pub origin: Origin,
    pub author_id: Option<String>,
    pub reply_to: Option<MessageId>,
    pub parts: Vec<NewChatPart>,
    pub created_at: Timestamp,
}

/// Persisted message with parts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatMessageRecord {
    pub id: MessageId,
    pub session_id: SessionId,
    pub seq: u64,
    pub turn_id: Option<sheeps_core::chat::TurnId>,
    pub origin: Origin,
    pub author_id: Option<String>,
    pub reply_to: Option<MessageId>,
    pub created_at: Timestamp,
    pub parts: Vec<ChatPartRecord>,
}

/// New delivery item; the sequence comes from the message counter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewQueueItem {
    pub id: QueueItemId,
    pub body: String,
    pub created_at: Timestamp,
    pub retry_of: Option<QueueItemId>,
}

/// Persisted delivery item.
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

/// Submission of a human message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubmitChatMessage {
    pub session_id: SessionId,
    pub message: NewChatMessage,
    /// Present for human messages; absent for sheep/system.
    pub queue: Option<NewQueueItem>,
}

/// Result of the transactional submission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubmitChatOutcome {
    pub message: ChatMessageRecord,
    pub queue_item: Option<QueueItemRecord>,
}

/// Result of a gate decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatDecisionOutcome {
    pub approval: ChatApproval,
    pub grant: Option<Grant>,
}

/// Timeline page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatTimelinePage {
    pub messages: Vec<ChatMessageRecord>,
    pub has_more: bool,
    pub last_seq: u64,
}

/// Mirrored composer draft.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatDraftRecord {
    pub session_id: SessionId,
    pub body: String,
    pub cursor: usize,
    pub updated_at: Timestamp,
}

/// UI replay event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatEventRecord {
    pub id: ChatEventId,
    pub session_id: SessionId,
    pub seq: u64,
    pub kind: String,
    pub payload: serde_json::Value,
    pub created_at: Timestamp,
}

/// Row of the chat audit trail.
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

/// Report of a reconciliation sweep.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ChatReconcileReport {
    pub items_unknown: u32,
    pub turns_unknown: u32,
    pub approvals_expired: u32,
    pub sessions_touched: u32,
}

/// Data for a new approval.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewChatApproval {
    pub approval: ChatApproval,
    pub flock_id: String,
}

/// Gate approval command. The proof replaces the old `command_visible` flag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecideChatApproval {
    pub approval_id: ChatApprovalId,
    pub scope: DecisionScope,
    pub decided_by: String,
    pub evidence: CommandEvidence,
    pub note: Option<String>,
    pub decided_at: Timestamp,
}

/// Gate denial command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DenyChatApproval {
    pub approval_id: ChatApprovalId,
    pub decided_by: String,
    pub evidence: CommandEvidence,
    pub note: Option<String>,
    pub decided_at: Timestamp,
}

/// Human resend of an `unknown` or `failed` item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResendChatItem {
    pub old_id: QueueItemId,
    pub new_item: NewQueueItem,
    pub message_id: MessageId,
    pub part_id: PartId,
    pub actor_id: String,
}

/// Kind of chat artifact stored in `chat_artifacts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatArtifactKind {
    DiffTurn,
    DiffWorking,
    DiffBranch,
    Log,
    Checks,
    Export,
    Review,
}

impl ChatArtifactKind {
    /// Canonical stored word.
    pub const fn word(self) -> &'static str {
        match self {
            Self::DiffTurn => "diff_turn",
            Self::DiffWorking => "diff_working",
            Self::DiffBranch => "diff_branch",
            Self::Log => "log",
            Self::Checks => "checks",
            Self::Export => "export",
            Self::Review => "review",
        }
    }

    /// Parses the canonical stored word.
    pub fn from_word(raw: &str) -> Option<Self> {
        match raw {
            "diff_turn" => Some(Self::DiffTurn),
            "diff_working" => Some(Self::DiffWorking),
            "diff_branch" => Some(Self::DiffBranch),
            "log" => Some(Self::Log),
            "checks" => Some(Self::Checks),
            "export" => Some(Self::Export),
            "review" => Some(Self::Review),
            _ => None,
        }
    }
}

/// Input to store a chat artifact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewChatArtifact {
    pub id: String,
    pub session_id: SessionId,
    pub turn_id: Option<sheeps_core::chat::TurnId>,
    pub kind: ChatArtifactKind,
    pub title: Option<String>,
    pub media_type: String,
    pub content: String,
    pub metadata: serde_json::Value,
    pub created_at: Timestamp,
}

/// Persisted chat artifact record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatArtifactRecord {
    pub id: String,
    pub session_id: SessionId,
    pub turn_id: Option<sheeps_core::chat::TurnId>,
    pub kind: ChatArtifactKind,
    pub title: Option<String>,
    pub media_type: String,
    pub content: String,
    pub content_hash: crate::Sha256Hash,
    pub size_bytes: u64,
    pub metadata: serde_json::Value,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// Persisted adapter manifest record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterManifestRecord {
    pub adapter_id: String,
    pub adapter_version: String,
    pub manifest: serde_json::Value,
    pub manifest_hash: crate::Sha256Hash,
    pub fetched_at: Timestamp,
}

/// Persisted event cursor for a chat session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventCursorRecord {
    pub session_id: SessionId,
    pub core_id: String,
    pub last_core_seq: u64,
}

/// Report of a boot I1–I10 invariant check and `core_id` reconciliation.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ChatBootReconcileReport {
    pub base: ChatReconcileReport,
    pub cursors_invalidated: u32,
    pub violations_detected: u32,
    pub sessions_frozen_unknown: u32,
}
