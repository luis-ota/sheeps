//! Durable memory for Sheeps.
//!
//! Memory is data, never authority: nothing here grants a capability, changes
//! a fence, or approves a gate. Records are scoped to exactly one workspace,
//! channel, or sheep, carry provenance and confidence, and keep immutable
//! versions behind a mutable head. SQLite is the source of truth; Markdown is
//! a generated projection.
//!
//! The types in this module are adapter-agnostic. Persistence lives in
//! `sheeps-store::memory`.

pub mod debrief;
pub mod episode;
pub mod record;

mod debug;

pub use debrief::*;
pub use episode::*;
pub use record::*;

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::error::{DomainError, DomainResult};
use crate::ids::RunId;
use crate::model::{HumanId, contains_secret_marker};

/// Maximum length of an opaque scope identifier.
pub const MAX_SCOPE_ID_LEN: usize = 128;
/// Maximum length of a memory subject line.
pub const MAX_SUBJECT_LEN: usize = 512;
/// Maximum length of a memory body.
pub const MAX_BODY_LEN: usize = 16_384;
/// Maximum number of tags on one memory record.
pub const MAX_TAGS: usize = 32;
/// Maximum length of a single tag.
pub const MAX_TAG_LEN: usize = 64;
/// Maximum length of a policy version label.
pub const MAX_POLICY_VERSION_LEN: usize = 128;

macro_rules! opaque_id {
    ($(#[$meta:meta])* $name:ident, $field:literal) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            /// Validates and wraps an opaque identifier.
            pub fn new(raw: impl Into<String>) -> DomainResult<Self> {
                let raw = raw.into();
                if raw.is_empty()
                    || raw.len() > MAX_SCOPE_ID_LEN
                    || raw.chars().any(|character| {
                        character.is_whitespace()
                            || character.is_control()
                            || !character.is_ascii()
                    })
                    || contains_secret_marker(&raw)
                {
                    return Err(DomainError::invalid_value($field));
                }
                Ok(Self(raw))
            }

            /// Returns the identifier as text.
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(&self.0)
            }
        }
    };
}

opaque_id!(
    /// Ownership and audit boundary.
    WorkspaceId,
    "workspace_id"
);
opaque_id!(
    /// Conversation surface inside a workspace.
    ChannelId,
    "channel_id"
);
opaque_id!(
    /// Persistent bot identity.
    SheepId,
    "sheep_id"
);

/// Kind of scope a record belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScopeKind {
    /// Whole workspace.
    Workspace,
    /// One channel.
    Channel,
    /// One sheep.
    Sheep,
}

impl ScopeKind {
    /// Stable database and API spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Workspace => "workspace",
            Self::Channel => "channel",
            Self::Sheep => "sheep",
        }
    }

    /// Parses the stable spelling.
    pub fn parse(raw: &str) -> DomainResult<Self> {
        match raw {
            "workspace" => Ok(Self::Workspace),
            "channel" => Ok(Self::Channel),
            "sheep" => Ok(Self::Sheep),
            _ => Err(DomainError::invalid_value("scope_kind")),
        }
    }
}

/// Exactly one readable scope for a memory record.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum MemoryScope {
    /// Workspace-wide convention, fact, or decision.
    Workspace {
        /// Owning workspace.
        workspace: WorkspaceId,
    },
    /// Knowledge tied to one conversation surface.
    Channel {
        /// Owning workspace.
        workspace: WorkspaceId,
        /// Channel inside the workspace.
        channel: ChannelId,
    },
    /// Knowledge owned by one sheep.
    Sheep {
        /// Owning workspace.
        workspace: WorkspaceId,
        /// Sheep inside the workspace.
        sheep: SheepId,
    },
}

impl MemoryScope {
    /// Owning workspace.
    pub fn workspace(&self) -> &WorkspaceId {
        match self {
            Self::Workspace { workspace }
            | Self::Channel { workspace, .. }
            | Self::Sheep { workspace, .. } => workspace,
        }
    }

