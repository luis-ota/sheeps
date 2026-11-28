//! Explicit policy: permission before autonomy and denial by default.
//!
//! In the MVP all external actions represented are high risk. The core
//! normalizes the snapshot so that human approval is always shown, regardless
//! of memory, template or common configuration.

use std::collections::BTreeSet;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::error::{DomainError, DomainResult};

/// Sensitive actions represented by the MVP.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    /// Send through an external connector.
    Send,
    /// Branch merge.
    Merge,
    /// Deploy or rollback.
    Deploy,
    /// Package publication.
    Publish,
    /// Deletion of a file/directory.
    Delete,
    /// Push to a remote.
    Push,
}

impl Action {
    /// Actions known to the MVP.
    pub const ALL: [Self; 6] = [
        Self::Send,
        Self::Merge,
        Self::Deploy,
        Self::Publish,
        Self::Delete,
        Self::Push,
    ];

    /// Stable name for events, errors and telemetry.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Send => "send",
            Self::Merge => "merge",
            Self::Deploy => "deploy",
            Self::Publish => "publish",
            Self::Delete => "delete",
            Self::Push => "push",
        }
    }

    /// External MVP actions are never released by common configuration.
    pub const fn always_requires_approval(self) -> bool {
        true
    }
}

impl std::fmt::Display for Action {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Maximum fence of a bot. There is no unrestricted mode in the MVP.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Fence {
    /// Read-only.
    Read,
    /// Workspace writes, without external actions.
    Write,
    /// External actions remain subject to human approval.
    Act,
}

impl Fence {
    /// Stable fence name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::Act => "act",
        }
    }
}

/// Immutable version of a policy.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct PolicyVersion(u64);

impl PolicyVersion {
    /// Creates a positive version.
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    /// Returns the version number.
    pub const fn as_u64(self) -> u64 {
        self.0
    }
}

impl std::fmt::Display for PolicyVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Snapshot frozen in the run; memory never takes part in this structure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PolicySnapshot {
    /// Policy version.
    pub version: PolicyVersion,
    /// Fence of the workspace and the capabilities.
    pub fence: Fence,
    /// Actions that always require approval; the MVP normalizes to all of them.
    pub always_approve: BTreeSet<Action>,
}

impl PolicySnapshot {
    /// Creates a safe snapshot, filling in the mandatory approvals.
    pub fn new(version: PolicyVersion, fence: Fence, mut always_approve: BTreeSet<Action>) -> Self {
        always_approve.extend(Action::ALL);
        Self {
            version,
            fence,
            always_approve,
        }
    }

    /// Conservative default snapshot.
    pub fn conservative() -> Self {
        Self::new(PolicyVersion::new(1), Fence::Act, BTreeSet::new())
    }

    /// Validates a snapshot coming from persistence.
    pub fn validate(&self) -> DomainResult<()> {
        if self.version.as_u64() == 0 {
            return Err(DomainError::invalid_value("policy_version"));
        }
        if Action::ALL
            .iter()
            .any(|action| !self.always_approve.contains(action))
        {
            return Err(DomainError::invariant(
                "policy cannot remove mandatory approvals",
            ));
        }
        Ok(())
    }

    /// Decides a known action. High-risk actions always require a human.
    pub fn decision(&self, action: Action) -> Decision {
        if action.always_requires_approval() || self.always_approve.contains(&action) {
            Decision::NeedsApproval
        } else {
            Decision::Deny
        }
    }
}

/// Policy decision about an action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    /// Action allowed by the fence.
    Allow,
    /// Action denied.
    Deny,
    /// Action requires human approval.
    NeedsApproval,
}

/// Compatibility with the initial helper: every sensitive action requires approval.
pub fn decide(action: Action) -> Decision {
    PolicySnapshot::conservative().decision(action)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sensitive_action_requires_approval() {
        for action in Action::ALL {
            assert_eq!(decide(action), Decision::NeedsApproval);
            assert!(action.always_requires_approval());
        }
    }

    #[test]
    fn snapshot_completes_mandatory_approvals() {
        let policy = PolicySnapshot::new(PolicyVersion::new(2), Fence::Read, BTreeSet::new());
        assert_eq!(policy.always_approve.len(), Action::ALL.len());
        assert_eq!(policy.decision(Action::Push), Decision::NeedsApproval);
    }

    #[test]
    fn persistence_cannot_weaken_policy() {
        let mut policy = PolicySnapshot::conservative();
        policy.always_approve.remove(&Action::Deploy);
        assert!(policy.validate().is_err());
    }
}
