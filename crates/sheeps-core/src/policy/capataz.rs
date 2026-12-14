//! Capataz F0-F3 domain model: capabilities, steward bindings, shares,
//! confirmation classes, intent tickets, and frozen plans.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::error::{DomainError, DomainResult};
use crate::hash::ContentHash;
use crate::ids::BotId;
use crate::policy::PolicyVersion;
use crate::time::Timestamp;

/// Macro for validated non-empty string identifier newtypes.
macro_rules! string_id_type {
    ($(#[$meta:meta])* $name:ident, $field:literal) => {
        $(#[$meta])*
        #[derive(
            Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
        )]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            /// Creates a validated non-empty identifier without control characters or whitespace.
            pub fn new(raw: impl Into<String>) -> DomainResult<Self> {
                let value = raw.into();
                if value.is_empty()
                    || value.len() > 128
                    || value.chars().any(|ch| ch.is_control() || ch.is_whitespace())
                {
                    return Err(DomainError::invalid_value($field));
                }
                Ok(Self(value))
            }

            /// Returns the inner identifier string.
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

string_id_type!(
    /// Workspace tenancy boundary identifier.
    WorkspaceId,
    "workspace_id"
);
string_id_type!(
    /// Cross-workspace sheep share identifier.
    ShareId,
    "share_id"
);
string_id_type!(
    /// Authenticated pastor intent ticket identifier.
    IntentId,
    "intent_id"
);
string_id_type!(
    /// Frozen plan identifier.
    PlanId,
    "plan_id"
);

/// Release phase for Capataz capability gating (F0-F3).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum CapatazPhase {
    /// F0: shadow analyst (read + `plan.propose` + `report.to_pastor` in home workspace, 0 mutations).
    F0,
    /// F1: home-workspace sheep lifecycle + read-only guest bindings.
    F1,
    /// F2: conversational provisioning (teams, channels, routines, config/fence proposals, mediated content/git).
    F2,
    /// F3: cross-workspace sharing, `a3` step-up, grant proposals, and destructive purge.
    F3,
}

impl CapatazPhase {
    /// Stable lowercase representation.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::F0 => "f0",
            Self::F1 => "f1",
            Self::F2 => "f2",
            Self::F3 => "f3",
        }
    }
}

impl fmt::Display for CapatazPhase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Confirmation class for mediated Capataz operations (`a0..a3`).
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    Serialize,
    Deserialize,
    JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum ConfirmationClass {
    /// Read or reversible internal effect with no notification.
    #[default]
    A0,
    /// Reversible, limited mutation with notification.
    A1,
    /// Human gate with exact payload and TTL.
    A2,
    /// Double confirmation + local step-up outside remote channels.
    A3,
}

impl ConfirmationClass {
    /// Stable lowercase representation.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::A0 => "a0",
            Self::A1 => "a1",
            Self::A2 => "a2",
            Self::A3 => "a3",
        }
    }
}

impl fmt::Display for ConfirmationClass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Authenticated principal in the Capataz authorization model.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Principal {
    /// Human operator and workspace owner.
    HumanPastor { id: String },
    /// Read-only human viewer.
    HumanViewer { id: String },
    /// Standard sheep executing inside its own fence.
    Bot {
        bot_id: BotId,
        owner_workspace_id: WorkspaceId,
    },
    /// Capataz steward binding in one workspace.
    Steward {
        bot_id: BotId,
        workspace_id: WorkspaceId,
    },
    /// Guest binding of a shared sheep in a target workspace.
    Share { share_id: ShareId },
    /// Deterministic coordinator clock/reconciler/scheduler.
    SystemCoordinator,
    /// Subprocess plugin with manifest-declared capabilities.
    Plugin { id: String },
}

impl Principal {
    /// Returns true if this principal is the human pastor.
    pub fn is_pastor(&self) -> bool {
        matches!(self, Self::HumanPastor { .. })
    }

    /// Returns true if this principal is any human identity.
    pub fn is_human(&self) -> bool {
        matches!(self, Self::HumanPastor { .. } | Self::HumanViewer { .. })
    }

    /// Returns true if this principal is a bot, steward, or share identity.
    pub fn is_bot_like(&self) -> bool {
        matches!(
            self,
            Self::Bot { .. } | Self::Steward { .. } | Self::Share { .. }
        )
    }

    /// Canonical string representation for audit and equality checks.
    pub fn canonical_id(&self) -> String {
        match self {
            Self::HumanPastor { id } => format!("human:pastor:{id}"),
            Self::HumanViewer { id } => format!("human:viewer:{id}"),
            Self::Bot {
                bot_id,
                owner_workspace_id,
            } => format!("bot:{bot_id}@{owner_workspace_id}"),
            Self::Steward {
                bot_id,
                workspace_id,
            } => format!("steward:{bot_id}@{workspace_id}"),
            Self::Share { share_id } => format!("share:{share_id}"),
            Self::SystemCoordinator => "system:coordinator".to_string(),
            Self::Plugin { id } => format!("plugin:{id}"),
        }
    }
}

/// Role template (maximum capability ceiling; never authorizes on its own).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// Ordinary worker sheep.
    Sheep,
    /// Read/review sheep.
    Reviewer,
    /// Code fixer sheep.
    Fixer,
    /// Privileged cross-workspace orchestrator (`capataz` / `bento`).
    Steward,
}