    /// Scope kind.
    pub const fn kind(&self) -> ScopeKind {
        match self {
            Self::Workspace { .. } => ScopeKind::Workspace,
            Self::Channel { .. } => ScopeKind::Channel,
            Self::Sheep { .. } => ScopeKind::Sheep,
        }
    }

    /// Channel id when this is a channel scope.
    pub fn channel(&self) -> Option<&ChannelId> {
        match self {
            Self::Channel { channel, .. } => Some(channel),
            _ => None,
        }
    }

    /// Sheep id when this is a sheep scope.
    pub fn sheep(&self) -> Option<&SheepId> {
        match self {
            Self::Sheep { sheep, .. } => Some(sheep),
            _ => None,
        }
    }

    /// Stable key used in projections and database indexes.
    pub fn key(&self) -> String {
        match self {
            Self::Workspace { .. } => "workspace".to_owned(),
            Self::Channel { channel, .. } => format!("channel:{}", channel.as_str()),
            Self::Sheep { sheep, .. } => format!("sheep:{}", sheep.as_str()),
        }
    }
}

/// Kind of knowledge stored by a record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryKind {
    /// Environment or domain fact.
    Fact,
    /// Stated preference.
    Preference,
    /// Decision with its rationale.
    Decision,
    /// Lesson extracted from a run.
    Lesson,
    /// Repeatable procedure.
    Procedure,
    /// Searchable summary of one run episode.
    EpisodeSummary,
}

impl MemoryKind {
    /// Stable database and API spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fact => "fact",
            Self::Preference => "preference",
            Self::Decision => "decision",
            Self::Lesson => "lesson",
            Self::Procedure => "procedure",
            Self::EpisodeSummary => "episode_summary",
        }
    }

    /// Parses the stable spelling.
    pub fn parse(raw: &str) -> DomainResult<Self> {
        match raw {
            "fact" => Ok(Self::Fact),
            "preference" => Ok(Self::Preference),
            "decision" => Ok(Self::Decision),
            "lesson" => Ok(Self::Lesson),
            "procedure" => Ok(Self::Procedure),
            "episode_summary" => Ok(Self::EpisodeSummary),
            _ => Err(DomainError::invalid_value("memory_kind")),
        }
    }

    /// Presentation priority in the frozen core; lower comes first.
    pub const fn core_priority(self) -> u8 {
        match self {
            Self::Decision | Self::Preference => 0,
            Self::Lesson | Self::Procedure => 1,
            Self::Fact | Self::EpisodeSummary => 2,
        }
    }
}

/// Lifecycle status. Movement is explicit and validated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryStatus {
    /// Proposed, not promoted, visible to reviewers only.
    Candidate,
    /// Approved and eligible for retrieval and the core.
    Active,
    /// Past its freshness window or superseded; still searchable.
    Stale,
    /// Retained for restore, excluded from default search and the core.
    Archived,
    /// Scheduled for forget; excluded everywhere.
    Tombstoned,
    /// Body removed; terminal.
    Purged,
}

impl MemoryStatus {
    /// Stable database and API spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Candidate => "candidate",
            Self::Active => "active",
            Self::Stale => "stale",
            Self::Archived => "archived",
            Self::Tombstoned => "tombstoned",
            Self::Purged => "purged",
        }
    }

    /// Parses the stable spelling.
    pub fn parse(raw: &str) -> DomainResult<Self> {
        match raw {
            "candidate" => Ok(Self::Candidate),
            "active" => Ok(Self::Active),
            "stale" => Ok(Self::Stale),
            "archived" => Ok(Self::Archived),
            "tombstoned" => Ok(Self::Tombstoned),
            "purged" => Ok(Self::Purged),
            _ => Err(DomainError::invalid_value("memory_status")),
        }
    }

    /// Whether default retrieval includes this status.
    pub const fn is_default_search(self) -> bool {
        matches!(self, Self::Active | Self::Stale)
    }

    /// Whether the frozen core may render this status.
    pub const fn is_core_eligible(self) -> bool {
        matches!(self, Self::Active)
    }

    /// Whether the status can never change again.
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Purged)
    }

    /// Validates an explicit lifecycle transition.
    pub const fn can_transition_to(self, target: Self) -> bool {
        matches!(
            (self, target),
            (
                Self::Candidate,
                Self::Active | Self::Archived | Self::Tombstoned
            ) | (
                Self::Active,
                Self::Stale | Self::Archived | Self::Tombstoned
            ) | (
                Self::Stale,
                Self::Active | Self::Archived | Self::Tombstoned
            ) | (Self::Archived, Self::Active | Self::Tombstoned)
                | (Self::Tombstoned, Self::Archived | Self::Purged)
        )
    }
}

