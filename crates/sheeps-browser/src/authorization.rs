//! Effective browser authorization.
//!
//! The grant, ceiling, origin scope, profile binding, and approval are all
//! checked outside the bot sandbox. A missing tool is absent from the catalog
//! and a direct call is still `E_UNKNOWN_TOOL`.

use std::collections::{BTreeMap, BTreeSet};

use sheeps_core::hash::ContentHash;
use sheeps_core::ids::{BotId, RunId};
use sheeps_core::time::Timestamp;

use crate::class::{ApprovalClass, BrowserTool};
use crate::error::{BrowserError, BrowserResult};
use crate::origin::Origin;
use crate::profile::{DataClass, ProfileId};
use crate::session::TabHandle;

/// Provenance of text supplied to the browser family by the coordinator.
///
/// The same taint model the public-web family uses: a URL derived from an
/// authenticated browser read must never be reused as public egress. The
/// coordinator sets this explicitly; a model never can.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ContentTaint {
    /// Public text with no authenticated provenance.
    Public,
    /// Untrusted public page text.
    PublicUntrusted,
    /// Text derived from an authenticated browser session.
    Authenticated,
}

impl ContentTaint {
    /// Explicit default used when the coordinator supplies no provenance.
    pub const DEFAULT: Self = Self::Public;
}

impl Default for ContentTaint {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Caller identity for one tool invocation.
#[derive(Debug, Clone)]
pub struct Principal {
    /// Bot making the call.
    pub bot_id: BotId,
    /// Active run.
    pub run_id: RunId,
    /// Bound workspace; exactly one per call.
    pub workspace_id: String,
    /// Effective browser grant.
    pub grant: BrowserGrant,
    /// Trusted provenance of URLs supplied to `browser.open`.
    pub taint: ContentTaint,
}

impl Principal {
    /// Build a principal and reject an empty workspace.
    pub fn new(
        bot_id: BotId,
        run_id: RunId,
        workspace_id: impl Into<String>,
        grant: BrowserGrant,
    ) -> BrowserResult<Self> {
        let workspace_id = workspace_id.into();
        if workspace_id.is_empty() || workspace_id.len() > 128 {
            return Err(BrowserError::InvalidRequest("workspace_id"));
        }
        Ok(Self {
            bot_id,
            run_id,
            workspace_id,
            grant,
            taint: ContentTaint::DEFAULT,
        })
    }

    /// Set trusted content provenance. A model-supplied value can never reach
    /// this field: the coordinator owns it.
    pub const fn with_taint(mut self, taint: ContentTaint) -> Self {
        self.taint = taint;
        self
    }
}

/// Capability grant for `browser.*`.
#[derive(Debug, Clone)]
pub struct BrowserGrant {
    /// Tools explicitly granted. No tool is implied.
    pub tools: BTreeSet<BrowserTool>,
    /// Maximum class the grant may exercise.
    pub max_class: ApprovalClass,
    /// Origins already declared by the run or workspace.
    pub origins: BTreeSet<Origin>,
    /// Profiles this bot may bind.
    pub profiles: BTreeSet<ProfileId>,
    /// Highest profile data class the provider may receive.
    pub provider_clearance: DataClass,
    /// Whether a new origin may be approved inside the run.
    pub allow_new_origins: bool,
    /// Highest artifact class this grant may upload to a page. Artifacts
    /// above it need an explicit destination policy and are refused.
    pub upload_clearance: DataClass,
    /// Per-destination upload policy. A destination absent here refuses every
    /// upload, whatever `upload_clearance` says.
    pub upload_destinations: BTreeMap<Origin, DataClass>,
    /// Whether the pastor explicitly granted an authenticated browser session
    /// for this run. A handoff never authenticates a profile without it.
    pub allow_authenticated_sessions: bool,
    /// Monotonic grant version used in approvals.
    pub version: u64,
}

impl BrowserGrant {
    /// Empty grant with conservative defaults.
    pub fn empty() -> Self {
        Self {
            tools: BTreeSet::new(),
            max_class: ApprovalClass::A0,
            origins: BTreeSet::new(),
            profiles: BTreeSet::new(),
            provider_clearance: DataClass::Public,
            allow_new_origins: false,
            upload_clearance: DataClass::Public,
            upload_destinations: BTreeMap::new(),
            allow_authenticated_sessions: false,
            version: 1,
        }
    }

    /// Permit authenticated sessions after an explicit pastor grant. This is
    /// a coordinator-side decision, never a tool argument.
    pub const fn authenticated_sessions(mut self, allowed: bool) -> Self {
        self.allow_authenticated_sessions = allowed;
        self
    }

