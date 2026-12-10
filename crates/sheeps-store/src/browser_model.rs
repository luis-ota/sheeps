//! Store DTOs for durable browser state (`browser_profile_auth`, `browser_grants`, `browser_audit_log`).

use serde::{Deserialize, Serialize};
use sheeps_core::ids::{BotId, RunId};
use ulid::Ulid;

use crate::model::TimestampMs;
use crate::validation::Sha256Hash;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrowserDataClass {
    Public,
    Internal,
    Confidential,
    Restricted,
}

impl BrowserDataClass {
    pub const fn word(self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::Internal => "internal",
            Self::Confidential => "confidential",
            Self::Restricted => "restricted",
        }
    }

    pub fn from_word(raw: &str) -> Option<Self> {
        match raw {
            "public" => Some(Self::Public),
            "internal" => Some(Self::Internal),
            "confidential" => Some(Self::Confidential),
            "restricted" => Some(Self::Restricted),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrowserApprovalClass {
    A0,
    A1,
    A2,
    A3,
}

impl BrowserApprovalClass {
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
pub enum BrowserAuditDecision {
    Pending,
    Allowed,
    Notified,
    Approved,
    NeedsApproval,
    Denied,
    Unknown,
}

impl BrowserAuditDecision {
    pub const fn word(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Allowed => "allowed",
            Self::Notified => "notified",
            Self::Approved => "approved",
            Self::NeedsApproval => "needs_approval",
            Self::Denied => "denied",
            Self::Unknown => "unknown",
        }
    }

    pub fn from_word(raw: &str) -> Option<Self> {
        match raw {
            "pending" => Some(Self::Pending),
            "allowed" => Some(Self::Allowed),
            "notified" => Some(Self::Notified),
            "approved" => Some(Self::Approved),
            "needs_approval" => Some(Self::NeedsApproval),
            "denied" => Some(Self::Denied),
            "unknown" => Some(Self::Unknown),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserProfileAuthRecord {
    pub profile_id: String,
    pub workspace_id: String,
    pub authenticated: bool,
    pub data_class: BrowserDataClass,
    pub auth_origin: Option<String>,
    pub marked_by: Option<String>,
    pub marked_at_ms: Option<TimestampMs>,
    pub expires_at_ms: Option<TimestampMs>,
    pub updated_at_ms: TimestampMs,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewBrowserGrant {
    pub grant_id: Ulid,
    pub workspace_id: String,
    pub bot_id: BotId,
    pub run_id: Option<RunId>,
    pub tools: Vec<String>,
    pub max_class: BrowserApprovalClass,
    pub origins: Vec<String>,
    pub profiles: Vec<String>,
    pub provider_clearance: BrowserDataClass,
    pub allow_new_origins: bool,
    pub upload_clearance: BrowserDataClass,
    pub upload_destinations: serde_json::Value,
    pub allow_authenticated_sessions: bool,
    pub version: u64,
    pub issued_by: String,
    pub issued_at_ms: TimestampMs,
    pub expires_at_ms: Option<TimestampMs>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BrowserGrantRecord {
    pub grant_id: Ulid,
    pub workspace_id: String,
    pub bot_id: BotId,
    pub run_id: Option<RunId>,
    pub tools: Vec<String>,
    pub max_class: BrowserApprovalClass,
    pub origins: Vec<String>,
    pub profiles: Vec<String>,
    pub provider_clearance: BrowserDataClass,
    pub allow_new_origins: bool,
    pub upload_clearance: BrowserDataClass,
    pub upload_destinations: serde_json::Value,
    pub allow_authenticated_sessions: bool,
    pub version: u64,
    pub issued_by: String,
    pub issued_at_ms: TimestampMs,
    pub expires_at_ms: Option<TimestampMs>,
    pub revoked_at_ms: Option<TimestampMs>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewBrowserAuditEntry {
    pub call_id: String,
    pub occurred_at_ms: TimestampMs,
    pub tool: String,
    pub approval_class: BrowserApprovalClass,
    pub decision: BrowserAuditDecision,
    pub bot_id: BotId,
    pub run_id: RunId,
    pub workspace_id: String,
    pub profile_id: Option<String>,
    pub tab_handle: Option<String>,
    pub origin_digest: Option<Sha256Hash>,
    pub page_digest: Option<Sha256Hash>,
    pub op_hash: Option<Sha256Hash>,
    pub action: Option<String>,
    pub error_code: Option<String>,
    pub bytes_out: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserAuditEntryRecord {
    pub seq: i64,
    pub call_id: String,
    pub occurred_at_ms: TimestampMs,
    pub tool: String,
    pub approval_class: BrowserApprovalClass,
    pub decision: BrowserAuditDecision,
    pub bot_id: BotId,
    pub run_id: RunId,
    pub workspace_id: String,
    pub profile_id: Option<String>,
    pub tab_handle: Option<String>,
    pub origin_digest: Option<Sha256Hash>,
    pub page_digest: Option<Sha256Hash>,
    pub op_hash: Option<Sha256Hash>,
    pub action: Option<String>,
    pub error_code: Option<String>,
    pub bytes_out: u64,
}
