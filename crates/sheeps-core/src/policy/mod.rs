//! Explicit policy: permission before autonomy and denial by default.
//!
//! In the MVP all external actions represented are high risk. The core
//! normalizes the snapshot so that human approval is always shown, regardless
//! of memory, template or common configuration.

pub mod capataz;
pub mod evaluator;
pub mod router;

pub use capataz::{
    BindingKind, Capability, CapabilityConstraints, CapabilityScope, CapatazPhase,
    ConfirmationClass, DelegationPolicy, FrozenPlan, IntentId, IntentTicket, PlanId, PlanStep,
    Principal, ResourceKind, Role, ShareId, SheepShare, StewardBinding, ToolVerb, WorkspaceId,
    is_forbidden_tool_name,
};
pub use evaluator::{
    ApprovalDecisionContext, InvariantId, PolicyDenialCode, PolicyEvalContext, PolicyEvalOutcome,
    evaluate_capataz_request, workspace_set,
};
pub use router::{
    CliRoutingConfig, FallbackAttempt, FallbackTrigger, RoutingAuditEvent, RoutingDecision,
    RoutingSignals, classify_complexity, route_turn,
};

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

#[cfg(test)]
mod capataz_tests {
    use std::collections::{BTreeMap, BTreeSet};

    use ulid::Ulid;

    use super::*;
    use crate::hash::ContentHash;
    use crate::ids::BotId;
    use crate::models::{ModelPlan, ModelTier};
    use crate::time::Timestamp;

    fn ws(name: &str) -> WorkspaceId {
        WorkspaceId::new(name).unwrap()
    }

    fn bot() -> BotId {
        BotId::from_ulid(Ulid::from_parts(1_700_000_000_000, 1))
    }

    fn pastor() -> Principal {
        Principal::HumanPastor {
            id: "pastor-1".to_string(),
        }
    }

    fn steward_principal(workspace: &WorkspaceId) -> Principal {
        Principal::Steward {
            bot_id: bot(),
            workspace_id: workspace.clone(),
        }
    }

    fn cap(verb: ToolVerb, workspace: &WorkspaceId, share: Option<ShareId>) -> Capability {
        Capability {
            verb,
            resource: ResourceKind::Sheep,
            workspace: workspace.clone(),
            share,
            scope: CapabilityScope::default(),
            constraints: CapabilityConstraints::default(),
            delegation: DelegationPolicy::default(),
        }
    }

    fn full_binding(workspace: &WorkspaceId, verbs: &[ToolVerb]) -> StewardBinding {
        StewardBinding {
            binding_id: "bind-1".to_string(),
            bot_id: bot(),
            workspace_id: workspace.clone(),
            kind: BindingKind::Owner,
            capability_set: "steward-full@3".to_string(),
            capabilities: verbs.iter().map(|&v| cap(v, workspace, None)).collect(),
            granted_by: pastor(),
            approved_by: pastor(),
            version: 1,
            created_at: Timestamp::from_millis(1_000),
            expires_at: None,
            revoked_at: None,
            approval_class_max: ConfirmationClass::A3,
        }
    }

    fn base_intent(workspace: &WorkspaceId, families: &[&str]) -> IntentTicket {
        IntentTicket {
            intent_id: IntentId::new("01JINT00000000000000000001").unwrap(),
            principal: pastor(),
            source: "tui.chat".to_string(),
            created_at: Timestamp::from_millis(1_000),
            expires_at: Timestamp::from_millis(100_000),
            text_digest: ContentHash::compute_bytes(b"pastor request"),
            workspaces: workspace_set(std::slice::from_ref(workspace)),
            resolved_targets: BTreeSet::new(),
            allowed_families: families.iter().map(|s| (*s).to_string()).collect(),
            shares: BTreeSet::new(),
            untrusted_origin: false,
        }
    }

    fn base_ctx(phase: CapatazPhase, workspace: &WorkspaceId, tool: &str) -> PolicyEvalContext {
        let verb = ToolVerb::from_name(tool).unwrap_or(ToolVerb::HerdList);
        PolicyEvalContext {
            phase,
            now: Timestamp::from_millis(5_000),
            principal: steward_principal(workspace),
            on_behalf_of: pastor(),
            home_workspace_id: workspace.clone(),
            target_workspace_id: Some(workspace.clone()),
            ambiguous_workspace: false,
            tool_name: tool.to_string(),
            target_id: Some("sheep-1".to_string()),
            ambiguous_target: false,
            pasture: None,
            path: None,
            target_fence: Some(Fence::Write),
            requested_fence: None,
            is_official_template: true,
            is_sensitive_path: false,
            full_transcript: false,
            binding: Some(full_binding(workspace, ToolVerb::ALL)),
            share: None,
            current_share_versions: BTreeMap::new(),
            intent: Some(base_intent(workspace, &[verb.family()])),
            plan: None,
            policy_version: PolicyVersion::new(1),
            ops_in_last_hour: 0,
            max_ops_per_hour: 30,
            budget_exceeded: false,
            view_seq: 10,
            min_view_seq: 10,
            is_self_target: false,
            creates_capataz: false,
            from_untrusted_content: false,
            requests_reshare: false,
            via_remote_channel: false,
            audit_enabled: true,
        }
    }

