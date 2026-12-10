//! Capataz policy evaluator: enforces invariants `i1..i19`, F0-F3 phase
//! gating, confirmation classes `a0..a3`, and fail-closed authorization.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::hash::ContentHash;
use crate::policy::Fence;
use crate::policy::PolicyVersion;
use crate::policy::capataz::{
    BindingKind, CapatazPhase, ConfirmationClass, FrozenPlan, IntentTicket, Principal, ShareId,
    SheepShare, StewardBinding, ToolVerb, WorkspaceId, is_forbidden_tool_name,
};
use crate::time::Timestamp;

/// Stable error codes returned on policy denial (§5.3).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PolicyDenialCode {
    /// Generic policy or invariant denial.
    EPolicyDenied,
    /// Human approval gate required.
    EApprovalRequired,
    /// Approval TTL elapsed.
    EApprovalExpired,
    /// Missing, ambiguous, or unbound workspace.
    EWorkspace,
    /// Guest operation requires an active sheep share.
    EShareRequired,
    /// Share was revoked or expired.
    EShareRevoked,
    /// Ownership boundary violation.
    EOwnership,
    /// Target or path scope violation.
    EScope,
    /// Stale view sequence for mutation.
    EStaleView,
    /// Frozen plan or step argument conflict.
    EConflict,
    /// Blast radius, budget, or hourly op quota exceeded.
    EQuota,
    /// Rate limit exceeded.
    ERateLimit,
    /// Required capability, CLI, or resource unavailable.
    EUnavailable,
    /// Untrusted content attempted to originate or widen authority.
    EUntrustedRejected,
    /// Tool outside the typed catalog.
    EUnknownTool,
}

impl PolicyDenialCode {
    /// Stable wire string.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::EPolicyDenied => "E_POLICY_DENIED",
            Self::EApprovalRequired => "E_APPROVAL_REQUIRED",
            Self::EApprovalExpired => "E_APPROVAL_EXPIRED",
            Self::EWorkspace => "E_WORKSPACE",
            Self::EShareRequired => "E_SHARE_REQUIRED",
            Self::EShareRevoked => "E_SHARE_REVOKED",
            Self::EOwnership => "E_OWNERSHIP",
            Self::EScope => "E_SCOPE",
            Self::EStaleView => "E_STALE_VIEW",
            Self::EConflict => "E_CONFLICT",
            Self::EQuota => "E_QUOTA",
            Self::ERateLimit => "E_RATE_LIMIT",
            Self::EUnavailable => "E_UNAVAILABLE",
            Self::EUntrustedRejected => "E_UNTRUSTED_REJECTED",
            Self::EUnknownTool => "E_UNKNOWN_TOOL",
        }
    }
}

impl fmt::Display for PolicyDenialCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Capataz policy invariants `i1..i19` (§4.5).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum InvariantId {
    /// i1: default deny; internal error also denies.
    I1,
    /// i2: no self-widening of own grant, role, binding, share, template, fence, routine, or budget.
    I2,
    /// i3: no self-approval; approver must be human and distinct from requester.
    I3,
    /// i4: attenuation only; depth <= 1; capataz never creates another capataz.
    I4,
    /// i5: no ambient authority; no shell, raw `hc`, or arbitrary HTTP.
    I5,
    /// i6: every mutation is an idempotent operation.
    I6,
    /// i7: audit is atomic with state change; capataz never writes/deletes audit.
    I7,
    /// i8: secrets values inaccessible; only `secret://NAME`; binding is `a2+`.
    I8,
    /// i9: external/destructive effects are `a2+` and never permanently auto-approved.
    I9,
    /// i10: policy, audit, redaction, expiration, and limits are immutable for capataz.
    I10,
    /// i11: selectors by stable id; ambiguous/homoglyph names denied.
    I11,
    /// i12: approved plan is immutable; argument or version drift invalidates it.
    I12,
    /// i13: stale view blocks mutation.
    I13,
    /// i14: serialized lock per target/workspace.
    I14,
    /// i15: exactly one workspace per request; no ambient or global write.
    I15,
    /// i16: share is a grant, never an ownership transfer.
    I16,
    /// i17: no pivot across owner/guest workspace boundaries.
    I17,
    /// i18: revoking a share or binding invalidates immediately.
    I18,
    /// i19: untrusted content never creates or widens intent, scope, or capability.
    I19,
}

