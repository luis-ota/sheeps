//! Bot: persistent configuration and immutable snapshot for each run.

use std::fmt;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::error::{DomainError, DomainResult};
use crate::events::{DomainEvent, EventMeta, EventPayload};
use crate::ids::BotId;
use crate::model::{HumanId, validate_nonempty, validate_short_token};
use crate::policy::PolicySnapshot;
use crate::time::Timestamp;

/// Optional execution limits; when present they are positive.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunLimits {
    /// Total timeout in milliseconds.
    pub timeout_ms: Option<u64>,
    /// Maximum cost in millionths of the currency unit.
    pub max_cost_micros: Option<u64>,
    /// Maximum tokens.
    pub max_tokens: Option<u64>,
}

impl RunLimits {
    /// Validates positive limits.
    pub fn validate(&self) -> DomainResult<()> {
        for (field, value) in [
            ("timeout_ms", self.timeout_ms),
            ("max_cost_micros", self.max_cost_micros),
            ("max_tokens", self.max_tokens),
        ] {
            if value.is_some_and(|value| value == 0) {
                return Err(DomainError::invalid_value(field));
            }
        }
        Ok(())
    }
}

/// Provider configuration; never contains secrets.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderConfig {
    /// Provider adapter ID.
    pub adapter_id: String,
    /// Start command and arguments.
    pub argv: Vec<String>,
    /// Requested model.
    pub model: String,
}

impl ProviderConfig {
    /// Validates and creates the provider configuration.
    pub fn new(adapter_id: String, argv: Vec<String>, model: String) -> DomainResult<Self> {
        validate_short_token("adapter_id", &adapter_id, 128)?;
        validate_nonempty("model", &model, 256)?;
        if argv.is_empty() || argv.first().is_some_and(String::is_empty) {
            return Err(DomainError::invalid_value("argv"));
        }
        if argv
            .iter()
            .any(|arg| arg.contains('\0') || crate::model::contains_secret_marker(arg))
        {
            return Err(DomainError::invalid_value("argv"));
        }
        Ok(Self {
            adapter_id,
            argv,
            model,
        })
    }

    /// Validates a rehydrated record.
    pub fn validate(&self) -> DomainResult<()> {
        Self::new(
            self.adapter_id.clone(),
            self.argv.clone(),
            self.model.clone(),
        )
        .map(|_| ())
    }
}

impl fmt::Debug for ProviderConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProviderConfig")
            .field("adapter_id", &self.adapter_id)
            .field("argv", &"[REDACTED]")
            .field("model", &self.model)
            .finish()
    }
}

/// Bot configuration frozen when the run is created.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BotSnapshot {
    /// Bot name at the time of the run.
    pub name: String,
    /// Frozen instructions.
    pub instructions: String,
    /// Frozen provider.
    pub provider: ProviderConfig,
    /// Frozen workspace.
    pub workspace: PathBuf,
    /// Frozen policy.
    pub policy: PolicySnapshot,
    /// Frozen limits.
    pub limits: RunLimits,
}

impl BotSnapshot {
    /// Validates the snapshot.
    pub fn validate(&self) -> DomainResult<()> {
        validate_nonempty("name", &self.name, 128)?;
        validate_nonempty("instructions", &self.instructions, 65_536)?;
        self.provider.validate()?;
        validate_workspace(&self.workspace)?;
        self.policy.validate()?;
        self.limits.validate()
    }
}

impl fmt::Debug for BotSnapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BotSnapshot")
            .field("name", &self.name)
            .field("instructions", &"[REDACTED]")
            .field("provider", &self.provider)
            .field("workspace", &"[REDACTED]")
            .field("policy", &self.policy)
            .field("limits", &self.limits)
            .finish()
    }
}

/// Persistent bot. Runtime state is derived from runs, not duplicated here.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bot {
    /// Bot identity.
    pub id: BotId,
    /// Unique bot name.
    pub name: String,
    /// Human owner.
    pub owner: HumanId,
    /// Provider instructions.
    pub instructions: String,
    /// Provider configuration.
    pub provider: ProviderConfig,
    /// Default workspace.
    pub workspace: PathBuf,
    /// Current policy.
    pub policy: PolicySnapshot,
    /// Execution limits.
    pub limits: RunLimits,
    /// Creation instant.
    pub created_at: Timestamp,
    /// Archive instant, when applicable.
    pub archived_at: Option<Timestamp>,
}

