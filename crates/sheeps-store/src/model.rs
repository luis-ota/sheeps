//! Types at the store boundary.
//!
//! The full domain (aggregates, ports and typed facts) lives in
//! `sheeps-core`. This module uses its identities and states and keeps the
//! rest as adapter DTOs, without rusqlite: the `run_events` log has its own
//! vocabulary (see `EventKind`), and the mapping of the domain fact
//! (`sheeps_core::DomainEvent`) to this vocabulary belongs to the composition root.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use sheeps_core::ids::{BotId, RunId};
use sheeps_core::model::RunState;
use ulid::Ulid;

use crate::validation::Sha256Hash;

pub type TimestampMs = i64;

/// Fact vocabulary accepted by the `run_events` log (schema contract).
///
/// It is a deliberate subset of the domain types: the store persists the
/// audit trail and the outbox; the decision of which domain fact becomes
/// which log entry is not the store's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    /// State of a run changed.
    RunStateChanged,
    /// Approval requested from a human.
    ApprovalRequested,
    /// Free annotation in the run history.
    Note,
}

/// Log fact: identity, stable type and JSON payload.
///
/// Adapter DTO — it is not `sheeps_core::DomainEvent` (which requires bot_id,
/// correlation_id and typed payload). The log stores exactly what the schema
/// persists, for audit and replay.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredDomainEvent {
    pub event_id: Ulid,
    pub kind: EventKind,
    pub payload: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdempotencyKey {
    pub scope: String,
    pub key: String,
    pub request_hash: Sha256Hash,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BotRecord {
    pub bot_id: BotId,
    pub name: String,
    pub role: Option<String>,
    pub provider: Option<String>,
    pub workspace: Option<String>,
    pub policy_version: Option<String>,
    pub archived_at_ms: Option<TimestampMs>,
    pub created_at_ms: TimestampMs,
    pub updated_at_ms: TimestampMs,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewBot {
    pub bot_id: BotId,
    pub name: String,
    pub role: Option<String>,
    pub provider: Option<String>,
    pub workspace: Option<String>,
    pub policy_version: Option<String>,
    pub created_at_ms: TimestampMs,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BotVersionRecord {
    pub bot_id: BotId,
    pub version: u32,
    pub spec: serde_json::Value,
    pub spec_hash: Sha256Hash,
    pub policy_snapshot: serde_json::Value,
    pub policy_hash: Sha256Hash,
    pub created_at_ms: TimestampMs,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewBotVersion {
    pub bot_id: BotId,
    pub version: u32,
    pub spec: serde_json::Value,
    pub spec_hash: Sha256Hash,
    pub policy_snapshot: serde_json::Value,
    pub policy_hash: Sha256Hash,
    pub created_at_ms: TimestampMs,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunRecord {
    pub run_id: RunId,
    pub bot_id: BotId,
    pub bot_version: u32,
    pub thread_id: Option<Ulid>,
    pub task_id: Option<Ulid>,
    pub spec_hash: Sha256Hash,
    pub policy_version: String,
    pub acceptance: serde_json::Value,
    pub desired_state: RunState,
    pub observed_state: RunState,
    pub attempt_count: u32,
    pub idempotency_scope: Option<String>,
    pub idempotency_key: Option<String>,
    pub request_hash: Sha256Hash,
    pub created_at_ms: TimestampMs,
    pub updated_at_ms: TimestampMs,
    pub started_at_ms: Option<TimestampMs>,
    pub finished_at_ms: Option<TimestampMs>,
    pub exit_code: Option<i32>,
    pub error_code: Option<String>,
    pub error_message_redacted: Option<String>,
    pub outcome: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewRun {
    pub run_id: RunId,
    pub bot_id: BotId,
    pub bot_version: u32,
    pub thread_id: Option<Ulid>,
    pub task_id: Option<Ulid>,
    pub spec_hash: Sha256Hash,
    pub policy_version: String,
    pub acceptance: serde_json::Value,
    pub desired_state: RunState,
    pub observed_state: RunState,
    pub request_hash: Sha256Hash,
    pub idempotency: Option<IdempotencyKey>,
    pub created_at_ms: TimestampMs,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TransitionRunCommand {
    pub run_id: RunId,
    pub expected_observed_state: Option<RunState>,
    pub desired_state: RunState,
    pub observed_state: RunState,
    pub occurred_at_ms: TimestampMs,
    pub started_at_ms: Option<TimestampMs>,
    pub finished_at_ms: Option<TimestampMs>,
    pub exit_code: Option<i32>,
    pub error_code: Option<String>,
    pub error_message_redacted: Option<String>,
    pub outcome: Option<serde_json::Value>,
    pub event: EventInput,
    pub outbox: Option<OutboxDraft>,
    pub idempotency: Option<IdempotencyKey>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunFilter {
    pub bot_id: Option<BotId>,
    pub desired_state: Option<RunState>,
    pub before_created_at_ms: Option<TimestampMs>,
    pub before_run_id: Option<RunId>,
    pub limit: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunAttemptRecord {
    pub attempt_id: Ulid,
    pub run_id: RunId,
    pub attempt_no: u32,
    pub desired_state: RunState,
    pub observed_state: RunState,
    pub started_at_ms: TimestampMs,
    pub finished_at_ms: Option<TimestampMs>,
    pub exit_code: Option<i32>,
    pub error_code: Option<String>,
    pub error_message_redacted: Option<String>,
    pub created_at_ms: TimestampMs,
    pub updated_at_ms: TimestampMs,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StartAttemptCommand {
    pub attempt_id: Ulid,
    pub run_id: RunId,
    pub attempt_no: u32,
    pub desired_state: RunState,
    pub observed_state: RunState,
    pub started_at_ms: TimestampMs,
    pub event: EventInput,
    pub outbox: Option<OutboxDraft>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FinishAttemptCommand {
    pub attempt_id: Ulid,
    pub observed_state: RunState,
    pub finished_at_ms: TimestampMs,
    pub exit_code: Option<i32>,
    pub error_code: Option<String>,
    pub error_message_redacted: Option<String>,
    pub event: EventInput,
    pub outbox: Option<OutboxDraft>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TerminalBindingRecord {
    pub binding_id: Ulid,
    pub attempt_id: Ulid,
    pub core_id: String,
    pub core_instance_id: String,
    pub machine_id: String,
    pub terminal_id: String,
    pub labels: serde_json::Value,
    pub observed_status: String,
    pub bound_at_ms: TimestampMs,
    pub released_at_ms: Option<TimestampMs>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BindTerminalCommand {
    pub binding_id: Ulid,
    pub attempt_id: Ulid,
    pub core_id: String,
    pub core_instance_id: String,
    pub machine_id: String,
    pub terminal_id: String,
    pub labels: serde_json::Value,
    pub observed_status: String,
    pub bound_at_ms: TimestampMs,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EventInput {
    pub event_id: Ulid,
    pub kind: EventKind,
    pub payload: serde_json::Value,
    pub run_id: Option<RunId>,
    pub attempt_id: Option<Ulid>,
    pub occurred_at_ms: TimestampMs,
    pub actor: Option<String>,
    pub correlation_id: Option<String>,
    pub source: Option<String>,
    pub source_event_id: Option<String>,
    pub core_instance_id: Option<String>,
    pub core_seq: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredEvent {
    pub seq: i64,
    pub event: StoredDomainEvent,
    pub run_id: Option<RunId>,
    pub attempt_id: Option<Ulid>,
    pub occurred_at_ms: TimestampMs,
    pub actor: Option<String>,
    pub correlation_id: Option<String>,
    pub source: Option<String>,
    pub source_event_id: Option<String>,
    pub core_instance_id: Option<String>,
    pub core_seq: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimelinePage {
    pub after_seq: Option<i64>,
    pub limit: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecordEventCommand {
    pub event: EventInput,
    pub outbox: Option<OutboxDraft>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecordEventOutcome {
    pub seq: i64,
    pub inserted: bool,
    pub outbox_id: Option<Ulid>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuditEventInput {
    pub event_id: Ulid,
    pub actor: String,
    pub action: String,
    pub resource_type: String,
    pub resource_id: String,
    pub decision: AuditDecision,
    pub policy_version: Option<String>,
    pub payload: serde_json::Value,
    pub correlation_id: Option<String>,
    pub occurred_at_ms: TimestampMs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditDecision {
    Allowed,
    Denied,
    Observed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuditEventRecord {
    pub seq: i64,
    pub event_id: Ulid,
    pub actor: String,
    pub action: String,
    pub resource_type: String,
    pub resource_id: String,
    pub decision: AuditDecision,
    pub policy_version: Option<String>,
    pub payload: serde_json::Value,
    pub correlation_id: Option<String>,
    pub occurred_at_ms: TimestampMs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalState {
    Pending,
    Approved,
    Denied,
    Consumed,
    Expired,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewApproval {
    pub approval_id: Ulid,
    pub run_id: RunId,
    pub action: String,
    pub payload: serde_json::Value,
    pub policy_version: String,
    pub requested_by: String,
    pub requested_at_ms: TimestampMs,
    pub expires_at_ms: Option<TimestampMs>,
    pub event: EventInput,
    pub outbox: Option<OutboxDraft>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApprovalRecord {
    pub approval_id: Ulid,
    pub run_id: RunId,
    pub action: String,
    pub payload: serde_json::Value,
    pub policy_version: String,
    pub requested_by: String,
    pub state: ApprovalState,
    pub requested_at_ms: TimestampMs,
    pub expires_at_ms: Option<TimestampMs>,
    pub decided_by: Option<String>,
    pub decision_reason: Option<String>,
    pub decided_at_ms: Option<TimestampMs>,
    pub consumed_at_ms: Option<TimestampMs>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecideApprovalCommand {
    pub approval_id: Ulid,
    pub expected_state: ApprovalState,
    pub approved: bool,
    pub decided_by: String,
    pub decision_reason: Option<String>,
    pub decided_at_ms: TimestampMs,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewArtifact {
    pub artifact_id: Ulid,
    pub run_id: RunId,
    pub attempt_id: Option<Ulid>,
    pub kind: String,
    pub relative_path: String,
    pub sha256: Sha256Hash,
    pub size_bytes: u64,
    pub media_type: Option<String>,
    pub created_at_ms: TimestampMs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactVerificationState {
    Pending,
    Verified,
    Rejected,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArtifactRecord {
    pub artifact_id: Ulid,
    pub run_id: RunId,
    pub attempt_id: Option<Ulid>,
    pub kind: String,
    pub relative_path: String,
    pub sha256: Sha256Hash,
    pub size_bytes: u64,
    pub media_type: Option<String>,
    pub verification_state: ArtifactVerificationState,
    pub created_at_ms: TimestampMs,
    pub verified_at_ms: Option<TimestampMs>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewLease {
    pub lease_id: Ulid,
    pub resource_type: String,
    pub resource_key: String,
    pub owner: String,
    pub fencing_token: u64,
    pub acquired_at_ms: TimestampMs,
    pub expires_at_ms: TimestampMs,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LeaseRecord {
    pub lease_id: Ulid,
    pub resource_type: String,
    pub resource_key: String,
    pub owner: String,
    pub fencing_token: u64,
    pub acquired_at_ms: TimestampMs,
    pub expires_at_ms: TimestampMs,
    pub released_at_ms: Option<TimestampMs>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReleaseLease {
    pub lease_id: Ulid,
    pub owner: String,
    pub released_at_ms: TimestampMs,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewSchedule {
    pub schedule_id: Ulid,
    pub bot_id: BotId,
    pub name: String,
    pub cron: String,
    pub timezone: String,
    pub payload: serde_json::Value,
    pub state: ScheduleState,
    pub next_fire_at_ms: Option<TimestampMs>,
    pub missed_policy: MissedPolicy,
    pub created_at_ms: TimestampMs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleState {
    Enabled,
    Paused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MissedPolicy {
    Skip,
    FireOnce,
    Backfill,
}

impl From<sheeps_core::model::schedule::MissedPolicy> for MissedPolicy {
    fn from(value: sheeps_core::model::schedule::MissedPolicy) -> Self {
        match value {
            sheeps_core::model::schedule::MissedPolicy::Skip => Self::Skip,
            sheeps_core::model::schedule::MissedPolicy::FireOnce => Self::FireOnce,
            sheeps_core::model::schedule::MissedPolicy::Backfill => Self::Backfill,
        }
    }
}

impl From<MissedPolicy> for sheeps_core::model::schedule::MissedPolicy {
    fn from(value: MissedPolicy) -> Self {
        match value {
            MissedPolicy::Skip => Self::Skip,
            MissedPolicy::FireOnce => Self::FireOnce,
            MissedPolicy::Backfill => Self::Backfill,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScheduleRecord {
    pub schedule_id: Ulid,
    pub bot_id: BotId,
    pub name: String,
    pub cron: String,
    pub timezone: String,
    pub payload: serde_json::Value,
    pub state: ScheduleState,
    pub next_fire_at_ms: Option<TimestampMs>,
    pub last_fire_at_ms: Option<TimestampMs>,
    pub missed_policy: MissedPolicy,
    pub created_at_ms: TimestampMs,
    pub updated_at_ms: TimestampMs,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SetScheduleState {
    pub schedule_id: Ulid,
    pub expected_state: ScheduleState,
    pub state: ScheduleState,
    pub updated_at_ms: TimestampMs,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MarkScheduleFired {
    pub schedule_id: Ulid,
    pub expected_next_fire_at_ms: TimestampMs,
    pub fired_at_ms: TimestampMs,
    pub next_fire_at_ms: Option<TimestampMs>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SetSetting {
    pub key: String,
    pub value: serde_json::Value,
    pub updated_at_ms: TimestampMs,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SettingRecord {
    pub key: String,
    pub value: serde_json::Value,
    pub updated_at_ms: TimestampMs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutboxState {
    Pending,
    Inflight,
    Unknown,
    Delivered,
    Dead,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutboxDraft {
    pub outbox_id: Ulid,
    pub aggregate_type: String,
    pub aggregate_id: String,
    pub kind: String,
    pub event_version: u32,
    pub consumer: String,
    pub payload: serde_json::Value,
    pub idempotency_key: String,
    pub available_at_ms: TimestampMs,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewOutbox {
    pub draft: OutboxDraft,
    pub aggregate_seq: i64,
    pub created_at_ms: TimestampMs,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutboxItem {
    pub outbox_id: Ulid,
    pub aggregate_type: String,
    pub aggregate_id: String,
    pub aggregate_seq: i64,
    pub kind: String,
    pub event_version: u32,
    pub consumer: String,
    pub payload: serde_json::Value,
    pub payload_hash: Sha256Hash,
    pub idempotency_key: String,
    pub state: OutboxState,
    pub attempts: u32,
    pub available_at_ms: TimestampMs,
    pub lease_owner: Option<String>,
    pub lease_until_ms: Option<TimestampMs>,
    pub last_error_code: Option<String>,
    pub last_error_message: Option<String>,
    pub created_at_ms: TimestampMs,
    pub updated_at_ms: TimestampMs,
    pub delivered_at_ms: Option<TimestampMs>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClaimOutbox {
    pub consumer: String,
    pub owner: String,
    pub now_ms: TimestampMs,
    pub lease_until_ms: TimestampMs,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EffectReceipt {
    pub consumer: String,
    pub key: String,
    pub request_hash: Sha256Hash,
    pub response: serde_json::Value,
    pub completed_at_ms: TimestampMs,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetryPolicy {
    pub base_delay_ms: i64,
    pub max_delay_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetryOutbox {
    pub outbox_id: Ulid,
    pub now_ms: TimestampMs,
    pub permanent: bool,
    pub error_code: Option<String>,
    pub error_message_redacted: Option<String>,
    pub policy: RetryPolicy,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MarkOutboxUnknown {
    pub outbox_id: Ulid,
    pub now_ms: TimestampMs,
    pub reason_code: String,
    pub reason_redacted: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CreateRunCommand {
    pub run: NewRun,
    pub event: EventInput,
    pub outbox: Option<OutboxDraft>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpenReport {
    pub recovered_leases: usize,
    pub expired_inflight_outbox: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RestoreInfo {
    pub active_path: PathBuf,
    pub rollback_path: Option<PathBuf>,
    pub quarantined_outbox: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewPluginInstall {
    pub name: String,
    pub version: String,
    pub protocol_version: u32,
    pub digest: Sha256Hash,
    pub executable_path: String,
    pub enabled: bool,
    pub created_at_ms: TimestampMs,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginInstallRecord {
    pub name: String,
    pub version: String,
    pub protocol_version: u32,
    pub digest: Sha256Hash,
    pub executable_path: String,
    pub enabled: bool,
    pub created_at_ms: TimestampMs,
    pub updated_at_ms: TimestampMs,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewSecretRef {
    pub reference: sheeps_core::secret::SecretRef,
    pub scope: String,
    pub provider: String,
    pub keyring_key: String,
    pub created_at_ms: TimestampMs,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretRefRecord {
    pub reference: sheeps_core::secret::SecretRef,
    pub scope: String,
    pub provider: String,
    pub keyring_key: String,
    pub created_at_ms: TimestampMs,
    pub updated_at_ms: TimestampMs,
}