    /// Grant a set of tools.
    pub fn tools(mut self, tools: impl IntoIterator<Item = BrowserTool>) -> Self {
        self.tools.extend(tools);
        self
    }

    /// Set the class ceiling.
    pub const fn max_class(mut self, class: ApprovalClass) -> Self {
        self.max_class = class;
        self
    }

    /// Declare an origin.
    pub fn allow_origin(mut self, origin: Origin) -> Self {
        self.origins.insert(origin);
        self
    }

    /// Allow one profile binding.
    pub fn allow_profile(mut self, profile: ProfileId) -> Self {
        self.profiles.insert(profile);
        self
    }

    /// Set provider clearance for profile content.
    pub const fn provider_clearance(mut self, class: DataClass) -> Self {
        self.provider_clearance = class;
        self
    }

    /// Allow a2 approval for origins outside the declared set.
    pub const fn allow_new_origins(mut self, allowed: bool) -> Self {
        self.allow_new_origins = allowed;
        self
    }

    /// Set the highest artifact class that may be uploaded.
    pub const fn upload_clearance(mut self, class: DataClass) -> Self {
        self.upload_clearance = class;
        self
    }

    /// Allow uploads to one origin, up to `class`.
    pub fn allow_upload_destination(mut self, origin: Origin, class: DataClass) -> Self {
        self.upload_destinations.insert(origin, class);
        self
    }

    /// Whether an artifact of `class` may be uploaded to `origin`.
    pub fn allows_upload_destination(&self, origin: &Origin, class: DataClass) -> bool {
        self.upload_destinations
            .get(origin)
            .is_some_and(|allowed| class <= *allowed)
    }

    /// Set the grant version used by approval binding.
    pub const fn version(mut self, version: u64) -> Self {
        self.version = version;
        self
    }

    /// Whether the tool is granted.
    pub fn allows_tool(&self, tool: BrowserTool) -> bool {
        self.tools.contains(&tool)
    }

    /// Whether the origin is already declared.
    pub fn allows_origin(&self, origin: &Origin) -> bool {
        self.origins.contains(origin)
    }

    /// Whether the profile is bound to this grant.
    pub fn allows_profile(&self, profile: &ProfileId) -> bool {
        self.profiles.contains(profile)
    }
}

/// Exact human approval for one operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalProof {
    /// Hash of the exact operation payload.
    pub op_hash: ContentHash,
    /// Tab the approval applies to.
    pub tab_handle: TabHandle,
    /// Page digest observed when approval was requested.
    pub page_digest: Option<ContentHash>,
    /// Policy version in force.
    pub policy_version: u64,
    /// Grant version in force.
    pub grant_version: u64,
    /// Expiry decided by the coordinator.
    pub expires_at: Timestamp,
    /// Whether a human made the decision.
    pub approved_by_human: bool,
    /// Whether local step-up completed (required for `a3`).
    pub step_up: bool,
}

impl ApprovalProof {
    /// Whether the proof is still valid at `now`.
    pub fn is_live(&self, now: Timestamp) -> bool {
        now <= self.expires_at
    }
}

/// Human-readable, sanitized description of what is being approved.
///
/// It never carries typed values or page text beyond a short, sanitized
/// accessible name; a typed value appears only as a short digest.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ApprovalSummary {
    /// One line shown first, e.g. `click "Send" on https://example.com`.
    pub headline: String,
    /// Ordered label/value pairs.
    pub details: Vec<(String, String)>,
}

impl ApprovalSummary {
    /// Start a summary with a sanitized headline.
    pub fn new(headline: &str) -> Self {
        Self {
            headline: clean(headline),
            details: Vec::new(),
        }
    }

    /// Append one sanitized detail.
    pub fn detail(mut self, label: &str, value: &str) -> Self {
        self.details.push((clean(label), clean(value)));
        self
    }
}

fn clean(raw: &str) -> String {
    crate::text::sanitize_text(raw, 256).text
}

/// Gate returned to the caller when a human decision is required.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalRequest {
    /// Tool that needs approval.
    pub tool: BrowserTool,
    /// Class that triggered the gate.
    pub class: ApprovalClass,
    /// Exact operation hash.
    pub op_hash: ContentHash,
    /// Bound profile.
    pub profile_id: ProfileId,
    /// Tab concerned, when the tool uses one.
    pub tab_handle: Option<TabHandle>,
    /// Origin of the operation.
    pub origin: Option<Origin>,
    /// Page digest at request time.
    pub page_digest: Option<ContentHash>,
    /// Policy version.
    pub policy_version: u64,
    /// Grant version.
    pub grant_version: u64,
    /// Expiry of the requested decision. Fixed when first issued.
    pub expires_at: Timestamp,
    /// What a human reads before deciding.
    pub summary: ApprovalSummary,
}

