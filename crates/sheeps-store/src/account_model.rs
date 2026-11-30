//! Nonsecret account-routing DTOs at the store boundary.

use serde::{Deserialize, Serialize};
use sheeps_core::accounts::{
    AccountState, AccountTransition, ContinuityMode, DistinctSubjectStatus, EngineBinding,
    LeaseReconciliationAction, LeaseStatus, QuotaWindow, ReconciliationState, RouteRequest,
    WaitReason, WaitState,
};

use crate::TimestampMs;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewAccount {
    pub account_id: String,
    pub engine: String,
    pub provider: String,
    pub label: String,
    pub priority: i32,
    pub workspace_scopes: Vec<String>,
    pub quota_scopes: Vec<String>,
    pub credential_ref: String,
    pub engine_home: String,
    pub endpoint_scope: String,
    pub created_at_ms: TimestampMs,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccountRecord {
    pub account_id: String,
    pub pool_id: String,
    pub engine: String,
    pub provider: String,
    pub label: String,
    pub state: AccountState,
    pub priority: i32,
    pub max_concurrency: u32,
    pub generation: u64,
    pub distinct_subject_status: DistinctSubjectStatus,
    pub subject_hmac: Option<String>,
    pub workspace_scopes: Vec<String>,
    pub quota_scopes: Vec<String>,
    pub binding: Option<EngineBinding>,
    pub quota_windows: Vec<QuotaWindow>,
    pub active_leases: u32,
    pub reserved_tokens: u64,
    pub created_at_ms: TimestampMs,
    pub updated_at_ms: TimestampMs,
    pub removed_at_ms: Option<TimestampMs>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountPoolRecord {
    pub pool_id: String,
    pub engine: String,
    pub provider: String,
    pub policy_version: String,
    pub selection_cycle: u64,
    pub generation: u64,
    pub created_at_ms: TimestampMs,
    pub updated_at_ms: TimestampMs,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PoolWaitStateRecord {
    pub pool_id: String,
    pub eligibility_class: String,
    pub generation: u64,
    pub next_check_at_ms: Option<TimestampMs>,
    pub updated_at_ms: TimestampMs,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PoolInspection {
    pub pool: AccountPoolRecord,
    pub accounts: Vec<AccountRecord>,
    pub wait_state: Option<PoolWaitStateRecord>,
    pub waiting_tickets: Vec<WaitTicketRecord>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EnrollmentResult {
    pub account_id: String,
    pub expected_generation: u64,
    pub pool_id: String,
    pub engine_home: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompleteEnrollment {
    pub account_id: String,
    pub expected_generation: u64,
    pub expected_credential_generation: u64,
    pub expected_subject_hmac: Option<String>,
    pub runtime_generation: String,
    pub cli_version: String,
    pub protocol_version: String,
    pub credential_generation: u64,
    pub subject_hmac: Option<String>,
    pub distinct_subject_status: DistinctSubjectStatus,
    pub models: Vec<String>,
    pub continuity_mode: ContinuityMode,
    pub authenticated: bool,
    pub updated_at_ms: TimestampMs,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetAccountState {
    pub account_id: String,
    pub expected_generation: u64,
    pub transition: AccountTransition,
    pub actor: String,
    pub updated_at_ms: TimestampMs,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewQuotaWindow {
    pub window_key: String,
    pub scope_key: String,
    pub limit_id: String,
    pub dimension: String,
    pub model_family: Option<String>,
    pub used_percent: Option<f64>,
    pub reset_at_ms: Option<i64>,
    pub not_before_ms: Option<i64>,
    pub blocking: bool,
    pub blocking_known: bool,
    pub source: String,
    pub confidence: String,
    pub observed_at_ms: i64,
    pub expires_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecordQuotaObservation {
    pub account_id: String,
    pub expected_generation: u64,
    pub expected_credential_generation: u64,
    pub runtime_generation: String,
    pub authenticated: bool,
    pub evidence_hash: String,
    pub issue_codes: Vec<String>,
    pub windows: Vec<NewQuotaWindow>,
    pub snapshot_complete: bool,
    pub observed_at_ms: TimestampMs,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdmitRoute {
    pub request: RouteRequest,
    pub owner: String,
    pub reserved_tokens: u64,
    pub reserved_spend_micros: u64,
    pub lease_ttl_ms: i64,
    pub now_ms: TimestampMs,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum AdmitOutcome {
    Selected {
        route_id: String,
        account_id: String,
        lease_id: String,
        fencing_token: u64,
        selection_cycle: u64,
    },
    Waiting {
        ticket_id: String,
        reason: WaitReason,
        candidate_accounts: Vec<String>,
        wake_at_ms: Option<TimestampMs>,
        generation: u64,
        probe_count: u32,
        ticket_state: WaitState,
    },
    Blocked {
        reason: WaitReason,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WaitTicketRecord {
    pub ticket_id: String,
    pub run_id: String,
    pub step_id: String,
    pub pool_id: String,
    pub reason: WaitReason,
    pub state: WaitState,
    pub candidate_accounts: Vec<String>,
    pub request: RouteRequest,
    pub owner: String,
    pub reserved_tokens: u64,
    pub reserved_spend_micros: u64,
    pub lease_ttl_ms: i64,
    pub wake_at_ms: Option<TimestampMs>,
    pub queue_priority: i32,
    pub queued_at_ms: TimestampMs,
    pub updated_at_ms: TimestampMs,
    pub generation: u64,
    pub probe_count: u32,
    pub admitted_route_id: Option<String>,
    pub auto_continue_once: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeWaitState {
    pub ticket_id: String,
    pub expected_generation: u64,
    pub state: WaitState,
    pub actor: String,
    pub now_ms: TimestampMs,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetWaitAutoContinue {
    pub ticket_id: String,
    pub expected_generation: u64,
    pub auto_continue_once: bool,
    pub actor: String,
    pub now_ms: TimestampMs,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseAccountLease {
    pub lease_id: String,
    pub owner: String,
    pub expected_fencing_token: u64,
    pub released_at_ms: TimestampMs,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccountLeaseRecord {
    pub lease_id: String,
    pub account_id: String,
    pub run_id: String,
    pub attempt_id: Option<String>,
    pub owner: String,
    pub fencing_token: u64,
    pub reserved_concurrency: u32,
    pub reserved_tokens: u64,
    pub reserved_spend_micros: u64,
    pub acquired_at_ms: TimestampMs,
    pub expires_at_ms: TimestampMs,
    pub heartbeat_at_ms: TimestampMs,
    pub released_at_ms: Option<TimestampMs>,
    pub status: LeaseStatus,
    pub reconciliation_state: ReconciliationState,
    pub reconciled_at_ms: Option<TimestampMs>,
    pub reconciliation_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeartbeatAccountLease {
    pub lease_id: String,
    pub owner: String,
    pub expected_fencing_token: u64,
    pub lease_ttl_ms: i64,
    pub now_ms: TimestampMs,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReconcileAccountLease {
    pub lease_id: String,
    pub owner: String,
    pub expected_fencing_token: u64,
    pub action: LeaseReconciliationAction,
    pub reason: String,
    pub now_ms: TimestampMs,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RescheduleWaitAfterProbeFailure {
    pub ticket_id: String,
    pub expected_generation: u64,
    pub error_code: String,
    pub now_ms: TimestampMs,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClaimTicketProbes {
    pub ticket_id: String,
    pub expected_generation: u64,
    pub owner: String,
    pub now_ms: TimestampMs,
    pub lease_ttl_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProbeClaim {
    pub account_id: String,
    pub scope_key: String,
    pub owner: String,
    pub generation: u64,
    pub acquired_at_ms: TimestampMs,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutingEventRecord {
    pub seq: i64,
    pub routing_event_id: String,
    pub account_id: Option<String>,
    pub pool_id: Option<String>,
    pub run_id: Option<String>,
    pub ticket_id: Option<String>,
    pub kind: String,
    pub payload: serde_json::Value,
    pub occurred_at_ms: TimestampMs,
}