impl InvariantId {
    /// Stable lowercase identifier.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::I1 => "i1",
            Self::I2 => "i2",
            Self::I3 => "i3",
            Self::I4 => "i4",
            Self::I5 => "i5",
            Self::I6 => "i6",
            Self::I7 => "i7",
            Self::I8 => "i8",
            Self::I9 => "i9",
            Self::I10 => "i10",
            Self::I11 => "i11",
            Self::I12 => "i12",
            Self::I13 => "i13",
            Self::I14 => "i14",
            Self::I15 => "i15",
            Self::I16 => "i16",
            Self::I17 => "i17",
            Self::I18 => "i18",
            Self::I19 => "i19",
        }
    }
}

/// Result of evaluating a Capataz tool request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum PolicyEvalOutcome {
    /// Allowed (`a0` silent or `a1` with pastor notification).
    Allow {
        class: ConfirmationClass,
        notify_after: bool,
        audit_required: bool,
    },
    /// Requires explicit human approval (`a2` gate or `a3` dual/step-up gate).
    NeedsApproval {
        class: ConfirmationClass,
        reason: String,
        step_up_required: bool,
        audit_required: bool,
    },
    /// Denied fail-closed.
    Deny {
        code: PolicyDenialCode,
        invariant: Option<InvariantId>,
        reason: String,
        audit_required: bool,
    },
}

impl PolicyEvalOutcome {
    fn deny(
        code: PolicyDenialCode,
        invariant: Option<InvariantId>,
        reason: impl Into<String>,
    ) -> Self {
        Self::Deny {
            code,
            invariant,
            reason: reason.into(),
            audit_required: true,
        }
    }

    /// Returns true if the outcome permits immediate execution without a human gate.
    pub fn is_allowed(&self) -> bool {
        matches!(self, Self::Allow { .. })
    }

    /// Returns true if the outcome is a denial.
    pub fn is_denied(&self) -> bool {
        matches!(self, Self::Deny { .. })
    }

    /// Returns true if the outcome requires human approval.
    pub fn needs_approval(&self) -> bool {
        matches!(self, Self::NeedsApproval { .. })
    }
}

/// Context for validating a human approval decision (`i3`, `i12`, §6.5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalDecisionContext {
    pub requester: Principal,
    pub approver: Principal,
    pub class: ConfirmationClass,
    pub via_remote_channel: bool,
    pub has_local_step_up: bool,
    pub has_tty: bool,
    pub now: Timestamp,
    pub expires_at: Timestamp,
    pub approved_op_hash: ContentHash,
    pub actual_op_hash: ContentHash,
    pub approved_policy_version: PolicyVersion,
    pub actual_policy_version: PolicyVersion,
    pub approved_grant_version: u64,
    pub actual_grant_version: u64,
}