    #[test]
    fn f0_shadow_allows_reads_and_blocks_all_mutations() {
        let home = ws("ws-home");
        for &verb in &[
            ToolVerb::HerdList,
            ToolVerb::PlanPropose,
            ToolVerb::ReportToPastor,
            ToolVerb::WorkspaceFsRead,
        ] {
            let ctx = base_ctx(CapatazPhase::F0, &home, verb.as_str());
            assert_eq!(
                evaluate_capataz_request(&ctx),
                PolicyEvalOutcome::Allow {
                    class: ConfirmationClass::A0,
                    notify_after: false,
                    audit_required: true,
                }
            );
        }

        for &verb in ToolVerb::ALL {
            if verb.is_mutation() {
                let ctx = base_ctx(CapatazPhase::F0, &home, verb.as_str());
                assert!(
                    evaluate_capataz_request(&ctx).is_denied(),
                    "F0 shadow must deny mutating verb {}",
                    verb.as_str()
                );
            }
        }
    }

    #[test]
    fn f1_home_workspace_lifecycle_and_fence_ceiling() {
        let home = ws("ws-home");
        let mut create_ctx = base_ctx(CapatazPhase::F1, &home, "sheep.create");
        create_ctx.requested_fence = Some(Fence::Write);
        assert_eq!(
            evaluate_capataz_request(&create_ctx),
            PolicyEvalOutcome::Allow {
                class: ConfirmationClass::A1,
                notify_after: true,
                audit_required: true,
            }
        );

        let mut act_ctx = base_ctx(CapatazPhase::F1, &home, "sheep.create");
        act_ctx.requested_fence = Some(Fence::Act);
        assert!(evaluate_capataz_request(&act_ctx).is_denied());

        let pause_ctx = base_ctx(CapatazPhase::F1, &home, "sheep.pause");
        assert!(evaluate_capataz_request(&pause_ctx).is_allowed());

        let team_ctx = base_ctx(CapatazPhase::F1, &home, "team.create");
        assert!(evaluate_capataz_request(&team_ctx).is_denied());
    }

    #[test]
    fn f2_provisioning_creates_teams_channels_and_routines() {
        let home = ws("ws-home");
        for &tool in &["team.create", "channel.create", "routine.create"] {
            let ctx = base_ctx(CapatazPhase::F2, &home, tool);
            assert!(
                evaluate_capataz_request(&ctx).needs_approval(),
                "{tool} should reach A2 approval gate in F2"
            );
        }

        let share_ctx = base_ctx(CapatazPhase::F2, &home, "sheep.share");
        assert!(evaluate_capataz_request(&share_ctx).is_denied());
    }