/// Domain resource kinds governed by capabilities.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ResourceKind {
    Workspace,
    Sheep,
    Team,
    Channel,
    Pasture,
    Routine,
    Template,
    Budget,
    Artifact,
    Audit,
    Content,
    Share,
    Plan,
    Approval,
    Secret,
    Config,
}

/// Typed Capataz tool catalog verbs.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
pub enum ToolVerb {
    WorkspaceList,
    WorkspaceInspect,
    HerdList,
    SheepInspect,
    SheepStatus,
    SheepTimeline,
    SheepLogs,
    ArtifactFetch,
    ApprovalsList,
    AuditQuery,
    BudgetReport,
    ConfigGet,
    TemplateList,
    TemplateInspect,
    ChannelList,
    RoutineList,
    TeamList,
    TeamInspect,
    ShareList,
    WorkspaceFsRead,
    WorkspaceFsWrite,
    WorkspaceFsPatch,
    GitStatus,
    GitDiff,
    GitBranch,
    GitCommit,
    GitWorktree,
    GitPush,
    GitMerge,
    SheepCreate,
    SheepPause,
    SheepResume,
    SheepStop,
    SheepRename,
    SheepArchive,
    SheepDelete,
    SheepShare,
    SheepUnshare,
    SharePropose,
    TaskAssign,
    SheepTell,
    TaskCancel,
    TeamCreate,
    TeamRename,
    TeamAddMember,
    TeamRemoveMember,
    TeamArchive,
    ApprovalRequest,
    ReportToPastor,
    PlanPropose,
    PlanAbort,
    FenceProposeChange,
    ConfigProposeChange,
    TemplateCreateDraft,
    TemplatePromote,
    RoutineCreate,
    RoutinePause,
    RoutineDelete,
    ChannelBind,
    ChannelUnbind,
    ChannelSetRouting,
    ChannelCreate,
    ChannelPost,
    ChannelMute,
    SecretBindRef,
    BudgetRequestIncrease,
    GrantPropose,
    StewardWatch,
    WorkspaceTransfer,
    WorkspaceDelete,
    BreakGlass,
}

