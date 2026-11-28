//! Memory informs, but never widens permissions or takes part in policy.

use serde::{Deserialize, Serialize};

use crate::error::{DomainError, DomainResult};
use crate::events::{DomainEvent, EventMeta, EventPayload};
use crate::ids::{BotId, MemoryId, RunId};
use crate::model::{ActorId, Confidence, HumanId, contains_secret_marker, validate_nonempty};
use crate::time::Timestamp;

/// Memory scope; the MVP only knows bots.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "id")]
pub enum MemoryScope {
    /// Memory of a specific bot.
    Bot(BotId),
}

/// Knowledge type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryKind {
    /// Fato.
    Fact,
    /// Decision.
    Decision,
    /// Preference.
    Preference,
    /// Lesson learned.
    Lesson,
    /// Procedimento.
    Procedure,
}

/// Source without sensitive content.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "id")]
pub enum MemoryOrigin {
    /// Humano.
    Human(HumanId),
    /// Run.
    Run(RunId),
    /// Untrusted external source.
    External,
}

/// Verification status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verification {
    /// Not reviewed yet.
    Unverified,
    /// Verified by a human.
    Verified,
    /// Rejected by a human.
    Rejected,
}

/// Maximum size of a memory's content.
pub const MAX_MEMORY_CONTENT_LEN: usize = 16_384;

/// Persistent memory. `Debug` and events never include the content.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Memory {
    /// Memory ID.
    pub id: MemoryId,
    /// Scope.
    pub scope: MemoryScope,
    /// Type.
    pub kind: MemoryKind,
    /// Persistent content, never recorded in events/logs.
    pub content: String,
    /// Origem.
    pub origin: MemoryOrigin,
    /// Confidence from 0 to 100.
    pub confidence: Confidence,
    /// Verification.
    pub verification: Verification,
    /// Creation.
    pub created_at: Timestamp,
    /// Last update.
    pub updated_at: Timestamp,
    /// Arquivamento.
    pub archived_at: Option<Timestamp>,
}

impl std::fmt::Debug for Memory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Memory")
            .field("id", &self.id)
            .field("scope", &self.scope)
            .field("kind", &self.kind)
            .field("content", &"[REDACTED]")
            .field("origin", &self.origin)
            .field("confidence", &self.confidence)
            .field("verification", &self.verification)
            .field("created_at", &self.created_at)
            .field("updated_at", &self.updated_at)
            .field("archived_at", &self.archived_at)
            .finish()
    }
}