impl Bot {
    /// Creates a validated bot.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: BotId,
        name: String,
        owner: HumanId,
        instructions: String,
        provider: ProviderConfig,
        workspace: PathBuf,
        policy: PolicySnapshot,
        limits: RunLimits,
        created_at: Timestamp,
    ) -> DomainResult<Self> {
        let bot = Self {
            id,
            name,
            owner,
            instructions,
            provider,
            workspace,
            policy,
            limits,
            created_at,
            archived_at: None,
        };
        bot.validate()?;
        Ok(bot)
    }

    /// Validates all bot invariants.
    pub fn validate(&self) -> DomainResult<()> {
        validate_nonempty("name", &self.name, 128)?;
        validate_nonempty("instructions", &self.instructions, 65_536)?;
        self.provider.validate()?;
        validate_workspace(&self.workspace)?;
        self.policy.validate()?;
        self.limits.validate()?;
        if self
            .archived_at
            .is_some_and(|archived_at| archived_at < self.created_at)
        {
            return Err(DomainError::invalid_value("archived_at"));
        }
        Ok(())
    }

    /// Returns whether the bot is archived.
    pub const fn is_archived(&self) -> bool {
        self.archived_at.is_some()
    }

    /// Freezes the configuration for a new run.
    pub fn snapshot(&self) -> BotSnapshot {
        BotSnapshot {
            name: self.name.clone(),
            instructions: self.instructions.clone(),
            provider: self.provider.clone(),
            workspace: self.workspace.clone(),
            policy: self.policy.clone(),
            limits: self.limits,
        }
    }

    /// Updates the configuration without changing historical runs.
    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &mut self,
        name: String,
        instructions: String,
        provider: ProviderConfig,
        workspace: PathBuf,
        policy: PolicySnapshot,
        limits: RunLimits,
        meta: EventMeta,
    ) -> DomainResult<DomainEvent> {
        if self.is_archived() {
            return Err(DomainError::invalid_transition(
                "bot", "archived", "updated",
            ));
        }
        let candidate = Self {
            id: self.id,
            name,
            owner: self.owner.clone(),
            instructions,
            provider,
            workspace,
            policy,
            limits,
            created_at: self.created_at,
            archived_at: None,
        };
        candidate.validate()?;
        let policy_version = candidate.policy.version;
        self.name = candidate.name;
        self.instructions = candidate.instructions;
        self.provider = candidate.provider;
        self.workspace = candidate.workspace;
        self.policy = candidate.policy;
        self.limits = candidate.limits;
        Ok(DomainEvent::new(
            EventPayload::BotUpdated {
                bot_id: self.id,
                policy_version,
            },
            self.id,
            meta,
        )
        .with_policy(policy_version))
    }

    /// Archives the bot idempotently.
    pub fn archive(
        &mut self,
        now: Timestamp,
        meta: EventMeta,
    ) -> DomainResult<Option<DomainEvent>> {
        if self.is_archived() {
            return Ok(None);
        }
        if now < self.created_at {
            return Err(DomainError::invalid_value("archived_at"));
        }
        self.archived_at = Some(now);
        Ok(Some(DomainEvent::new(
            EventPayload::BotArchived { bot_id: self.id },
            self.id,
            meta,
        )))
    }
}

impl fmt::Debug for Bot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Bot")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("owner", &self.owner)
            .field("instructions", &"[REDACTED]")
            .field("provider", &self.provider)
            .field("workspace", &"[REDACTED]")
            .field("policy", &self.policy)
            .field("limits", &self.limits)
            .field("created_at", &self.created_at)
            .field("archived_at", &self.archived_at)
            .finish()
    }
}

fn validate_workspace(workspace: &std::path::Path) -> DomainResult<()> {
    if workspace.as_os_str().is_empty() {
        return Err(DomainError::invalid_value("workspace"));
    }
    if workspace.to_string_lossy().contains('\0') {
        return Err(DomainError::invalid_value("workspace"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::{CorrelationId, EventId};
    use crate::policy::{Fence, PolicyVersion};
    use std::collections::BTreeSet;
    use ulid::Ulid;

    fn bot() -> Bot {
        Bot::new(
            BotId::from(Ulid::from_parts(1, 1)),
            "helper".into(),
            HumanId::new("user-1").unwrap(),
            "Review the code".into(),
            ProviderConfig::new("generic".into(), vec!["provider".into()], "small".into()).unwrap(),
            PathBuf::from("/workspace/helper"),
            PolicySnapshot::new(PolicyVersion::new(1), Fence::Act, BTreeSet::new()),
            RunLimits::default(),
            Timestamp::from_millis(10),
        )
        .unwrap()
    }

    fn meta() -> EventMeta {
        EventMeta {
            event_id: EventId::from(Ulid::from_parts(1, 10)),
            occurred_at: Timestamp::from_millis(20),
            correlation_id: CorrelationId::from(Ulid::from_parts(1, 11)),
        }
    }

    #[test]
    fn bot_rejects_empty_fields_and_zero_limits() {
        let valid = bot();
        assert!(
            Bot::new(
                valid.id,
                " ".into(),
                valid.owner.clone(),
                valid.instructions.clone(),
                valid.provider.clone(),
                valid.workspace.clone(),
                valid.policy.clone(),
                valid.limits,
                valid.created_at,
            )
            .is_err()
        );
        assert!(ProviderConfig::new("".into(), vec!["provider".into()], "small".into()).is_err());
        assert!(ProviderConfig::new("generic".into(), vec![], "small".into()).is_err());
        assert!(
            RunLimits {
                timeout_ms: Some(0),
                ..RunLimits::default()
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn debug_redacts_instructions_and_workspace() {
        let rendered = format!("{:?}", bot());
        assert!(rendered.contains("REDACTED"));
        assert!(!rendered.contains("Review the code"));
        assert!(!rendered.contains("/workspace/helper"));
    }

    #[test]
    fn archiving_is_idempotent_and_does_not_change_snapshot() {
        let mut value = bot();
        let before = value.snapshot();
        let event = value
            .archive(Timestamp::from_millis(30), meta())
            .unwrap()
            .unwrap();
        assert_eq!(event.kind(), crate::events::EventKind::BotArchived);
        assert_eq!(value.snapshot(), before);
        assert!(
            value
                .archive(Timestamp::from_millis(30), meta())
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn update_emits_event_without_instructions() {
        let mut value = bot();
        let event = value
            .update(
                "helper-2".into(),
                "New instructions".into(),
                value.provider.clone(),
                value.workspace.clone(),
                value.policy.clone(),
                value.limits,
                meta(),
            )
            .unwrap();
        let encoded = serde_json::to_string(&event).unwrap();
        assert!(!encoded.contains("New instructions"));
        assert_eq!(event.kind(), crate::events::EventKind::BotUpdated);
    }
}