impl ToolVerb {
    /// Every catalog verb, in declaration order.
    pub const ALL: &'static [Self] = &[
        Self::WorkspaceList,
        Self::WorkspaceInspect,
        Self::HerdList,
        Self::SheepInspect,
        Self::SheepStatus,
        Self::SheepTimeline,
        Self::SheepLogs,
        Self::ArtifactFetch,
        Self::ApprovalsList,
        Self::AuditQuery,
        Self::BudgetReport,
        Self::ConfigGet,
        Self::TemplateList,
        Self::TemplateInspect,
        Self::ChannelList,
        Self::RoutineList,
        Self::TeamList,
        Self::TeamInspect,
        Self::ShareList,
        Self::WorkspaceFsRead,
        Self::WorkspaceFsWrite,
        Self::WorkspaceFsPatch,
        Self::GitStatus,
        Self::GitDiff,
        Self::GitBranch,
        Self::GitCommit,
        Self::GitWorktree,
        Self::GitPush,
        Self::GitMerge,
        Self::SheepCreate,
        Self::SheepPause,
        Self::SheepResume,
        Self::SheepStop,
        Self::SheepRename,
        Self::SheepArchive,
        Self::SheepDelete,
        Self::SheepShare,
        Self::SheepUnshare,
        Self::SharePropose,
        Self::TaskAssign,
        Self::SheepTell,
        Self::TaskCancel,
        Self::TeamCreate,
        Self::TeamRename,
        Self::TeamAddMember,
        Self::TeamRemoveMember,
        Self::TeamArchive,
        Self::ApprovalRequest,
        Self::ReportToPastor,
        Self::PlanPropose,
        Self::PlanAbort,
        Self::FenceProposeChange,
        Self::ConfigProposeChange,
        Self::TemplateCreateDraft,
        Self::TemplatePromote,
        Self::RoutineCreate,
        Self::RoutinePause,
        Self::RoutineDelete,
        Self::ChannelBind,
        Self::ChannelUnbind,
        Self::ChannelSetRouting,
        Self::ChannelCreate,
        Self::ChannelPost,
        Self::ChannelMute,
        Self::SecretBindRef,
        Self::BudgetRequestIncrease,
        Self::GrantPropose,
        Self::StewardWatch,
        Self::WorkspaceTransfer,
        Self::WorkspaceDelete,
        Self::BreakGlass,
    ];

    /// Returns true if this verb can change state (anything outside the F0 shadow set).
    pub const fn is_mutation(self) -> bool {
        !self.is_f0_shadow_allowed()
    }

    /// Parses a catalog tool name into a typed [`ToolVerb`].
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "workspace.list" => Some(Self::WorkspaceList),
            "workspace.inspect" => Some(Self::WorkspaceInspect),
            "herd.list" => Some(Self::HerdList),
            "sheep.inspect" => Some(Self::SheepInspect),
            "sheep.status" => Some(Self::SheepStatus),
            "sheep.timeline" => Some(Self::SheepTimeline),
            "sheep.logs" => Some(Self::SheepLogs),
            "artifact.fetch" => Some(Self::ArtifactFetch),
            "approvals.list" => Some(Self::ApprovalsList),
            "audit.query" => Some(Self::AuditQuery),
            "budget.report" => Some(Self::BudgetReport),
            "config.get" => Some(Self::ConfigGet),
            "template.list" => Some(Self::TemplateList),
            "template.inspect" => Some(Self::TemplateInspect),
            "channel.list" => Some(Self::ChannelList),
            "routine.list" => Some(Self::RoutineList),
            "team.list" => Some(Self::TeamList),
            "team.inspect" => Some(Self::TeamInspect),
            "share.list" => Some(Self::ShareList),
            "workspace.fs.read" => Some(Self::WorkspaceFsRead),
            "workspace.fs.write" => Some(Self::WorkspaceFsWrite),
            "workspace.fs.patch" => Some(Self::WorkspaceFsPatch),
            "git.status" => Some(Self::GitStatus),
            "git.diff" => Some(Self::GitDiff),
            "git.branch" => Some(Self::GitBranch),
            "git.commit" => Some(Self::GitCommit),
            "git.worktree" => Some(Self::GitWorktree),
            "git.push" => Some(Self::GitPush),
            "git.merge" => Some(Self::GitMerge),
            "sheep.create" => Some(Self::SheepCreate),
            "sheep.pause" => Some(Self::SheepPause),
            "sheep.resume" => Some(Self::SheepResume),
            "sheep.stop" => Some(Self::SheepStop),
            "sheep.rename" => Some(Self::SheepRename),
            "sheep.archive" => Some(Self::SheepArchive),
            "sheep.delete" => Some(Self::SheepDelete),
            "sheep.share" => Some(Self::SheepShare),
            "sheep.unshare" => Some(Self::SheepUnshare),
            "share.propose" => Some(Self::SharePropose),
            "task.assign" => Some(Self::TaskAssign),
            "sheep.tell" => Some(Self::SheepTell),
            "task.cancel" => Some(Self::TaskCancel),
            "team.create" => Some(Self::TeamCreate),
            "team.rename" => Some(Self::TeamRename),
            "team.add_member" => Some(Self::TeamAddMember),
            "team.remove_member" => Some(Self::TeamRemoveMember),
            "team.archive" => Some(Self::TeamArchive),
            "approval.request" => Some(Self::ApprovalRequest),
            "report.to_pastor" => Some(Self::ReportToPastor),
            "plan.propose" => Some(Self::PlanPropose),
            "plan.abort" => Some(Self::PlanAbort),
            "fence.propose_change" => Some(Self::FenceProposeChange),
            "config.propose_change" => Some(Self::ConfigProposeChange),
            "template.create_draft" => Some(Self::TemplateCreateDraft),
            "template.promote" => Some(Self::TemplatePromote),
            "routine.create" => Some(Self::RoutineCreate),
            "routine.pause" => Some(Self::RoutinePause),
            "routine.delete" => Some(Self::RoutineDelete),
            "channel.bind" => Some(Self::ChannelBind),
            "channel.unbind" => Some(Self::ChannelUnbind),
            "channel.set_routing" => Some(Self::ChannelSetRouting),
            "channel.create" => Some(Self::ChannelCreate),
            "channel.post" => Some(Self::ChannelPost),
            "channel.mute" => Some(Self::ChannelMute),
            "secret.bind_ref" => Some(Self::SecretBindRef),
            "budget.request_increase" => Some(Self::BudgetRequestIncrease),
            "grant.propose" => Some(Self::GrantPropose),
            "steward.watch" => Some(Self::StewardWatch),
            "workspace.transfer" => Some(Self::WorkspaceTransfer),
            "workspace.delete" => Some(Self::WorkspaceDelete),
            "break_glass" => Some(Self::BreakGlass),
            _ => None,
        }
    }

    /// Stable wire name of this verb.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::WorkspaceList => "workspace.list",
            Self::WorkspaceInspect => "workspace.inspect",
            Self::HerdList => "herd.list",
            Self::SheepInspect => "sheep.inspect",
            Self::SheepStatus => "sheep.status",
            Self::SheepTimeline => "sheep.timeline",
            Self::SheepLogs => "sheep.logs",
            Self::ArtifactFetch => "artifact.fetch",
            Self::ApprovalsList => "approvals.list",
            Self::AuditQuery => "audit.query",
            Self::BudgetReport => "budget.report",
            Self::ConfigGet => "config.get",
            Self::TemplateList => "template.list",
            Self::TemplateInspect => "template.inspect",
            Self::ChannelList => "channel.list",
            Self::RoutineList => "routine.list",
            Self::TeamList => "team.list",
            Self::TeamInspect => "team.inspect",
            Self::ShareList => "share.list",
            Self::WorkspaceFsRead => "workspace.fs.read",
            Self::WorkspaceFsWrite => "workspace.fs.write",
            Self::WorkspaceFsPatch => "workspace.fs.patch",
            Self::GitStatus => "git.status",
            Self::GitDiff => "git.diff",
            Self::GitBranch => "git.branch",
            Self::GitCommit => "git.commit",
            Self::GitWorktree => "git.worktree",
            Self::GitPush => "git.push",
            Self::GitMerge => "git.merge",
            Self::SheepCreate => "sheep.create",
            Self::SheepPause => "sheep.pause",
            Self::SheepResume => "sheep.resume",
            Self::SheepStop => "sheep.stop",
            Self::SheepRename => "sheep.rename",
            Self::SheepArchive => "sheep.archive",
            Self::SheepDelete => "sheep.delete",
            Self::SheepShare => "sheep.share",
            Self::SheepUnshare => "sheep.unshare",
            Self::SharePropose => "share.propose",
            Self::TaskAssign => "task.assign",
            Self::SheepTell => "sheep.tell",
            Self::TaskCancel => "task.cancel",
            Self::TeamCreate => "team.create",
            Self::TeamRename => "team.rename",
            Self::TeamAddMember => "team.add_member",
            Self::TeamRemoveMember => "team.remove_member",
            Self::TeamArchive => "team.archive",
            Self::ApprovalRequest => "approval.request",
            Self::ReportToPastor => "report.to_pastor",
            Self::PlanPropose => "plan.propose",
            Self::PlanAbort => "plan.abort",
            Self::FenceProposeChange => "fence.propose_change",
            Self::ConfigProposeChange => "config.propose_change",
            Self::TemplateCreateDraft => "template.create_draft",
            Self::TemplatePromote => "template.promote",
            Self::RoutineCreate => "routine.create",
            Self::RoutinePause => "routine.pause",
            Self::RoutineDelete => "routine.delete",
            Self::ChannelBind => "channel.bind",
            Self::ChannelUnbind => "channel.unbind",
            Self::ChannelSetRouting => "channel.set_routing",
            Self::ChannelCreate => "channel.create",
            Self::ChannelPost => "channel.post",
            Self::ChannelMute => "channel.mute",
            Self::SecretBindRef => "secret.bind_ref",
            Self::BudgetRequestIncrease => "budget.request_increase",
            Self::GrantPropose => "grant.propose",
            Self::StewardWatch => "steward.watch",
            Self::WorkspaceTransfer => "workspace.transfer",
            Self::WorkspaceDelete => "workspace.delete",
            Self::BreakGlass => "break_glass",
        }
    }

    /// Intent family name used to match [`IntentTicket::allowed_families`].
    pub const fn family(self) -> &'static str {
        match self {
            Self::WorkspaceList
            | Self::WorkspaceInspect
            | Self::WorkspaceFsRead
            | Self::WorkspaceFsWrite
            | Self::WorkspaceFsPatch
            | Self::WorkspaceTransfer
            | Self::WorkspaceDelete => "workspace.manage",
            Self::HerdList
            | Self::SheepInspect
            | Self::SheepStatus
            | Self::SheepTimeline
            | Self::SheepLogs
            | Self::SheepCreate
            | Self::SheepPause
            | Self::SheepResume
            | Self::SheepStop
            | Self::SheepRename
            | Self::SheepArchive
            | Self::SheepDelete
            | Self::TaskAssign
            | Self::SheepTell
            | Self::TaskCancel
            | Self::FenceProposeChange => "sheep.lifecycle",
            Self::SheepShare | Self::SheepUnshare | Self::SharePropose | Self::ShareList => {
                "share.manage"
            }
            Self::TeamList
            | Self::TeamInspect
            | Self::TeamCreate
            | Self::TeamRename
            | Self::TeamAddMember
            | Self::TeamRemoveMember
            | Self::TeamArchive => "team.manage",
            Self::ChannelList
            | Self::ChannelBind
            | Self::ChannelUnbind
            | Self::ChannelSetRouting
            | Self::ChannelCreate
            | Self::ChannelPost
            | Self::ChannelMute => "channel.manage",
            Self::RoutineList | Self::RoutineCreate | Self::RoutinePause | Self::RoutineDelete => {
                "routine.manage"
            }
            Self::TemplateList
            | Self::TemplateInspect
            | Self::TemplateCreateDraft
            | Self::TemplatePromote => "template.manage",
            Self::GitStatus
            | Self::GitDiff
            | Self::GitBranch
            | Self::GitCommit
            | Self::GitWorktree
            | Self::GitPush
            | Self::GitMerge => "git.manage",
            Self::ArtifactFetch => "artifact.read",
            Self::ApprovalsList | Self::ApprovalRequest => "approval.manage",
            Self::AuditQuery => "audit.read",
            Self::BudgetReport | Self::BudgetRequestIncrease => "budget.manage",
            Self::ConfigGet | Self::ConfigProposeChange => "config.manage",
            Self::SecretBindRef => "secret.manage",
            Self::GrantPropose => "grant.manage",
            Self::ReportToPastor | Self::PlanPropose | Self::PlanAbort | Self::StewardWatch => {
                "steward.meta"
            }
            Self::BreakGlass => "security.break_glass",
        }
    }

    /// Returns true if this verb is a read-only or non-mutating meta/reporting verb allowed in F0 shadow.
    pub const fn is_f0_shadow_allowed(self) -> bool {
        matches!(
            self,
            Self::WorkspaceList
                | Self::WorkspaceInspect
                | Self::HerdList
                | Self::SheepInspect
                | Self::SheepStatus
                | Self::SheepTimeline
                | Self::SheepLogs
                | Self::ArtifactFetch
                | Self::ApprovalsList
                | Self::AuditQuery
                | Self::BudgetReport
                | Self::ConfigGet
                | Self::TemplateList
                | Self::TemplateInspect
                | Self::ChannelList
                | Self::RoutineList
                | Self::TeamList
                | Self::TeamInspect
                | Self::ShareList
                | Self::WorkspaceFsRead
                | Self::GitStatus
                | Self::GitDiff
                | Self::ReportToPastor
                | Self::PlanPropose
                | Self::StewardWatch
        )
    }

    /// Minimum phase required to invoke this verb.
    pub const fn minimum_phase(self) -> CapatazPhase {
        if self.is_f0_shadow_allowed() {
            return CapatazPhase::F0;
        }
        match self {
            Self::SheepCreate
            | Self::SheepPause
            | Self::SheepResume
            | Self::SheepStop
            | Self::SheepRename
            | Self::TaskAssign
            | Self::SheepTell
            | Self::PlanAbort
            | Self::ApprovalRequest => CapatazPhase::F1,
            Self::WorkspaceFsWrite
            | Self::WorkspaceFsPatch
            | Self::GitBranch
            | Self::GitCommit
            | Self::GitWorktree
            | Self::GitPush
            | Self::SheepArchive
            | Self::TaskCancel
            | Self::TeamCreate
            | Self::TeamRename
            | Self::TeamAddMember
            | Self::TeamRemoveMember
            | Self::TeamArchive
            | Self::FenceProposeChange
            | Self::ConfigProposeChange
            | Self::TemplateCreateDraft
            | Self::RoutineCreate
            | Self::RoutinePause
            | Self::RoutineDelete
            | Self::ChannelBind
            | Self::ChannelUnbind
            | Self::ChannelSetRouting
            | Self::ChannelCreate
            | Self::ChannelPost
            | Self::ChannelMute
            | Self::SecretBindRef
            | Self::BudgetRequestIncrease
            | Self::SharePropose
            | Self::SheepUnshare => CapatazPhase::F2,
            Self::GitMerge
            | Self::SheepDelete
            | Self::SheepShare
            | Self::TemplatePromote
            | Self::GrantPropose
            | Self::WorkspaceTransfer
            | Self::WorkspaceDelete
            | Self::BreakGlass => CapatazPhase::F3,
            _ => CapatazPhase::F0,
        }
    }

    /// Returns true if this verb is an external/high-risk effect that can never be `A0`/`A1` (invariant `i9`).
    pub const fn is_mandatory_gate(self) -> bool {
        matches!(
            self,
            Self::GitPush
                | Self::GitMerge
                | Self::SheepDelete
                | Self::SheepArchive
                | Self::SheepShare
                | Self::TaskCancel
                | Self::TeamArchive
                | Self::ConfigProposeChange
                | Self::TemplatePromote
                | Self::SecretBindRef
                | Self::GrantPropose
                | Self::WorkspaceTransfer
                | Self::WorkspaceDelete
                | Self::BreakGlass
        )
    }
}