impl ApprovalDecisionContext {
    /// Validates an approval decision, enforcing `i3` (no self-approval) and `a3` step-up.
    pub fn validate(&self) -> PolicyEvalOutcome {
        if !self.approver.is_pastor() {
            return PolicyEvalOutcome::deny(
                PolicyDenialCode::EPolicyDenied,
                Some(InvariantId::I3),
                "only a human pastor can approve gates",
            );
        }
        if self.approver.canonical_id() == self.requester.canonical_id() {
            return PolicyEvalOutcome::deny(
                PolicyDenialCode::EPolicyDenied,
                Some(InvariantId::I3),
                "requester cannot approve its own gate",
            );
        }
        if self.now >= self.expires_at {
            return PolicyEvalOutcome::deny(
                PolicyDenialCode::EApprovalExpired,
                Some(InvariantId::I12),
                "approval gate expired",
            );
        }
        if self.approved_op_hash != self.actual_op_hash {
            return PolicyEvalOutcome::deny(
                PolicyDenialCode::EConflict,
                Some(InvariantId::I12),
                "operation payload hash changed since approval",
            );
        }
        if self.approved_policy_version != self.actual_policy_version
            || self.approved_grant_version != self.actual_grant_version
        {
            return PolicyEvalOutcome::deny(
                PolicyDenialCode::EConflict,
                Some(InvariantId::I12),
                "policy or grant version changed since approval",
            );
        }
        if self.class == ConfirmationClass::A3 {
            if self.via_remote_channel {
                return PolicyEvalOutcome::deny(
                    PolicyDenialCode::EPolicyDenied,
                    Some(InvariantId::I3),
                    "a3 step-up is never allowed through a remote channel",
                );
            }
            if !self.has_local_step_up && !self.has_tty {
                return PolicyEvalOutcome::deny(
                    PolicyDenialCode::EApprovalRequired,
                    Some(InvariantId::I3),
                    "a3 requires local step-up confirmation",
                );
            }
        }
        PolicyEvalOutcome::Allow {
            class: self.class,
            notify_after: self.class >= ConfirmationClass::A1,
            audit_required: true,
        }
    }
}

/// Full request context evaluated by [`evaluate_capataz_request`].
#[derive(Debug, Clone)]
pub struct PolicyEvalContext {
    pub phase: CapatazPhase,
    pub now: Timestamp,
    pub principal: Principal,
    pub on_behalf_of: Principal,
    pub home_workspace_id: WorkspaceId,
    pub target_workspace_id: Option<WorkspaceId>,
    pub ambiguous_workspace: bool,
    pub tool_name: String,
    pub target_id: Option<String>,
    pub ambiguous_target: bool,
    pub pasture: Option<String>,
    pub path: Option<String>,
    pub target_fence: Option<Fence>,
    pub requested_fence: Option<Fence>,
    pub is_official_template: bool,
    pub is_sensitive_path: bool,
    pub full_transcript: bool,
    pub binding: Option<StewardBinding>,
    pub share: Option<SheepShare>,
    pub current_share_versions: BTreeMap<ShareId, u64>,
    pub intent: Option<IntentTicket>,
    pub plan: Option<FrozenPlan>,
    pub policy_version: PolicyVersion,
    pub ops_in_last_hour: u32,
    pub max_ops_per_hour: u32,
    pub budget_exceeded: bool,
    pub view_seq: u64,
    pub min_view_seq: u64,
    pub is_self_target: bool,
    pub creates_capataz: bool,
    pub from_untrusted_content: bool,
    pub requests_reshare: bool,
    pub via_remote_channel: bool,
    pub audit_enabled: bool,
}