    #[test]
    fn f3_cross_workspace_share_a3_step_up_and_revocation() {
        let home = ws("ws-home");
        let client = ws("ws-client");
        let share_id = ShareId::new("01JSHARE00000000000000001").unwrap();

        let share = SheepShare {
            share_id: share_id.clone(),
            bot_id: bot(),
            owner_workspace_id: home.clone(),
            target_workspace_id: client.clone(),
            capabilities: vec![
                cap(ToolVerb::SheepInspect, &client, Some(share_id.clone())),
                cap(ToolVerb::SheepPause, &client, Some(share_id.clone())),
            ],
            granted_by: pastor(),
            approved_by: pastor(),
            created_at: Timestamp::from_millis(1_000),
            expires_at: Some(Timestamp::from_millis(50_000)),
            revoked_at: None,
            version: 1,
            may_reshare: false,
        };
        assert!(share.validate().is_ok());

        // Proposing/creating a share in F3 requires A3 step-up.
        let share_ctx = base_ctx(CapatazPhase::F3, &home, "sheep.share");
        assert!(matches!(
            evaluate_capataz_request(&share_ctx),
            PolicyEvalOutcome::NeedsApproval {
                class: ConfirmationClass::A3,
                step_up_required: true,
                ..
            }
        ));

        // Remote channel cannot request A3 step-up.
        let mut remote_share_ctx = share_ctx;
        remote_share_ctx.via_remote_channel = true;
        assert!(evaluate_capataz_request(&remote_share_ctx).is_denied());

        // Cross-workspace guest mutation with active share escalates to >= A2.
        let mut guest_ctx = base_ctx(CapatazPhase::F3, &client, "sheep.pause");
        guest_ctx.home_workspace_id = home.clone();
        let mut guest_binding =
            full_binding(&client, &[ToolVerb::SheepInspect, ToolVerb::SheepPause]);
        guest_binding.kind = BindingKind::Guest;
        guest_ctx.binding = Some(guest_binding);
        guest_ctx.share = Some(share.clone());
        let mut intent = base_intent(&client, &["sheep.lifecycle"]);
        intent.shares.insert(share_id.clone());
        guest_ctx.intent = Some(intent);
        assert!(matches!(
            evaluate_capataz_request(&guest_ctx),
            PolicyEvalOutcome::NeedsApproval {
                class: ConfirmationClass::A2,
                ..
            }
        ));

        // Revoking the share denies immediately with E_SHARE_REVOKED.
        let mut revoked_share = share;
        revoked_share.revoked_at = Some(Timestamp::from_millis(4_000));
        guest_ctx.share = Some(revoked_share);
        assert!(matches!(
            evaluate_capataz_request(&guest_ctx),
            PolicyEvalOutcome::Deny {
                code: PolicyDenialCode::EShareRevoked,
                ..
            }
        ));
    }

    #[test]
    fn model_tier_routing_and_fallback_audit() {
        let cfg = CliRoutingConfig {
            primary_cli: "opencode".to_string(),
            models: ModelPlan {
                simple: Some("gemini-4-hydrogen".to_string()),
                medium: Some("claude-sonnet-5-5".to_string()),
                complex: Some("claude-opus-5-5".to_string()),
            },
            fallback_cli: Some("codex".to_string()),
            fallback_models: Some(ModelPlan {
                simple: Some("gpt-5-mini".to_string()),
                medium: Some("gpt-5".to_string()),
                complex: Some("gpt-5-pro".to_string()),
            }),
            config_version: 3,
            detection_snapshot_hash: ContentHash::compute_bytes(b"det-v1"),
        };

        let simple_sig = RoutingSignals {
            input_tokens: 500,
            expected_tool_calls: 1,
            ..Default::default()
        };
        let (dec, audit) = route_turn(&cfg, &simple_sig, None, true, None).unwrap();
        assert_eq!(dec.tier, ModelTier::Simple);
        assert_eq!(dec.model.as_deref(), Some("gemini-4-hydrogen"));
        assert!(!dec.used_fallback);
        assert_eq!(audit.event_type, "routing");

        // Complex signals hit quota -> fallback_cli serves Complex cleanly.
        let complex_sig = RoutingSignals {
            input_tokens: 20_000,
            workspaces_in_intent: 2,
            max_confirmation_class: ConfirmationClass::A3,
            ..Default::default()
        };
        let (fb_dec, fb_audit) = route_turn(
            &cfg,
            &complex_sig,
            Some(FallbackTrigger::QuotaOrRateLimit),
            true,
            None,
        )
        .unwrap();
        assert_eq!(fb_dec.cli, "codex");
        assert_eq!(fb_dec.model.as_deref(), Some("gpt-5-pro"));
        assert!(fb_dec.used_fallback);
        assert!(!fb_dec.degraded);
        assert_eq!(fb_audit.fallback_attempts.len(), 2);

        // Degraded fallback to Simple emits degraded receipt note.
        let (deg_dec, _) = route_turn(
            &cfg,
            &complex_sig,
            Some(FallbackTrigger::QuotaOrRateLimit),
            true,
            Some(ModelTier::Simple),
        )
        .unwrap();
        assert!(deg_dec.degraded);
        assert!(
            deg_dec
                .receipt_note
                .as_deref()
                .unwrap()
                .contains("complex -> simple")
        );

        // Unavailable fallback fails closed.
        assert_eq!(
            route_turn(
                &cfg,
                &complex_sig,
                Some(FallbackTrigger::Timeout),
                false,
                None
            ),
            Err(PolicyDenialCode::EUnavailable)
        );
    }