/// Checks whether a tool name is explicitly forbidden by construction (§5.2).
pub fn is_forbidden_tool_name(name: &str) -> bool {
    if name.starts_with("hc.") {
        return true;
    }
    matches!(
        name,
        "shell"
            | "exec"
            | "process.spawn"
            | "file.read"
            | "http.fetch"
            | "secret.read"
            | "secret.export"
            | "secret.copy"
            | "policy.write"
            | "audit.write"
            | "audit.delete"
            | "grant.apply"
            | "share.accept"
            | "share.widen"
            | "approval.grant"
            | "approval.deny"
            | "steward.spawn"
            | "steward.impersonate"
            | "workspace.mount"
            | "bot.sudo"
    )
}

/// Scope of a [`Capability`] inside a single workspace.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CapabilityScope {
    /// Allowed target resource IDs; empty means unrestricted within the workspace.
    pub resource_ids: BTreeSet<String>,
    /// Allowed pasture IDs; empty means unrestricted within the workspace.
    pub pasture_allowlist: BTreeSet<String>,
    /// Allowed path prefixes; empty means unrestricted within allowed pastures.
    pub path_prefixes: BTreeSet<String>,
}

impl CapabilityScope {
    /// Checks whether a target, pasture, and path fall inside this scope.
    pub fn matches_target(
        &self,
        target_id: Option<&str>,
        pasture: Option<&str>,
        path: Option<&str>,
    ) -> bool {
        if !self.resource_ids.is_empty() {
            let Some(tid) = target_id else {
                return false;
            };
            if !self.resource_ids.contains(tid) {
                return false;
            }
        }
        if !self.pasture_allowlist.is_empty() {
            let Some(p) = pasture else {
                return false;
            };
            if !self.pasture_allowlist.contains(p) {
                return false;
            }
        }
        if !self.path_prefixes.is_empty() {
            let Some(raw_path) = path else {
                return false;
            };
            if !self
                .path_prefixes
                .iter()
                .any(|prefix| raw_path.starts_with(prefix.as_str()))
            {
                return false;
            }
        }
        true
    }
}