/// Trust level of the content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trust {
    /// Content authored or verified inside the workspace.
    Trusted,
    /// External or third-party content; never rendered in the core.
    Untrusted,
}

impl Trust {
    /// Stable database and API spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Trusted => "trusted",
            Self::Untrusted => "untrusted",
        }
    }

    /// Parses the stable spelling.
    pub fn parse(raw: &str) -> DomainResult<Self> {
        match raw {
            "trusted" => Ok(Self::Trusted),
            "untrusted" => Ok(Self::Untrusted),
            _ => Err(DomainError::invalid_value("trust")),
        }
    }
}

/// Verification state set by a human reviewer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verification {
    /// Not reviewed yet.
    Unverified,
    /// Reviewed and confirmed.
    Verified,
    /// Reviewed and rejected; normal retrieval excludes it by default.
    Rejected,
}

impl Verification {
    /// Stable database and API spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unverified => "unverified",
            Self::Verified => "verified",
            Self::Rejected => "rejected",
        }
    }

    /// Parses the stable spelling.
    pub fn parse(raw: &str) -> DomainResult<Self> {
        match raw {
            "unverified" => Ok(Self::Unverified),
            "verified" => Ok(Self::Verified),
            "rejected" => Ok(Self::Rejected),
            _ => Err(DomainError::invalid_value("verification")),
        }
    }
}

/// Confidence from 0 to 100.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Confidence(u8);

impl Confidence {
    /// Creates a confidence inside the allowed interval.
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

/// Where a memory came from.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "id")]
pub enum MemoryOrigin {
    /// A human wrote or approved it.
    Human(HumanId),
    /// A sheep proposed it.
    Sheep(SheepId),
    /// A run produced it.
    Run(RunId),
    /// A post-run debrief produced it.
    Debrief(RunId),
    /// An external source, always untrusted at ingestion.
    External(String),
    /// The deterministic curator changed it.
    Curator,
    /// Imported from a Markdown projection.
    MarkdownImport,
}

impl MemoryOrigin {
    /// Stable source kind for the database.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Human(_) => "human",
            Self::Sheep(_) => "sheep",
            Self::Run(_) => "run",
            Self::Debrief(_) => "debrief",
            Self::External(_) => "external",
            Self::Curator => "curator",
            Self::MarkdownImport => "markdown_import",
        }
    }

    /// Optional source identifier.
    pub fn id(&self) -> Option<String> {
        match self {
            Self::Human(id) => Some(id.as_str().to_owned()),
            Self::Sheep(id) => Some(id.as_str().to_owned()),
            Self::Run(id) | Self::Debrief(id) => Some(id.to_string()),
            Self::External(source) => Some(source.clone()),
            Self::Curator | Self::MarkdownImport => None,
        }
    }

    /// Rebuilds an origin from persisted parts.
    pub fn from_parts(kind: &str, id: Option<&str>) -> DomainResult<Self> {
        match (kind, id) {
            ("human", Some(raw)) => Ok(Self::Human(HumanId::new(raw)?)),
            ("sheep", Some(raw)) => Ok(Self::Sheep(SheepId::new(raw)?)),
            ("run", Some(raw)) => Ok(Self::Run(parse_run_id(raw)?)),
            ("debrief", Some(raw)) => Ok(Self::Debrief(parse_run_id(raw)?)),
            ("external", Some(raw)) => {
                validate_text("source_id", raw, 256)?;
                if contains_secret_marker(raw) {
                    return Err(DomainError::invalid_value("source_id"));
                }
                Ok(Self::External(raw.to_owned()))
            }
            ("curator", None) => Ok(Self::Curator),
            ("markdown_import", None) => Ok(Self::MarkdownImport),
            _ => Err(DomainError::invalid_value("source_kind")),
        }
    }

    /// Validates an origin after rehydration.
    pub fn validate(&self) -> DomainResult<()> {
        if let Self::External(source) = self {
            validate_text("source_id", source, 256)?;
            if contains_secret_marker(source) {
                return Err(DomainError::invalid_value("source_id"));
            }
        }
        Ok(())
    }
}