impl Memory {
    /// Creates a memory. External origin is born unverified.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: MemoryId,
        scope: MemoryScope,
        kind: MemoryKind,
        content: String,
        origin: MemoryOrigin,
        confidence: Confidence,
        now: Timestamp,
        meta: EventMeta,
    ) -> DomainResult<(Self, DomainEvent)> {
        validate_nonempty("memory_content", &content, MAX_MEMORY_CONTENT_LEN)?;
        if contains_secret_marker(&content) {
            return Err(DomainError::invalid_value("memory_content"));
        }
        if confidence.as_u8() > 100 {
            return Err(DomainError::invalid_value("confidence"));
        }
        let verification = Verification::Unverified;
        let memory = Self {
            id,
            scope,
            kind,
            content,
            origin,
            confidence,
            verification,
            created_at: now,
            updated_at: now,
            archived_at: None,
        };
        let MemoryScope::Bot(bot_id) = scope;
        let event = DomainEvent::new(
            EventPayload::MemoryRecorded {
                memory_id: memory.id,
                scope: memory.scope,
                kind: memory.kind,
                origin: memory.origin.clone(),
                confidence: memory.confidence.as_u8(),
                verification: memory.verification,
            },
            bot_id,
            meta,
        );
        Ok((memory, event))
    }

    /// Validates a rehydrated record, including secret markers.
    pub fn validate(&self) -> DomainResult<()> {
        validate_nonempty("memory_content", &self.content, MAX_MEMORY_CONTENT_LEN)?;
        if contains_secret_marker(&self.content) {
            return Err(DomainError::invalid_value("memory_content"));
        }
        if self.confidence.as_u8() > 100 {
            return Err(DomainError::invalid_value("confidence"));
        }
        if self.updated_at < self.created_at
            || self
                .archived_at
                .is_some_and(|archived_at| archived_at < self.created_at)
        {
            return Err(DomainError::invalid_value("memory_timestamp"));
        }
        Ok(())
    }

    /// Verifies or rejects a memory. Only a human can review.
    pub fn review(
        &mut self,
        actor: ActorId,
        verification: Verification,
        now: Timestamp,
        meta: EventMeta,
    ) -> DomainResult<Option<DomainEvent>> {
        self.validate()?;
        if self.archived_at.is_some() {
            return Err(DomainError::invalid_transition(
                "memory", "archived", "reviewed",
            ));
        }
        if verification == Verification::Unverified {
            return Err(DomainError::invalid_value("verification"));
        }
        let human = match actor {
            ActorId::Human(human) => human,
            ActorId::Bot(_) => return Err(DomainError::NotHumanApprover),
        };
        if now < self.updated_at {
            return Err(DomainError::invalid_value("updated_at"));
        }
        if self.verification == verification {
            return Ok(None);
        }
        self.verification = verification;
        self.updated_at = now;
        let MemoryScope::Bot(bot_id) = self.scope;
        Ok(Some(DomainEvent::new(
            EventPayload::MemoryVerified {
                memory_id: self.id,
                verified_by: human,
                verification,
            },
            bot_id,
            meta,
        )))
    }

    /// Archives/forgets idempotently.
    pub fn archive(
        &mut self,
        now: Timestamp,
        meta: EventMeta,
    ) -> DomainResult<Option<DomainEvent>> {
        self.validate()?;
        if self.archived_at.is_some() {
            return Ok(None);
        }
        if now < self.updated_at {
            return Err(DomainError::invalid_value("archived_at"));
        }
        self.archived_at = Some(now);
        self.updated_at = now;
        let MemoryScope::Bot(bot_id) = self.scope;
        Ok(Some(DomainEvent::new(
            EventPayload::MemoryArchived { memory_id: self.id },
            bot_id,
            meta,
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::{CorrelationId, EventId};
    use ulid::Ulid;

    fn memory(origin: MemoryOrigin, content: &str) -> DomainResult<Memory> {
        Memory::new(
            MemoryId::from(Ulid::from_parts(1, 1)),
            MemoryScope::Bot(BotId::from(Ulid::from_parts(1, 2))),
            MemoryKind::Fact,
            content.into(),
            origin,
            Confidence::new(50).unwrap(),
            Timestamp::from_millis(10),
            meta(10),
        )
        .map(|(memory, _)| memory)
    }

    fn meta(now: u64) -> EventMeta {
        EventMeta {
            event_id: EventId::from(Ulid::from_parts(1, now.into())),
            occurred_at: Timestamp::from_millis(now),
            correlation_id: CorrelationId::from(Ulid::from_parts(1, (now + 1).into())),
        }
    }

    #[test]
    fn external_is_born_unverified() {
        let value = memory(MemoryOrigin::External, "fato externo").unwrap();
        assert_eq!(value.verification, Verification::Unverified);
    }

    #[test]
    fn verification_requires_human() {
        let mut value = memory(MemoryOrigin::External, "fato externo").unwrap();
        let bot = BotId::from(Ulid::from_parts(1, 2));
        assert_eq!(
            value
                .review(
                    ActorId::Bot(bot),
                    Verification::Verified,
                    Timestamp::from_millis(20),
                    meta(20),
                )
                .unwrap_err(),
            DomainError::NotHumanApprover
        );
        value
            .review(
                ActorId::Human(HumanId::new("user-1").unwrap()),
                Verification::Verified,
                Timestamp::from_millis(20),
                meta(20),
            )
            .unwrap();
        assert_eq!(value.verification, Verification::Verified);
    }

    #[test]
    fn secrets_rejected_without_echo_in_model() {
        for content in ["secret://value", "sk-super-secret", "token ghp_abcdef"] {
            let error = match memory(MemoryOrigin::External, content) {
                Ok(_) => panic!("memory with a secret should have been rejected"),
                Err(error) => error,
            };
            let rendered = format!("{error:?} {error}");
            assert!(rendered.contains("memory_content"));
            assert!(!rendered.contains("secret://value"));
            assert!(!rendered.contains("sk-super-secret"));
            assert!(!rendered.contains("ghp_abcdef"));
        }
    }

    #[test]
    fn arquivamento_e_idempotente() {
        let mut value = memory(MemoryOrigin::External, "fato").unwrap();
        let first = value.archive(Timestamp::from_millis(20), meta(20)).unwrap();
        assert!(first.is_some());
        assert!(
            value
                .archive(Timestamp::from_millis(30), meta(30))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn debug_and_event_do_not_leak_content() {
        let (value, event) = Memory::new(
            MemoryId::from(Ulid::from_parts(1, 1)),
            MemoryScope::Bot(BotId::from(Ulid::from_parts(1, 2))),
            MemoryKind::Lesson,
            "private memory content".into(),
            MemoryOrigin::External,
            Confidence::new(10).unwrap(),
            Timestamp::from_millis(10),
            meta(10),
        )
        .unwrap();
        assert!(!format!("{value:?}").contains("private memory content"));
        assert!(
            !serde_json::to_string(&event)
                .unwrap()
                .contains("private memory content")
        );
    }
}