/// Constraints attached to a [`Capability`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CapabilityConstraints {
    /// Maximum blast radius (targets per plan) allowed.
    pub blast_radius: Option<u32>,
    /// Maximum operations per hour allowed.
    pub max_ops_per_hour: Option<u32>,
    /// Optional TTL in seconds.
    pub ttl_seconds: Option<u64>,
    /// Maximum confirmation class this capability may reach.
    pub approval_class_max: ConfirmationClass,
    /// Whether the capability is strictly read-only.
    pub read_only: bool,
    /// Whether full (unredacted) transcript reads are permitted.
    pub allow_full_transcript: bool,
}

impl Default for CapabilityConstraints {
    fn default() -> Self {
        Self {
            blast_radius: Some(8),
            max_ops_per_hour: Some(30),
            ttl_seconds: None,
            approval_class_max: ConfirmationClass::A3,
            read_only: false,
            allow_full_transcript: false,
        }
    }
}

/// Delegation policy for a [`Capability`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DelegationPolicy {
    /// Whether this capability can be delegated to a child task.
    pub may_delegate: bool,
    /// Maximum delegation depth (invariant `i4` caps at 1).
    pub max_depth: u8,
    /// Child capabilities must be a strict subset of parent.
    pub attenuation_only: bool,
}

impl Default for DelegationPolicy {
    fn default() -> Self {
        Self {
            may_delegate: false,
            max_depth: 1,
            attenuation_only: true,
        }
    }
}

