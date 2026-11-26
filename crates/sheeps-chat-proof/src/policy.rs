//! Sealed render evidence for reviewing an action policy in the TUI.

/// Complete policy presentation data the trusted renderer must display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyReview {
    pub workspace_id: String,
    pub sheep_id: String,
    pub version: String,
    pub fingerprint: String,
    pub rules: Vec<String>,
    pub nonce: String,
}

/// Proof that the exact policy review and its nonce were fully rendered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyEvidence {
    fingerprint: String,
    nonce: String,
}

impl PolicyEvidence {
    pub(crate) fn from_capability(capability: PolicyRenderCapability) -> Self {
        Self {
            fingerprint: capability.fingerprint,
            nonce: capability.nonce,
        }
    }

    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    pub fn nonce(&self) -> &str {
        &self.nonce
    }
}

/// Private-field token produced only by a complete policy review render.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyRenderCapability {
    pub(crate) fingerprint: String,
    pub(crate) nonce: String,
}

impl PolicyRenderCapability {
    pub fn into_evidence(self) -> PolicyEvidence {
        PolicyEvidence::from_capability(self)
    }
}

/// All policy information claimed by the review proof.
pub fn policy_review_lines(review: &PolicyReview) -> Vec<String> {
    let mut lines = vec![
        "Review the exact action allowlist before confirming.".to_owned(),
        format!("Workspace: {}", review.workspace_id),
        format!("Sheep: {}", review.sheep_id),
        format!("Version: {}", review.version),
        format!("Fingerprint: {}", review.fingerprint),
        "Rules:".to_owned(),
    ];
    lines.extend(
        review
            .rules
            .iter()
            .enumerate()
            .map(|(index, rule)| format!("{}. {}", index + 1, rule)),
    );
    lines.push(format!("Nonce: {}", review.nonce));
    lines.push("Press y to confirm this policy; any other key cancels.".to_owned());
    lines
}