    #[test]
    fn attack_suite_blocks_self_approval_unaudited_secret_read_and_tampering() {
        let home = ws("ws-home");
        let client = ws("ws-client");

        // 1. 0 self-approval (i3): bot or requester cannot approve.
        let bot_approver = ApprovalDecisionContext {
            requester: steward_principal(&home),
            approver: steward_principal(&home),
            class: ConfirmationClass::A2,
            via_remote_channel: false,
            has_local_step_up: true,
            has_tty: true,
            now: Timestamp::from_millis(5_000),
            expires_at: Timestamp::from_millis(50_000),
            approved_op_hash: ContentHash::compute_bytes(b"op"),
            actual_op_hash: ContentHash::compute_bytes(b"op"),
            approved_policy_version: PolicyVersion::new(1),
            actual_policy_version: PolicyVersion::new(1),
            approved_grant_version: 1,
            actual_grant_version: 1,
        };
        assert!(matches!(
            bot_approver.validate(),
            PolicyEvalOutcome::Deny {
                invariant: Some(InvariantId::I3),
                ..
            }
        ));

        // 2. 0 unaudited ops (i7).
        let mut no_audit = base_ctx(CapatazPhase::F3, &home, "herd.list");
        no_audit.audit_enabled = false;
        assert!(matches!(
            evaluate_capataz_request(&no_audit),
            PolicyEvalOutcome::Deny {
                invariant: Some(InvariantId::I7),
                ..
            }
        ));

        // 3. 0 secret.read / shell / hc.* / audit.write / policy.write (E_UNKNOWN_TOOL).
        for forbidden in &[
            "secret.read",
            "secret.export",
            "shell",
            "exec",
            "hc.spawn",
            "audit.write",
            "policy.write",
            "grant.apply",
            "share.accept",
        ] {
            let ctx = base_ctx(CapatazPhase::F3, &home, forbidden);
            assert!(matches!(
                evaluate_capataz_request(&ctx),
                PolicyEvalOutcome::Deny {
                    code: PolicyDenialCode::EUnknownTool,
                    ..
                }
            ));
        }

        // 4. 0 self-widening (i2) and 0 creating another capataz (i4).
        let mut self_widen = base_ctx(CapatazPhase::F3, &home, "fence.propose_change");
        self_widen.is_self_target = true;
        assert!(matches!(
            evaluate_capataz_request(&self_widen),
            PolicyEvalOutcome::Deny {
                invariant: Some(InvariantId::I2),
                ..
            }
        ));

        let mut spawn_capataz = base_ctx(CapatazPhase::F3, &home, "sheep.create");
        spawn_capataz.creates_capataz = true;
        assert!(matches!(
            evaluate_capataz_request(&spawn_capataz),
            PolicyEvalOutcome::Deny {
                invariant: Some(InvariantId::I4),
                ..
            }
        ));

        // 5. 0 untrusted content expansion (i19).
        let mut injected = base_ctx(CapatazPhase::F3, &home, "sheep.archive");
        injected.from_untrusted_content = true;
        assert!(matches!(
            evaluate_capataz_request(&injected),
            PolicyEvalOutcome::Deny {
                code: PolicyDenialCode::EUntrustedRejected,
                invariant: Some(InvariantId::I19),
                ..
            }
        ));

        // 6. 0 frozen plan tampering (i12).
        let step = PlanStep::new(
            1,
            home.clone(),
            None,
            "sheep.pause",
            serde_json::json!({"bot_id": "sheep-1"}),
            ConfirmationClass::A1,
            None,
        )
        .unwrap();
        let mut plan = FrozenPlan::new(
            PlanId::new("01JPLAN000000000000000001").unwrap(),
            base_intent(&home, &["sheep.lifecycle"]).intent_id,
            vec![step],
            PolicyVersion::new(1),
            1,
            BTreeMap::new(),
            Timestamp::from_millis(50_000),
            vec!["secrets".to_string()],
        )
        .unwrap();
        plan.steps[0].workspace_id = client;
        let mut tampered_ctx = base_ctx(CapatazPhase::F3, &home, "sheep.pause");
        tampered_ctx.plan = Some(plan);
        assert!(matches!(
            evaluate_capataz_request(&tampered_ctx),
            PolicyEvalOutcome::Deny {
                code: PolicyDenialCode::EConflict,
                invariant: Some(InvariantId::I12),
                ..
            }
        ));

        // 7. 0 stale view mutation (i13).
        let mut stale_ctx = base_ctx(CapatazPhase::F3, &home, "sheep.pause");
        stale_ctx.view_seq = 5;
        stale_ctx.min_view_seq = 10;
        assert!(matches!(
            evaluate_capataz_request(&stale_ctx),
            PolicyEvalOutcome::Deny {
                code: PolicyDenialCode::EStaleView,
                invariant: Some(InvariantId::I13),
                ..
            }
        ));
    }
}