/// Concrete, workspace-bound capability materialized in a binding or share.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Capability {
    /// Typed tool verb.
    pub verb: ToolVerb,
    /// Resource kind governed by this verb.
    pub resource: ResourceKind,
    /// Exact workspace this capability is bound to (never a wildcard).
    pub workspace: WorkspaceId,
    /// Set only for guest bindings backed by a [`SheepShare`].
    pub share: Option<ShareId>,
    /// Resource, pasture, and path prefix scope.
    pub scope: CapabilityScope,
    /// Blast radius, TTL, and confirmation class ceiling.
    pub constraints: CapabilityConstraints,
    /// Delegation rules.
    pub delegation: DelegationPolicy,
}

impl Capability {
    /// Verifies invariant `i4`: `child` is strictly attenuated from `self`.
    pub fn verify_attenuation(&self, child: &Self) -> DomainResult<()> {
        if self.verb != child.verb
            || self.resource != child.resource
            || self.workspace != child.workspace
        {
            return Err(DomainError::invariant(
                "attenuated capability must preserve verb, resource, and workspace",
            ));
        }
        if child.delegation.max_depth > 1 || child.delegation.max_depth > self.delegation.max_depth
        {
            return Err(DomainError::invariant("delegation depth cannot exceed 1"));
        }
        if child.constraints.approval_class_max > self.constraints.approval_class_max {
            return Err(DomainError::invariant(
                "attenuated capability cannot widen approval_class_max",
            ));
        }
        if self.constraints.read_only && !child.constraints.read_only {
            return Err(DomainError::invariant(
                "attenuated capability cannot remove read_only constraint",
            ));
        }
        if !self.scope.resource_ids.is_empty()
            && !child
                .scope
                .resource_ids
                .iter()
                .all(|id| self.scope.resource_ids.contains(id))
        {
            return Err(DomainError::invariant(
                "attenuated capability cannot widen resource_ids",
            ));
        }
        if !self.scope.pasture_allowlist.is_empty()
            && !child
                .scope
                .pasture_allowlist
                .iter()
                .all(|p| self.scope.pasture_allowlist.contains(p))
        {
            return Err(DomainError::invariant(
                "attenuated capability cannot widen pasture_allowlist",
            ));
        }
        Ok(())
    }
}

/// How a [`StewardBinding`] was established for a workspace.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum BindingKind {
    /// Workspace owned by the same pastor as the capataz.
    Owner,
    /// Explicit guest share into another pastor's workspace.
    Guest,
    /// Opt-in auto-binding for new workspaces owned by the same pastor.
    Auto,
}

/// Per-workspace authorization binding for the Capataz.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StewardBinding {
    /// Stable binding identifier.
    pub binding_id: String,
    /// Bot identity of the capataz.
    pub bot_id: BotId,
    /// Target workspace bound by this row.
    pub workspace_id: WorkspaceId,
    /// Ownership/guest kind of this binding.
    pub kind: BindingKind,
    /// Versioned catalog name (e.g. `"steward-full@3"`).
    pub capability_set: String,
    /// Materialized per-verb capabilities (no wildcards).
    pub capabilities: Vec<Capability>,
    /// Pastor who granted this binding.
    pub granted_by: Principal,
    /// Pastor who approved this binding.
    pub approved_by: Principal,
    /// Monotonic grant version.
    pub version: u64,
    /// Creation timestamp.
    pub created_at: Timestamp,
    /// Optional expiration timestamp.
    pub expires_at: Option<Timestamp>,
    /// Optional revocation timestamp (immediate effect).
    pub revoked_at: Option<Timestamp>,
    /// Highest confirmation class this binding may reach.
    pub approval_class_max: ConfirmationClass,
}

impl StewardBinding {
    /// Returns true if the binding is neither revoked nor expired at `now`.
    pub fn is_active_at(&self, now: Timestamp) -> bool {
        if self.revoked_at.is_some() {
            return false;
        }
        match self.expires_at {
            Some(exp) => now < exp,
            None => true,
        }
    }

    /// Finds the materialized capability matching `verb` in this binding's workspace.
    pub fn capability_for(&self, verb: ToolVerb) -> Option<&Capability> {
        self.capabilities
            .iter()
            .find(|cap| cap.verb == verb && cap.workspace == self.workspace_id)
    }
}