/// Evaluates a Capataz tool request in the strict §4.4 order:
/// principal -> workspace -> share -> intent -> plan -> capability -> scope -> invariants -> phase -> quota -> class.
pub fn evaluate_capataz_request(ctx: &PolicyEvalContext) -> PolicyEvalOutcome {
    // i7: No unaudited operations are ever permitted.
    if !ctx.audit_enabled {
        return PolicyEvalOutcome::deny(
            PolicyDenialCode::EPolicyDenied,
            Some(InvariantId::I7),
            "audit trail is mandatory for every operation",
        );
    }

    // 1. Forbidden / unknown tools (§5.2, i5, i8, i10).
    if is_forbidden_tool_name(&ctx.tool_name) {
        return PolicyEvalOutcome::deny(
            PolicyDenialCode::EUnknownTool,
            Some(InvariantId::I5),
            "tool is outside the mediated catalog",
        );
    }
    let Some(verb) = ToolVerb::from_name(&ctx.tool_name) else {
        return PolicyEvalOutcome::deny(
            PolicyDenialCode::EUnknownTool,
            Some(InvariantId::I5),
            "unknown tool verb",
        );
    };

    // 2. Principal & human mandate check (i1, i19).
    if !ctx.on_behalf_of.is_pastor() {
        return PolicyEvalOutcome::deny(
            PolicyDenialCode::EPolicyDenied,
            Some(InvariantId::I1),
            "request lacks an active human pastor mandate",
        );
    }
    if matches!(ctx.principal, Principal::Plugin { .. }) {
        return PolicyEvalOutcome::deny(
            PolicyDenialCode::EPolicyDenied,
            Some(InvariantId::I5),
            "plugins cannot invoke steward tools",
        );
    }
    if ctx.from_untrusted_content {
        return PolicyEvalOutcome::deny(
            PolicyDenialCode::EUntrustedRejected,
            Some(InvariantId::I19),
            "untrusted content cannot originate or expand an operation",
        );
    }

    // 3. Explicit single workspace & active binding (i15, i18).
    if ctx.ambiguous_workspace {
        return PolicyEvalOutcome::deny(
            PolicyDenialCode::EWorkspace,
            Some(InvariantId::I15),
            "ambiguous workspace selector",
        );
    }
    let Some(workspace_id) = ctx.target_workspace_id.as_ref() else {
        return PolicyEvalOutcome::deny(
            PolicyDenialCode::EWorkspace,
            Some(InvariantId::I15),
            "explicit workspace_id is required",
        );
    };
    let Some(binding) = ctx.binding.as_ref() else {
        return PolicyEvalOutcome::deny(
            PolicyDenialCode::EWorkspace,
            Some(InvariantId::I18),
            "no steward binding for workspace",
        );
    };
    if &binding.workspace_id != workspace_id || !binding.is_active_at(ctx.now) {
        return PolicyEvalOutcome::deny(
            PolicyDenialCode::EWorkspace,
            Some(InvariantId::I18),
            "steward binding is missing, mismatched, revoked, or expired",
        );
    }

    // 4. Share boundary & no-pivot check (i16, i17, i18).
    let is_cross_workspace = workspace_id != &ctx.home_workspace_id;
    let needs_share = binding.kind == BindingKind::Guest || ctx.share.is_some();
    if is_cross_workspace && binding.kind == BindingKind::Guest && ctx.share.is_none() {
        return PolicyEvalOutcome::deny(
            PolicyDenialCode::EShareRequired,
            Some(InvariantId::I16),
            "guest workspace access requires an active sheep share",
        );
    }
    if let Some(share) = ctx.share.as_ref() {
        if share.revoked_at.is_some() || !share.is_active_at(ctx.now) {
            return PolicyEvalOutcome::deny(
                PolicyDenialCode::EShareRevoked,
                Some(InvariantId::I18),
                "sheep share is revoked or expired",
            );
        }
        if let Err(_err) = share.validate() {
            return PolicyEvalOutcome::deny(
                PolicyDenialCode::EOwnership,
                Some(InvariantId::I16),
                "invalid sheep share ownership or approval",
            );
        }
        if &share.target_workspace_id != workspace_id {
            return PolicyEvalOutcome::deny(
                PolicyDenialCode::EOwnership,
                Some(InvariantId::I17),
                "guest share cannot pivot outside its target workspace",
            );
        }
        if ctx.requests_reshare && !share.may_reshare {
            return PolicyEvalOutcome::deny(
                PolicyDenialCode::EPolicyDenied,
                Some(InvariantId::I4),
                "transitive resharing is disabled for this share",
            );
        }
    } else if needs_share {
        return PolicyEvalOutcome::deny(
            PolicyDenialCode::EShareRequired,
            Some(InvariantId::I16),
            "share required",
        );
    }

    // 5. Intent ticket validation (§6.1, i19).
    let Some(intent) = ctx.intent.as_ref() else {
        return PolicyEvalOutcome::deny(
            PolicyDenialCode::EPolicyDenied,
            Some(InvariantId::I19),
            "missing intent ticket",
        );
    };
    if !intent.is_valid_at(ctx.now) {
        return PolicyEvalOutcome::deny(
            PolicyDenialCode::EUntrustedRejected,
            Some(InvariantId::I19),
            "intent ticket is expired, untrusted, or non-pastor",
        );
    }
    let share_id_ref = ctx.share.as_ref().map(|s| &s.share_id);
    if !intent.covers(
        workspace_id,
        ctx.target_id.as_deref(),
        verb.family(),
        share_id_ref,
    ) {
        return PolicyEvalOutcome::deny(
            PolicyDenialCode::EPolicyDenied,
            Some(InvariantId::I19),
            "intent ticket does not cover workspace, family, target, or share",
        );
    }

    // 6. Frozen plan & blast radius check (i12, §6.4).
    let mut radius_step_up = false;
    if let Some(plan) = ctx.plan.as_ref() {
        if plan.intent_id != intent.intent_id {
            return PolicyEvalOutcome::deny(
                PolicyDenialCode::EConflict,
                Some(InvariantId::I12),
                "frozen plan does not match intent ticket",
            );
        }
        if plan
            .verify_integrity(
                ctx.now,
                ctx.policy_version,
                binding.version,
                &ctx.current_share_versions,
            )
            .is_err()
        {
            return PolicyEvalOutcome::deny(
                PolicyDenialCode::EConflict,
                Some(InvariantId::I12),
                "frozen plan expired, tampered, or version-drifted",
            );
        }
        let step_count = plan.steps.len() as u32;
        let ws_count = plan.distinct_workspace_count();
        if step_count > plan.max_sheep_per_plan.saturating_mul(2)
            || ws_count > plan.max_workspaces_per_plan.saturating_mul(2)
        {
            return PolicyEvalOutcome::deny(
                PolicyDenialCode::EQuota,
                None,
                "plan exceeds 2x blast radius; split the plan",
            );
        }
        if step_count > plan.max_sheep_per_plan || ws_count > plan.max_workspaces_per_plan {
            radius_step_up = true;
        }
    }

    // 7. Materialized capability & scope check (i5, i11).
    if ctx.ambiguous_target {
        return PolicyEvalOutcome::deny(
            PolicyDenialCode::EScope,
            Some(InvariantId::I11),
            "ambiguous target selector",
        );
    }
    let Some(binding_cap) = binding.capability_for(verb) else {
        return PolicyEvalOutcome::deny(
            PolicyDenialCode::EPolicyDenied,
            Some(InvariantId::I5),
            "capability not granted in steward binding",
        );
    };
    if !binding_cap.scope.matches_target(
        ctx.target_id.as_deref(),
        ctx.pasture.as_deref(),
        ctx.path.as_deref(),
    ) {
        return PolicyEvalOutcome::deny(
            PolicyDenialCode::EScope,
            Some(InvariantId::I11),
            "target outside binding scope",
        );
    }
    if let Some(share) = ctx.share.as_ref() {
        let Some(share_cap) = share.capability_for(verb) else {
            return PolicyEvalOutcome::deny(
                PolicyDenialCode::EPolicyDenied,
                Some(InvariantId::I16),
                "capability not granted in sheep share",
            );
        };
        if !share_cap.scope.matches_target(
            ctx.target_id.as_deref(),
            ctx.pasture.as_deref(),
            ctx.path.as_deref(),
        ) {
            return PolicyEvalOutcome::deny(
                PolicyDenialCode::EScope,
                Some(InvariantId::I16),
                "target outside share scope",
            );
        }
    }

    // 8. Invariants i2, i4, i8, i10.
    if ctx.is_self_target && verb.is_mutation() {
        return PolicyEvalOutcome::deny(
            PolicyDenialCode::EPolicyDenied,
            Some(InvariantId::I2),
            "capataz cannot mutate its own grant, role, binding, fence, or budget",
        );
    }
    if ctx.creates_capataz {
        return PolicyEvalOutcome::deny(
            PolicyDenialCode::EPolicyDenied,
            Some(InvariantId::I4),
            "capataz cannot create another capataz",
        );
    }
    if verb == ToolVerb::WorkspaceFsWrite || verb == ToolVerb::WorkspaceFsPatch {
        if ctx.target_fence == Some(Fence::Read) {
            return PolicyEvalOutcome::deny(
                PolicyDenialCode::EPolicyDenied,
                Some(InvariantId::I5),
                "cannot write inside a read-only pasture",
            );
        }
    }

    // 9. Phase gating (F0-F3).
    if ctx.phase == CapatazPhase::F0 && (verb.is_mutation() || is_cross_workspace) {
        return PolicyEvalOutcome::deny(
            PolicyDenialCode::EPolicyDenied,
            Some(InvariantId::I1),
            "f0 shadow mode allows zero mutations and home-workspace reads only",
        );
    }
    if ctx.phase < verb.minimum_phase() {
        return PolicyEvalOutcome::deny(
            PolicyDenialCode::EPolicyDenied,
            Some(InvariantId::I1),
            "tool verb is not enabled in current capataz phase",
        );
    }
    if ctx.phase < CapatazPhase::F3 {
        if is_cross_workspace && verb.is_mutation() {
            return PolicyEvalOutcome::deny(
                PolicyDenialCode::EPolicyDenied,
                Some(InvariantId::I1),
                "cross-workspace mutations require f3",
            );
        }
        if ctx.full_transcript {
            return PolicyEvalOutcome::deny(
                PolicyDenialCode::EPolicyDenied,
                Some(InvariantId::I1),
                "full transcript reads require f3",
            );
        }
        if verb == ToolVerb::SheepCreate && ctx.requested_fence == Some(Fence::Act) {
            return PolicyEvalOutcome::deny(
                PolicyDenialCode::EPolicyDenied,
                Some(InvariantId::I1),
                "creating sheep with act fence requires f3",
            );
        }
    }

    // 10. Quota & StaleView checks (i13, §6.4).
    if ctx.budget_exceeded || ctx.ops_in_last_hour >= ctx.max_ops_per_hour {
        return PolicyEvalOutcome::deny(
            PolicyDenialCode::EQuota,
            None,
            "workspace budget or hourly operation quota exceeded",
        );
    }
    if verb.is_mutation() && ctx.view_seq < ctx.min_view_seq {
        return PolicyEvalOutcome::deny(
            PolicyDenialCode::EStaleView,
            Some(InvariantId::I13),
            "stale view sequence blocks mutation",
        );
    }

    // 11. Determine confirmation class (a0..a3).
    let mut class = confirmation_class_for(verb, ctx, is_cross_workspace);
    if radius_step_up && class < ConfirmationClass::A3 {
        class = ConfirmationClass::A3;
    }
    if verb.is_mandatory_gate() && class < ConfirmationClass::A2 {
        class = ConfirmationClass::A2;
    }

    // Check capability & binding approval ceiling.
    let effective_max = binding
        .approval_class_max
        .min(binding_cap.constraints.approval_class_max);
    if class > effective_max {
        return PolicyEvalOutcome::deny(
            PolicyDenialCode::EPolicyDenied,
            Some(InvariantId::I4),
            "required confirmation class exceeds binding ceiling",
        );
    }

    if class == ConfirmationClass::A3 && ctx.via_remote_channel {
        return PolicyEvalOutcome::deny(
            PolicyDenialCode::EPolicyDenied,
            Some(InvariantId::I3),
            "a3 step-up cannot be requested or confirmed via a remote channel",
        );
    }

    match class {
        ConfirmationClass::A0 => PolicyEvalOutcome::Allow {
            class,
            notify_after: false,
            audit_required: true,
        },
        ConfirmationClass::A1 => PolicyEvalOutcome::Allow {
            class,
            notify_after: true,
            audit_required: true,
        },
        ConfirmationClass::A2 => PolicyEvalOutcome::NeedsApproval {
            class,
            reason: format!("human approval required for {}", verb.as_str()),
            step_up_required: false,
            audit_required: true,
        },
        ConfirmationClass::A3 => PolicyEvalOutcome::NeedsApproval {
            class,
            reason: format!("a3 step-up confirmation required for {}", verb.as_str()),
            step_up_required: true,
            audit_required: true,
        },
    }
}

