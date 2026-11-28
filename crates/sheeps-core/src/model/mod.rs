//! Aggregates and domain values. All constructors validate invariants;
//! adapters must call `validate()` when rehydrating persisted records.

pub mod approval;
pub mod artifact;
pub mod attempt;
pub mod bot;
pub mod memory;
pub mod run;
pub mod schedule;

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::error::{DomainError, DomainResult};
use crate::ids::BotId;

pub use approval::*;
pub use artifact::*;
pub use attempt::*;
pub use bot::*;
pub use memory::*;
pub use run::*;
pub use schedule::*;

/// Maximum size of an idempotency key.
pub const MAX_IDEMPOTENCY_KEY_LEN: usize = 128;
/// Maximum size of an opaque human identity.
pub const MAX_HUMAN_ID_LEN: usize = 256;
/// Maximum size of a reason code.
pub const MAX_REASON_CODE_LEN: usize = 96;

/// Non-empty, bounded key, without spaces or secret markers.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct IdempotencyKey(String);

impl IdempotencyKey {
    /// Validates and creates an idempotency key.
    pub fn new(raw: impl Into<String>) -> DomainResult<Self> {
        let raw = raw.into();
        validate_short_token("idempotency_key", &raw, MAX_IDEMPOTENCY_KEY_LEN)?;
        if contains_secret_marker(&raw) {
            return Err(DomainError::invalid_value("idempotency_key"));
        }
        Ok(Self(raw))
    }

    /// Returns the key as text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for IdempotencyKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Opaque identity supplied by the authentication layer.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct HumanId(String);

impl HumanId {
    /// Validates and creates an opaque human identity.
    pub fn new(raw: impl Into<String>) -> DomainResult<Self> {
        let raw = raw.into();
        validate_short_token("human_id", &raw, MAX_HUMAN_ID_LEN)?;
        if contains_secret_marker(&raw) {
            return Err(DomainError::invalid_value("human_id"));
        }
        Ok(Self(raw))
    }

    /// Returns the opaque identifier.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for HumanId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Actor of a decision or command.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "id")]
pub enum ActorId {
    /// Authenticated person.
    Human(HumanId),
    /// System bot.
    Bot(BotId),
}

/// Short reason code, suitable for events and logs.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ReasonCode(String);

impl ReasonCode {
    /// Validates and creates a reason code.
    pub fn new(raw: impl Into<String>) -> DomainResult<Self> {
        let raw = raw.into();
        validate_short_token("reason_code", &raw, MAX_REASON_CODE_LEN)?;
        if !raw
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
        {
            return Err(DomainError::invalid_value("reason_code"));
        }
        Ok(Self(raw))
    }

    /// Returns the code.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ReasonCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Explicit memory confidence, between 0 and 100.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Confidence(u8);

impl Confidence {
    /// Creates a confidence within the allowed range.
    pub const fn new(value: u8) -> DomainResult<Self> {
        if value > 100 {
            return Err(DomainError::invalid_value("confidence"));
        }
        Ok(Self(value))
    }

    /// Returns the value from 0 to 100.
    pub const fn as_u8(self) -> u8 {
        self.0
    }
}

/// Unique key of a schedule occurrence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct OccurrenceKey {
    /// Schedule that owns the occurrence.
    pub schedule_id: crate::ids::ScheduleId,
    /// Instant calculated by the external scheduler.
    pub scheduled_for: crate::time::Timestamp,
}

pub(crate) fn validate_nonempty(
    field: &'static str,
    value: &str,
    max_len: usize,
) -> DomainResult<()> {
    if value.trim().is_empty() || value.len() > max_len {
        return Err(DomainError::invalid_value(field));
    }
    if value
        .chars()
        .any(|character| character.is_control() && !matches!(character, '\n' | '\r' | '\t'))
    {
        return Err(DomainError::invalid_value(field));
    }
    Ok(())
}

pub(crate) fn validate_short_token(
    field: &'static str,
    value: &str,
    max_len: usize,
) -> DomainResult<()> {
    if value.is_empty()
        || value.len() > max_len
        || value.chars().any(|character| {
            character.is_whitespace() || character.is_control() || !character.is_ascii()
        })
    {
        return Err(DomainError::invalid_value(field));
    }
    Ok(())
}

pub(crate) fn contains_secret_marker(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    [
        "secret://",
        "sk-",
        "ghp_",
        "github_pat_",
        "xoxb-",
        "xoxp-",
        "akia",
        "-----begin",
        "bearer ",
        "password=",
        "api_key=",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_identities_have_limits() {
        assert!(IdempotencyKey::new("run-1").is_ok());
        assert!(IdempotencyKey::new("").is_err());
        assert!(IdempotencyKey::new("a".repeat(129)).is_err());
        assert!(IdempotencyKey::new("secret://value").is_err());
        assert!(HumanId::new("user:42").is_ok());
        assert!(HumanId::new("user 42").is_err());
    }

    #[test]
    fn reason_and_confidence_are_validated() {
        assert_eq!(
            ReasonCode::new("checks_failed").unwrap().as_str(),
            "checks_failed"
        );
        assert!(ReasonCode::new("reason with space").is_err());
        assert_eq!(Confidence::new(100).unwrap().as_u8(), 100);
        assert!(Confidence::new(101).is_err());
    }

    #[test]
    fn actor_does_not_confuse_human_and_bot() {
        let human = ActorId::Human(HumanId::new("user-1").unwrap());
        let bot = ActorId::Bot(BotId::from_ulid(ulid::Ulid::from_parts(1, 1)));
        assert_ne!(human, bot);
        assert_eq!(
            serde_json::from_str::<ActorId>(&serde_json::to_string(&human).unwrap()).unwrap(),
            human
        );
    }
}
