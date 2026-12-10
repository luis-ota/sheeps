//! Store DTOs for Capataz F0–F3 topology, shares, intent tickets, and frozen plans.

use serde::{Deserialize, Serialize};

use crate::model::TimestampMs;
use crate::validation::Sha256Hash;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapatazPhase {
    F0,
    F1,
    F2,
    F3,
}

impl CapatazPhase {
    pub const fn word(self) -> &'static str {
        match self {
            Self::F0 => "f0",
            Self::F1 => "f1",
            Self::F2 => "f2",
            Self::F3 => "f3",
        }
    }

    pub fn from_word(raw: &str) -> Option<Self> {
        match raw {
            "f0" => Some(Self::F0),
            "f1" => Some(Self::F1),
            "f2" => Some(Self::F2),
            "f3" => Some(Self::F3),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapatazChannelKind {
    Direct,
    Group,
    Broadcast,
    System,
}

impl CapatazChannelKind {
    pub const fn word(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Group => "group",
            Self::Broadcast => "broadcast",
            Self::System => "system",
        }
    }

    pub fn from_word(raw: &str) -> Option<Self> {
        match raw {
            "direct" => Some(Self::Direct),
            "group" => Some(Self::Group),
            "broadcast" => Some(Self::Broadcast),
            "system" => Some(Self::System),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StewardBindingKind {
    Workspace,
    Pasture,
    Team,
    Channel,
    Sheep,
}

impl StewardBindingKind {
    pub const fn word(self) -> &'static str {
        match self {
            Self::Workspace => "workspace",
            Self::Pasture => "pasture",
            Self::Team => "team",
            Self::Channel => "channel",
            Self::Sheep => "sheep",
        }
    }

    pub fn from_word(raw: &str) -> Option<Self> {
        match raw {
            "workspace" => Some(Self::Workspace),
            "pasture" => Some(Self::Pasture),
            "team" => Some(Self::Team),
            "channel" => Some(Self::Channel),
            "sheep" => Some(Self::Sheep),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapatazApprovalClass {
    A0,
    A1,
    A2,
    A3,
}

impl CapatazApprovalClass {
    pub const fn word(self) -> &'static str {
        match self {
            Self::A0 => "a0",
            Self::A1 => "a1",
            Self::A2 => "a2",
            Self::A3 => "a3",
        }
    }

    pub fn from_word(raw: &str) -> Option<Self> {
        match raw {
            "a0" => Some(Self::A0),
            "a1" => Some(Self::A1),
            "a2" => Some(Self::A2),
            "a3" => Some(Self::A3),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SheepShareState {
    Pending,
    Active,
    Revoked,
    Expired,
}

impl SheepShareState {
    pub const fn word(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Active => "active",
            Self::Revoked => "revoked",
            Self::Expired => "expired",
        }
    }

    pub fn from_word(raw: &str) -> Option<Self> {
        match raw {
            "pending" => Some(Self::Pending),
            "active" => Some(Self::Active),
            "revoked" => Some(Self::Revoked),
            "expired" => Some(Self::Expired),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntentTicketState {
    Open,
    Planned,
    Approved,
    Denied,
    Executed,
    Cancelled,
    Expired,
}

impl IntentTicketState {
    pub const fn word(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Planned => "planned",
            Self::Approved => "approved",
            Self::Denied => "denied",
            Self::Executed => "executed",
            Self::Cancelled => "cancelled",
            Self::Expired => "expired",
        }
    }

    pub fn from_word(raw: &str) -> Option<Self> {
        match raw {
            "open" => Some(Self::Open),
            "planned" => Some(Self::Planned),
            "approved" => Some(Self::Approved),
            "denied" => Some(Self::Denied),
            "executed" => Some(Self::Executed),
            "cancelled" => Some(Self::Cancelled),
            "expired" => Some(Self::Expired),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FrozenPlanState {
    Frozen,
    Approved,
    Denied,
    Executed,
    Superseded,
}

impl FrozenPlanState {
    pub const fn word(self) -> &'static str {
        match self {
            Self::Frozen => "frozen",
            Self::Approved => "approved",
            Self::Denied => "denied",
            Self::Executed => "executed",
            Self::Superseded => "superseded",
        }
    }

    pub fn from_word(raw: &str) -> Option<Self> {
        match raw {
            "frozen" => Some(Self::Frozen),
            "approved" => Some(Self::Approved),
            "denied" => Some(Self::Denied),
            "executed" => Some(Self::Executed),
            "superseded" => Some(Self::Superseded),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceRecord {
    pub id: String,
    pub name: String,
    pub root_path: String,
    pub phase: CapatazPhase,
    pub metadata: serde_json::Value,
    pub created_at_ms: TimestampMs,
    pub updated_at_ms: TimestampMs,
    pub archived_at_ms: Option<TimestampMs>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PastureRecord {
    pub id: String,
    pub workspace_id: String,
    pub name: String,
    pub description: Option<String>,
    pub metadata: serde_json::Value,
    pub created_at_ms: TimestampMs,
    pub updated_at_ms: TimestampMs,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TeamRecord {
    pub id: String,
    pub workspace_id: String,
    pub pasture_id: Option<String>,
    pub name: String,
    pub lead_sheep_id: Option<String>,
    pub metadata: serde_json::Value,
    pub created_at_ms: TimestampMs,
    pub updated_at_ms: TimestampMs,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChannelRecord {
    pub id: String,
    pub workspace_id: String,
    pub team_id: Option<String>,
    pub name: String,
    pub kind: CapatazChannelKind,
    pub metadata: serde_json::Value,
    pub created_at_ms: TimestampMs,
    pub updated_at_ms: TimestampMs,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StewardBindingRecord {
    pub id: String,
    pub workspace_id: String,
    pub steward_id: String,
    pub kind: StewardBindingKind,
    pub target_id: String,
    pub capabilities: serde_json::Value,
    pub active: bool,
    pub created_at_ms: TimestampMs,
    pub updated_at_ms: TimestampMs,
    pub revoked_at_ms: Option<TimestampMs>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SheepShareRecord {
    pub id: String,
    pub source_workspace_id: String,
    pub target_workspace_id: String,
    pub sheep_id: String,
    pub granted_by: String,
    pub scope: serde_json::Value,
    pub approval_class: CapatazApprovalClass,
    pub state: SheepShareState,
    pub created_at_ms: TimestampMs,
    pub expires_at_ms: Option<TimestampMs>,
    pub revoked_at_ms: Option<TimestampMs>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IntentTicketRecord {
    pub id: String,
    pub workspace_id: String,
    pub requester: String,
    pub intent: String,
    pub confirmation_class: CapatazApprovalClass,
    pub state: IntentTicketState,
    pub payload: serde_json::Value,
    pub created_at_ms: TimestampMs,
    pub updated_at_ms: TimestampMs,
    pub expires_at_ms: Option<TimestampMs>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FrozenPlanRecord {
    pub id: String,
    pub ticket_id: String,
    pub workspace_id: String,
    pub plan_hash: Sha256Hash,
    pub steps: serde_json::Value,
    pub confirmation_class: CapatazApprovalClass,
    pub state: FrozenPlanState,
    pub approved_by: Option<String>,
    pub approved_at_ms: Option<TimestampMs>,
    pub created_at_ms: TimestampMs,
    pub updated_at_ms: TimestampMs,
}