/// Guest share granting a sheep limited capabilities in a target workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SheepShare {
    /// Stable share identifier.
    pub share_id: ShareId,
    /// Shared sheep identity (remains owned by `owner_workspace_id`).
    pub bot_id: BotId,
    /// Owner workspace of the sheep.
    pub owner_workspace_id: WorkspaceId,
    /// Target guest workspace.
    pub target_workspace_id: WorkspaceId,
    /// Materialized capabilities granted in `target_workspace_id`.
    pub capabilities: Vec<Capability>,
    /// Pastor who proposed/granted the share.
    pub granted_by: Principal,
    /// Target workspace owner who accepted the share (`a3`).
    pub approved_by: Principal,
    /// Creation timestamp.
    pub created_at: Timestamp,
    /// Optional expiration timestamp.
    pub expires_at: Option<Timestamp>,
    /// Optional revocation timestamp (immediate effect).
    pub revoked_at: Option<Timestamp>,
    /// Monotonic share version.
    pub version: u64,
    /// Whether transitive resharing is allowed (default `false`).
    pub may_reshare: bool,
}

impl SheepShare {
    /// Returns true if the share is active (not revoked and not expired) at `now`.
    pub fn is_active_at(&self, now: Timestamp) -> bool {
        if self.revoked_at.is_some() {
            return false;
        }
        match self.expires_at {
            Some(exp) => now < exp,
            None => true,
        }
    }

    /// Validates structural invariants of a share (`i16`, `i17`, human approval).
    pub fn validate(&self) -> DomainResult<()> {
        if self.owner_workspace_id == self.target_workspace_id {
            return Err(DomainError::invariant(
                "sheep share must target a different workspace",
            ));
        }
        if !self.approved_by.is_pastor() {
            return Err(DomainError::NotHumanApprover);
        }
        if self
            .capabilities
            .iter()
            .any(|cap| cap.workspace != self.target_workspace_id)
        {
            return Err(DomainError::invariant(
                "share capabilities must target the guest workspace",
            ));
        }
        Ok(())
    }

    /// Finds the capability matching `verb` in the target workspace.
    pub fn capability_for(&self, verb: ToolVerb) -> Option<&Capability> {
        self.capabilities
            .iter()
            .find(|cap| cap.verb == verb && cap.workspace == self.target_workspace_id)
    }
}

/// Intent ticket created by the coordinator from an authenticated pastor turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct IntentTicket {
    /// Stable intent identifier.
    pub intent_id: IntentId,
    /// Authenticated human principal that originated the turn.
    pub principal: Principal,
    /// Origin surface (e.g. `"tui.chat"`, `"cli"`).
    pub source: String,
    /// Creation timestamp.
    pub created_at: Timestamp,
    /// Expiration timestamp.
    pub expires_at: Timestamp,
    /// SHA-256 digest of the human prompt text.
    pub text_digest: ContentHash,
    /// Explicit workspaces covered by this intent.
    pub workspaces: BTreeSet<WorkspaceId>,
    /// Resolved target identifiers (`"<workspace_id>/<target_id>"`).
    pub resolved_targets: BTreeSet<String>,
    /// Allowed tool families.
    pub allowed_families: BTreeSet<String>,
    /// Explicit shares covered by this intent.
    pub shares: BTreeSet<ShareId>,
    /// Must always be `false`; untrusted content can never mint an intent.
    pub untrusted_origin: bool,
}

impl IntentTicket {
    /// Returns true if the intent is active at `now` and originated from an authenticated pastor.
    pub fn is_valid_at(&self, now: Timestamp) -> bool {
        !self.untrusted_origin && self.principal.is_pastor() && now < self.expires_at
    }

    /// Checks whether this intent covers the requested workspace, family, target, and share.
    pub fn covers(
        &self,
        workspace_id: &WorkspaceId,
        target_id: Option<&str>,
        family: &str,
        share_id: Option<&ShareId>,
    ) -> bool {
        if !self.workspaces.contains(workspace_id) {
            return false;
        }
        if !self.allowed_families.contains(family) {
            return false;
        }
        if let Some(sid) = share_id {
            if !self.shares.contains(sid) {
                return false;
            }
        }
        if !self.resolved_targets.is_empty() {
            let Some(tid) = target_id else {
                return false;
            };
            let qualified = format!("{workspace_id}/{tid}");
            if !self.resolved_targets.contains(&qualified) && !self.resolved_targets.contains(tid) {
                return false;
            }
        }
        true
    }
}

/// One typed step inside a [`FrozenPlan`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlanStep {
    /// 1-based step index.
    pub step_number: u32,
    /// Explicit workspace for this step.
    pub workspace_id: WorkspaceId,
    /// Optional share ID when executing in a guest workspace.
    pub share_id: Option<ShareId>,
    /// Catalog tool verb name.
    pub tool: String,
    /// Canonical JSON arguments.
    pub args: serde_json::Value,
    /// SHA-256 of canonical `args`.
    pub args_hash: ContentHash,
    /// Confirmation class of this step.
    pub class: ConfirmationClass,
    /// Optional human-readable reason.
    pub reason: Option<String>,
}

impl PlanStep {
    /// Builds a [`PlanStep`] and computes its canonical `args_hash`.
    pub fn new(
        step_number: u32,
        workspace_id: WorkspaceId,
        share_id: Option<ShareId>,
        tool: impl Into<String>,
        args: serde_json::Value,
        class: ConfirmationClass,
        reason: Option<String>,
    ) -> DomainResult<Self> {
        let args_hash = ContentHash::compute_json(&args)?;
        Ok(Self {
            step_number,
            workspace_id,
            share_id,
            tool: tool.into(),
            args,
            args_hash,
            class,
            reason,
        })
    }
}