/// Actor responsible for a memory write.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "id")]
pub enum MemoryActor {
    /// Authenticated person.
    Human(HumanId),
    /// Sheep acting through an explicit tool.
    Sheep(SheepId),
    /// Coordinator policy path.
    System,
    /// Deterministic or proposal-only curator.
    Curator,
    /// Post-run debrief worker.
    Debrief,
}

impl MemoryActor {
    /// Stable actor kind for the database.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Human(_) => "human",
            Self::Sheep(_) => "sheep",
            Self::System => "system",
            Self::Curator => "curator",
            Self::Debrief => "debrief",
        }
    }

    /// Optional actor identifier.
    pub fn id(&self) -> Option<String> {
        match self {
            Self::Human(id) => Some(id.as_str().to_owned()),
            Self::Sheep(id) => Some(id.as_str().to_owned()),
            Self::System | Self::Curator | Self::Debrief => None,
        }
    }

    /// Whether this actor may verify or review memory.
    pub const fn is_human(&self) -> bool {
        matches!(self, Self::Human(_))
    }

    /// Rebuilds an actor from persisted parts.
    pub fn from_parts(kind: &str, id: Option<&str>) -> DomainResult<Self> {
        match (kind, id) {
            ("human", Some(raw)) => Ok(Self::Human(HumanId::new(raw)?)),
            ("sheep", Some(raw)) => Ok(Self::Sheep(SheepId::new(raw)?)),
            ("system", None) => Ok(Self::System),
            ("curator", None) => Ok(Self::Curator),
            ("debrief", None) => Ok(Self::Debrief),
            _ => Err(DomainError::invalid_value("actor_kind")),
        }
    }
}

/// Actor, policy version, and optional run that justify a write.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryWriteContext {
    /// Who is writing.
    pub actor: MemoryActor,
    /// Policy version evaluated before the transaction.
    pub policy_version: String,
    /// Run that justified the write, if any.
    pub run_id: Option<RunId>,
}

impl MemoryWriteContext {
    /// Validates the context.
    pub fn new(
        actor: MemoryActor,
        policy_version: impl Into<String>,
        run_id: Option<RunId>,
    ) -> DomainResult<Self> {
        let policy_version = policy_version.into();
        if policy_version.is_empty()
            || policy_version.len() > MAX_POLICY_VERSION_LEN
            || policy_version.chars().any(char::is_whitespace)
        {
            return Err(DomainError::invalid_value("policy_version"));
        }
        Ok(Self {
            actor,
            policy_version,
            run_id,
        })
    }

    /// Validates a rehydrated context.
    pub fn validate(&self) -> DomainResult<()> {
        Self::new(self.actor.clone(), self.policy_version.clone(), self.run_id).map(|_| ())
    }
}