impl ApprovalRequest {
    /// Verify that a proof matches this exact request.
    pub fn verify(&self, proof: &ApprovalProof, now: Timestamp) -> BrowserResult<()> {
        if !proof.is_live(now) {
            return Err(BrowserError::ApprovalExpired);
        }
        if proof.op_hash != self.op_hash
            || proof.page_digest != self.page_digest
            || proof.policy_version != self.policy_version
            || proof.grant_version != self.grant_version
            || proof.expires_at != self.expires_at
        {
            return Err(BrowserError::ApprovalMismatch);
        }
        if let Some(handle) = &self.tab_handle {
            if proof.tab_handle != *handle {
                return Err(BrowserError::ApprovalMismatch);
            }
        }
        if !proof.approved_by_human {
            return Err(BrowserError::ApprovalMismatch);
        }
        if self.class.needs_step_up() && !proof.step_up {
            return Err(BrowserError::ApprovalMismatch);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hash(raw: &[u8]) -> ContentHash {
        ContentHash::compute_bytes(raw)
    }

    fn request(now: Timestamp) -> ApprovalRequest {
        ApprovalRequest {
            tool: BrowserTool::Act,
            class: ApprovalClass::A2,
            op_hash: hash(b"op"),
            profile_id: ProfileId::for_run(RunId::from_ulid(ulid::Ulid::new())),
            tab_handle: Some(TabHandle::from_u128(1)),
            origin: Some(Origin::parse("https://example.com").unwrap()),
            page_digest: Some(hash(b"page")),
            policy_version: 3,
            grant_version: 2,
            expires_at: now.checked_add(1_000).unwrap(),
            summary: ApprovalSummary::new("click Send"),
        }
    }

    fn proof(request: &ApprovalRequest) -> ApprovalProof {
        ApprovalProof {
            op_hash: request.op_hash,
            tab_handle: request.tab_handle.clone().unwrap(),
            page_digest: request.page_digest,
            policy_version: 3,
            grant_version: 2,
            expires_at: request.expires_at,
            approved_by_human: true,
            step_up: false,
        }
    }

    #[test]
    fn grant_is_deny_by_default() {
        let grant = BrowserGrant::empty();
        assert!(!grant.allows_tool(BrowserTool::Read));
        assert!(grant.origins.is_empty());
    }

    #[test]
    fn proof_matches_the_exact_operation() {
        let now = Timestamp::from_millis(10);
        let request = request(now);
        assert!(request.verify(&proof(&request), now).is_ok());

        let mut changed = proof(&request);
        changed.op_hash = hash(b"other");
        assert_eq!(
            request.verify(&changed, now),
            Err(BrowserError::ApprovalMismatch)
        );
    }

    #[test]
    fn expired_proof_is_refused() {
        let now = Timestamp::from_millis(10);
        let request = request(now);
        assert_eq!(
            request.verify(&proof(&request), Timestamp::from_millis(2_000)),
            Err(BrowserError::ApprovalExpired)
        );
    }

    #[test]
    fn proof_must_carry_the_original_expiry() {
        let now = Timestamp::from_millis(10);
        let request = request(now);
        let mut stretched = proof(&request);
        stretched.expires_at = now.checked_add(10_000_000).unwrap();
        assert_eq!(
            request.verify(&stretched, now),
            Err(BrowserError::ApprovalMismatch)
        );
    }

    #[test]
    fn summary_is_sanitized() {
        let summary = ApprovalSummary::new("click\u{1b}[31m Send\u{202e}")
            .detail("origin", "https://example.com\u{7}");
        assert_eq!(summary.headline, "click Send");
        assert_eq!(summary.details[0].1, "https://example.com");
    }

    #[test]
    fn a3_requires_step_up() {
        let now = Timestamp::from_millis(10);
        let mut request = request(now);
        request.class = ApprovalClass::A3;
        let proof = proof(&request);
        assert_eq!(
            request.verify(&proof, now),
            Err(BrowserError::ApprovalMismatch)
        );
        let mut stepped = proof;
        stepped.step_up = true;
        assert!(request.verify(&stepped, now).is_ok());
    }

    #[test]
    fn bot_approval_is_not_a_human_approval() {
        let now = Timestamp::from_millis(10);
        let request = request(now);
        let mut bot = proof(&request);
        bot.approved_by_human = false;
        assert_eq!(
            request.verify(&bot, now),
            Err(BrowserError::ApprovalMismatch)
        );
    }
}