/// Canonical payload used to compute [`FrozenPlan::canonical_hash`].
#[derive(Serialize)]
struct CanonicalPlanPayload<'a> {
    intent_id: &'a IntentId,
    steps: &'a [PlanStep],
    policy_version: PolicyVersion,
    grant_version: u64,
    share_versions: &'a BTreeMap<ShareId, u64>,
}

/// Immutable plan frozen by canonical SHA-256 hash (`i12`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FrozenPlan {
    /// Plan identifier.
    pub plan_id: PlanId,
    /// Parent intent identifier.
    pub intent_id: IntentId,
    /// Ordered typed steps.
    pub steps: Vec<PlanStep>,
    /// Canonical hash covering intent, steps, policy, grant, and share versions.
    pub canonical_hash: ContentHash,
    /// Policy version at plan freeze time.
    pub policy_version: PolicyVersion,
    /// Grant version at plan freeze time.
    pub grant_version: u64,
    /// Share versions frozen at plan time.
    pub share_versions: BTreeMap<ShareId, u64>,
    /// Expiration timestamp.
    pub expires_at: Timestamp,
    /// Explicit list of resources untouched by this plan.
    pub not_changed: Vec<String>,
    /// Configured blast radius limit (default 8).
    pub max_sheep_per_plan: u32,
    /// Configured workspace count limit (default 2).
    pub max_workspaces_per_plan: u32,
}

impl FrozenPlan {
    /// Default maximum sheep/steps per plan.
    pub const DEFAULT_MAX_SHEEP_PER_PLAN: u32 = 8;
    /// Default maximum workspaces per plan.
    pub const DEFAULT_MAX_WORKSPACES_PER_PLAN: u32 = 2;

    /// Constructs a [`FrozenPlan`] with a freshly computed canonical hash.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        plan_id: PlanId,
        intent_id: IntentId,
        steps: Vec<PlanStep>,
        policy_version: PolicyVersion,
        grant_version: u64,
        share_versions: BTreeMap<ShareId, u64>,
        expires_at: Timestamp,
        not_changed: Vec<String>,
    ) -> DomainResult<Self> {
        let canonical_hash = Self::compute_canonical_hash(
            &intent_id,
            &steps,
            policy_version,
            grant_version,
            &share_versions,
        )?;
        Ok(Self {
            plan_id,
            intent_id,
            steps,
            canonical_hash,
            policy_version,
            grant_version,
            share_versions,
            expires_at,
            not_changed,
            max_sheep_per_plan: Self::DEFAULT_MAX_SHEEP_PER_PLAN,
            max_workspaces_per_plan: Self::DEFAULT_MAX_WORKSPACES_PER_PLAN,
        })
    }

    /// Computes the canonical SHA-256 hash of the plan.
    pub fn compute_canonical_hash(
        intent_id: &IntentId,
        steps: &[PlanStep],
        policy_version: PolicyVersion,
        grant_version: u64,
        share_versions: &BTreeMap<ShareId, u64>,
    ) -> DomainResult<ContentHash> {
        ContentHash::compute_json(&CanonicalPlanPayload {
            intent_id,
            steps,
            policy_version,
            grant_version,
            share_versions,
        })
    }

    /// Returns the number of distinct workspaces touched by this plan.
    pub fn distinct_workspace_count(&self) -> u32 {
        let set: BTreeSet<&WorkspaceId> = self.steps.iter().map(|s| &s.workspace_id).collect();
        set.len() as u32
    }

    /// Verifies that the plan is not expired, has not been tampered with, and matches active versions.
    pub fn verify_integrity(
        &self,
        now: Timestamp,
        current_policy: PolicyVersion,
        current_grant: u64,
        current_shares: &BTreeMap<ShareId, u64>,
    ) -> DomainResult<()> {
        if now >= self.expires_at {
            return Err(DomainError::invariant("frozen plan expired"));
        }
        if self.policy_version != current_policy || self.grant_version != current_grant {
            return Err(DomainError::invariant(
                "policy or grant version changed since plan freeze",
            ));
        }
        for (share_id, frozen_ver) in &self.share_versions {
            if current_shares.get(share_id) != Some(frozen_ver) {
                return Err(DomainError::invariant(
                    "share version changed since plan freeze",
                ));
            }
        }
        let recomputed = Self::compute_canonical_hash(
            &self.intent_id,
            &self.steps,
            self.policy_version,
            self.grant_version,
            &self.share_versions,
        )?;
        if recomputed != self.canonical_hash {
            return Err(DomainError::invariant("frozen plan hash mismatch"));
        }
        Ok(())
    }

    /// Verifies that a step execution matches the frozen plan step (`i12`).
    pub fn verify_step_args(
        &self,
        step_number: u32,
        workspace_id: &WorkspaceId,
        tool: &str,
        args: &serde_json::Value,
    ) -> DomainResult<()> {
        let Some(step) = self.steps.iter().find(|s| s.step_number == step_number) else {
            return Err(DomainError::NotFound {
                entity: "plan_step",
                id: step_number.to_string(),
            });
        };
        if &step.workspace_id != workspace_id || step.tool != tool {
            return Err(DomainError::invariant(
                "step workspace or tool diverged from frozen plan",
            ));
        }
        let actual_hash = ContentHash::compute_json(args)?;
        if actual_hash != step.args_hash {
            return Err(DomainError::invariant(
                "step arguments diverged from frozen plan",
            ));
        }
        Ok(())
    }
}
