//! Typed port for the post-run debrief.
//!
//! The port is deliberately proposal-only: an implementation may read the
//! sealed episode and return anchored candidates, but it cannot write active
//! memory, delete records, or approve itself. No LLM implementation ships in
//! this crate.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::error::{DomainError, DomainResult};
use crate::ids::MemoryId;

use super::{
    Confidence, Episode, MAX_BODY_LEN, MAX_SUBJECT_LEN, MemoryKind, MemoryScope, validate_text,
};

/// Kind of evidence a candidate cites.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DebriefAnchorKind {
    /// A transcript message.
    Message,
    /// A tool result.
    ToolResult,
    /// An artifact.
    Artifact,
    /// A human approval.
    Approval,
}

impl DebriefAnchorKind {
    /// Stable spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Message => "message",
            Self::ToolResult => "tool_result",
            Self::Artifact => "artifact",
            Self::Approval => "approval",
        }
    }
}

/// One stable reference used to anchor a candidate.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DebriefAnchor {
    /// Evidence kind.
    pub kind: DebriefAnchorKind,
    /// Opaque evidence identifier.
    pub id: String,
}

/// A proposal produced by the debrief. It is never active memory by itself.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DebriefCandidate {
    /// Knowledge kind.
    pub kind: MemoryKind,
    /// Short subject.
    pub subject: String,
    /// Full body.
    pub body: String,
    /// Exactly one target scope.
    pub scope: MemoryScope,
    /// Confidence from 0 to 100.
    pub confidence: Confidence,
    /// Evidence anchors; at least one is required.
    pub anchors: Vec<DebriefAnchor>,
    /// Short rationale for the reviewer.
    pub reason: String,
    /// Existing records this candidate contradicts.
    pub contradicts: Vec<MemoryId>,
}

impl DebriefCandidate {
    /// Validates schema, anchoring, scope, and size. Does not write.
    pub fn validate(&self, episode: &Episode) -> DomainResult<()> {
        validate_text("subject", &self.subject, MAX_SUBJECT_LEN)?;
        validate_text("memory_body", &self.body, MAX_BODY_LEN)?;
        validate_text("reason", &self.reason, 1_024)?;
        if self.scope.workspace() != &episode.workspace {
            return Err(DomainError::invalid_value("memory_scope"));
        }
        if self.anchors.is_empty() {
            return Err(DomainError::invalid_value("debrief_anchor"));
        }
        if self.anchors.len() > 32 {
            return Err(DomainError::invalid_value("debrief_anchor"));
        }
        for anchor in &self.anchors {
            validate_text("debrief_anchor", &anchor.id, 256)?;
        }
        if crate::model::contains_secret_marker(&self.subject)
            || crate::model::contains_secret_marker(&self.body)
            || crate::model::contains_secret_marker(&self.reason)
        {
            return Err(DomainError::invalid_value("memory_body"));
        }
        Ok(())
    }
}

/// One complete debrief result.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DebriefProposal {
    /// Candidates to stage for review.
    pub candidates: Vec<DebriefCandidate>,
}

impl DebriefProposal {
    /// Validates every candidate against the episode.
    pub fn validate(&self, episode: &Episode) -> DomainResult<()> {
        for candidate in &self.candidates {
            candidate.validate(episode)?;
        }
        Ok(())
    }
}

/// Sanitized debrief failure.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DebriefError {
    /// The model or worker is unavailable.
    #[error("debrief worker unavailable")]
    Unavailable,
    /// The output did not match the typed contract.
    #[error("debrief output invalid: {0}")]
    InvalidOutput(&'static str),
}

/// Proposal-only port implemented by a restricted post-run worker.
pub trait DebriefPort {
    /// Reads one episode and returns anchored candidates.
    fn propose(&self, episode: &Episode) -> Result<DebriefProposal, DebriefError>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::RunId;
    use crate::memory::{
        ChannelId, EpisodeId, EpisodeOutcome, EpisodeSeal, NewEpisode, SheepId, WorkspaceId,
    };
    use crate::time::Timestamp;
    use ulid::Ulid;

    fn episode() -> Episode {
        Episode::create(NewEpisode {
            id: EpisodeId::from_ulid(Ulid::from_parts(1, 1)),
            run_id: RunId::from_ulid(Ulid::from_parts(1, 2)),
            attempt: 1,
            workspace: WorkspaceId::new("ws-1").unwrap(),
            channel: Some(ChannelId::new("chan-1").unwrap()),
            sheep: SheepId::new("sheep-1").unwrap(),
            goal: "goal".to_owned(),
            plan_hash: None,
            outcome: EpisodeOutcome::Succeeded,
            policy_version: "v1".to_owned(),
            model: None,
            provider: None,
            cost: serde_json::Value::Null,
            transcript_ref: None,
            transcript_hash: None,
            artifacts: serde_json::Value::Null,
            checks: serde_json::Value::Null,
            failures: Vec::new(),
            lessons: Vec::new(),
            open_threads: Vec::new(),
            started_at: Timestamp::from_millis(1),
            ended_at: Timestamp::from_millis(2),
            retention_class: "episode-1y".to_owned(),
        })
        .unwrap()
    }

    fn candidate() -> DebriefCandidate {
        DebriefCandidate {
            kind: MemoryKind::Lesson,
            subject: "tests are cheap".to_owned(),
            body: "Run the store tests before the full build.".to_owned(),
            scope: MemoryScope::Workspace {
                workspace: WorkspaceId::new("ws-1").unwrap(),
            },
            confidence: Confidence::new(80).unwrap(),
            anchors: vec![DebriefAnchor {
                kind: DebriefAnchorKind::ToolResult,
                id: "check-1".to_owned(),
            }],
            reason: "observed in checks".to_owned(),
            contradicts: Vec::new(),
        }
    }

    #[test]
    fn candidates_require_an_anchor_in_the_same_workspace() {
        let episode = episode();
        candidate().validate(&episode).unwrap();
        let mut unanchored = candidate();
        unanchored.anchors.clear();
        assert!(unanchored.validate(&episode).is_err());
        let mut other_workspace = candidate();
        other_workspace.scope = MemoryScope::Workspace {
            workspace: WorkspaceId::new("ws-2").unwrap(),
        };
        assert!(other_workspace.validate(&episode).is_err());
    }

    #[test]
    fn sealed_episode_is_still_a_valid_debrief_input() {
        let mut episode = episode();
        assert!(
            episode
                .seal(EpisodeSeal::default(), Timestamp::from_millis(3))
                .unwrap()
        );
        assert!(
            DebriefProposal {
                candidates: vec![candidate()]
            }
            .validate(&episode)
            .is_ok()
        );
    }
}