pub(crate) fn validate_text(field: &'static str, value: &str, max_len: usize) -> DomainResult<()> {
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

pub(crate) fn validate_optional_text(
    field: &'static str,
    value: Option<&str>,
    max_len: usize,
) -> DomainResult<()> {
    if let Some(value) = value {
        validate_text(field, value, max_len)?;
        if contains_secret_marker(value) {
            return Err(DomainError::invalid_value(field));
        }
    }
    Ok(())
}

pub(crate) fn parse_run_id(raw: &str) -> DomainResult<RunId> {
    RunId::parse(raw).map_err(|_| DomainError::invalid_value("run_id"))
}

pub(crate) fn normalize_tags(tags: &mut Vec<String>) -> DomainResult<()> {
    if tags.len() > MAX_TAGS {
        return Err(DomainError::invalid_value("tags"));
    }
    for tag in tags.iter() {
        if tag.is_empty() || tag.len() > MAX_TAG_LEN || contains_secret_marker(tag) {
            return Err(DomainError::invalid_value("tags"));
        }
        if tag.chars().any(|character| {
            character.is_whitespace() || character.is_control() || character.is_uppercase()
        }) {
            return Err(DomainError::invalid_value("tags"));
        }
    }
    tags.sort();
    tags.dedup();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scope_requires_and_exposes_one_target() {
        let workspace = WorkspaceId::new("ws-1").unwrap();
        let channel = ChannelId::new("chan-1").unwrap();
        let sheep = SheepId::new("sheep-1").unwrap();

        let workspace_scope = MemoryScope::Workspace {
            workspace: workspace.clone(),
        };
        assert_eq!(workspace_scope.kind(), ScopeKind::Workspace);
        assert_eq!(workspace_scope.key(), "workspace");
        assert!(workspace_scope.channel().is_none());

        let channel_scope = MemoryScope::Channel {
            workspace,
            channel: channel.clone(),
        };
        assert_eq!(channel_scope.kind(), ScopeKind::Channel);
        assert_eq!(channel_scope.channel(), Some(&channel));

        let sheep_scope = MemoryScope::Sheep {
            workspace: WorkspaceId::new("ws-1").unwrap(),
            sheep,
        };
        assert_eq!(sheep_scope.key(), "sheep:sheep-1");
    }

    #[test]
    fn ids_reject_empty_unicode_and_secrets() {
        assert!(WorkspaceId::new("").is_err());
        assert!(WorkspaceId::new("ws 1").is_err());
        assert!(WorkspaceId::new("ws-ç").is_err());
        assert!(WorkspaceId::new("secret://token").is_err());
        assert_eq!(WorkspaceId::new("ws-1").unwrap().as_str(), "ws-1");
    }

    #[test]
    fn status_transitions_are_explicit() {
        assert!(MemoryStatus::Candidate.can_transition_to(MemoryStatus::Active));
        assert!(MemoryStatus::Active.can_transition_to(MemoryStatus::Stale));
        assert!(MemoryStatus::Stale.can_transition_to(MemoryStatus::Active));
        assert!(MemoryStatus::Archived.can_transition_to(MemoryStatus::Active));
        assert!(MemoryStatus::Tombstoned.can_transition_to(MemoryStatus::Purged));
        assert!(!MemoryStatus::Purged.can_transition_to(MemoryStatus::Archived));
        assert!(!MemoryStatus::Candidate.can_transition_to(MemoryStatus::Stale));
        assert!(!MemoryStatus::Active.can_transition_to(MemoryStatus::Candidate));
    }

    #[test]
    fn tags_are_normalized_and_validated() {
        let mut tags = vec!["beta".to_owned(), "alpha".to_owned(), "alpha".to_owned()];
        normalize_tags(&mut tags).unwrap();
        assert_eq!(tags, vec!["alpha", "beta"]);
        assert!(normalize_tags(&mut vec!["Has Space".to_owned()]).is_err());
        assert!(normalize_tags(&mut vec!["UPPER".to_owned()]).is_err());
        let mut too_many = (0..(MAX_TAGS + 1))
            .map(|index| format!("tag-{index}"))
            .collect();
        assert!(normalize_tags(&mut too_many).is_err());
    }
}