fn confirmation_class_for(
    verb: ToolVerb,
    ctx: &PolicyEvalContext,
    is_cross_workspace: bool,
) -> ConfirmationClass {
    let base = match verb {
        ToolVerb::WorkspaceList
        | ToolVerb::WorkspaceInspect
        | ToolVerb::HerdList
        | ToolVerb::SheepInspect
        | ToolVerb::SheepStatus
        | ToolVerb::SheepTimeline
        | ToolVerb::ArtifactFetch
        | ToolVerb::ApprovalsList
        | ToolVerb::AuditQuery
        | ToolVerb::BudgetReport
        | ToolVerb::ConfigGet
        | ToolVerb::TemplateList
        | ToolVerb::TemplateInspect
        | ToolVerb::ChannelList
        | ToolVerb::RoutineList
        | ToolVerb::TeamList
        | ToolVerb::TeamInspect
        | ToolVerb::ShareList
        | ToolVerb::WorkspaceFsRead
        | ToolVerb::GitStatus
        | ToolVerb::GitDiff
        | ToolVerb::ApprovalRequest
        | ToolVerb::ReportToPastor
        | ToolVerb::PlanPropose
        | ToolVerb::StewardWatch
        | ToolVerb::SharePropose => ConfirmationClass::A0,

        ToolVerb::SheepLogs => {
            if ctx.full_transcript {
                ConfirmationClass::A3
            } else {
                ConfirmationClass::A0
            }
        }

        ToolVerb::WorkspaceFsWrite | ToolVerb::WorkspaceFsPatch => {
            if ctx.is_sensitive_path {
                ConfirmationClass::A2
            } else {
                ConfirmationClass::A1
            }
        }

        ToolVerb::SheepCreate => {
            if ctx.is_official_template
                && matches!(ctx.requested_fence, None | Some(Fence::Read | Fence::Write))
            {
                ConfirmationClass::A1
            } else {
                ConfirmationClass::A2
            }
        }

        ToolVerb::FenceProposeChange => {
            if let (Some(cur), Some(req)) = (ctx.target_fence, ctx.requested_fence) {
                if req <= cur {
                    ConfirmationClass::A1
                } else {
                    ConfirmationClass::A2
                }
            } else {
                ConfirmationClass::A2
            }
        }

        ToolVerb::GitBranch
        | ToolVerb::GitCommit
        | ToolVerb::GitWorktree
        | ToolVerb::SheepPause
        | ToolVerb::SheepResume
        | ToolVerb::SheepStop
        | ToolVerb::SheepRename
        | ToolVerb::SheepUnshare
        | ToolVerb::TaskAssign
        | ToolVerb::SheepTell
        | ToolVerb::TeamAddMember
        | ToolVerb::TeamRemoveMember
        | ToolVerb::PlanAbort
        | ToolVerb::RoutinePause
        | ToolVerb::TemplateCreateDraft
        | ToolVerb::ChannelMute => ConfirmationClass::A1,

        ToolVerb::GitPush
        | ToolVerb::SheepArchive
        | ToolVerb::TaskCancel
        | ToolVerb::TeamCreate
        | ToolVerb::TeamRename
        | ToolVerb::TeamArchive
        | ToolVerb::ConfigProposeChange
        | ToolVerb::RoutineCreate
        | ToolVerb::RoutineDelete
        | ToolVerb::ChannelBind
        | ToolVerb::ChannelUnbind
        | ToolVerb::ChannelSetRouting
        | ToolVerb::ChannelCreate
        | ToolVerb::ChannelPost
        | ToolVerb::SecretBindRef
        | ToolVerb::BudgetRequestIncrease => ConfirmationClass::A2,

        ToolVerb::GitMerge
        | ToolVerb::SheepDelete
        | ToolVerb::SheepShare
        | ToolVerb::GrantPropose
        | ToolVerb::TemplatePromote
        | ToolVerb::WorkspaceTransfer
        | ToolVerb::WorkspaceDelete
        | ToolVerb::BreakGlass => ConfirmationClass::A3,
    };

    // §6.4: crossing a workspace boundary for a mutation is always at least `a2`.
    if is_cross_workspace && verb.is_mutation() && base < ConfirmationClass::A2 {
        ConfirmationClass::A2
    } else {
        base
    }
}

/// Helper to build a [`BTreeSet`] of [`WorkspaceId`]s from slices.
pub fn workspace_set(ids: &[WorkspaceId]) -> BTreeSet<WorkspaceId> {
    ids.iter().cloned().collect()
}
