//! `StorePort` adapter over the canonical single-writer store.
//!
//! The composition root uses this adapter to run `sheeps_core::DomainService`
//! on the same connection as the HTTP edge. Core aggregates are kept as typed
//! JSON in the canonical `settings` table, while the relational domain tables
//! (`runs`, `run_attempts`, `approvals`, `run_events`, `outbox` and
//! `audit_events`) receive their canonical projections in the same
//! `BEGIN IMMEDIATE` transaction. No second database and no second writer is
//! opened by the server.

use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde_json::json;
use sha2::{Digest, Sha256};
use sheeps_core::error::{DomainError, DomainResult};
use sheeps_core::events::{DomainEvent, EventKind};
use sheeps_core::ids::{ApprovalId, AttemptId, BotId, MemoryId, RunId, ScheduleId};
use sheeps_core::model::{Approval, Artifact, Attempt, Bot, IdempotencyKey, Memory, Run, Schedule};
use sheeps_core::ports::store::{StorePort, StoreTx};

const IDEMPOTENCY_SCOPE: &str = "automation";

/// Borrowed adapter from the coordinator's writer connection to the
/// transactional port.
///
/// It is not `Clone`: the coordinator owns the canonical store and lends its
/// single connection to one operation at a time, through the edge adapter.
pub struct DomainStore<'a> {
    connection: &'a mut Connection,
}

impl<'a> DomainStore<'a> {
    /// Wraps the canonical writer connection for domain-service operations.
    pub const fn new(connection: &'a mut Connection) -> Self {
        Self { connection }
    }
}

impl StorePort for DomainStore<'_> {
    fn transaction(&mut self) -> DomainResult<Box<dyn StoreTx + '_>> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| store_failure("begin"))?;
        Ok(Box::new(DomainTx { transaction }))
    }
}

struct DomainTx<'a> {
    transaction: Transaction<'a>,
}

fn store_failure(operation: &'static str) -> DomainError {
    DomainError::StoreFailure {
        operation,
        retryable: true,
    }
}

fn storage_error(operation: &'static str) -> DomainError {
    DomainError::StoreFailure {
        operation,
        retryable: false,
    }
}

fn hex_digest(value: &str) -> String {
    let digest = Sha256::digest(value.as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn json<T: serde::Serialize>(operation: &'static str, value: &T) -> DomainResult<String> {
    serde_json::to_string(value).map_err(|_| storage_error(operation))
}

fn load_json<T: serde::de::DeserializeOwned>(
    connection: &Connection,
    key: &str,
) -> DomainResult<Option<T>> {
    let raw: Option<String> = connection
        .query_row(
            "SELECT value_json FROM settings WHERE key = ?1",
            [key],
            |row| row.get(0),
        )
        .optional()
        .map_err(|_| store_failure("load"))?;
    raw.map(|raw| serde_json::from_str(&raw).map_err(|_| storage_error("decode")))
        .transpose()
}

fn save_json<T: serde::Serialize>(
    connection: &Connection,
    key: &str,
    value: &T,
    now_ms: i64,
) -> DomainResult<()> {
    let raw = json("encode", value)?;
    connection
        .execute(
            "INSERT INTO settings(key, value_json, updated_at_ms) VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json,
                 updated_at_ms = excluded.updated_at_ms",
            rusqlite::params![key, raw, now_ms],
        )
        .map_err(|_| store_failure("save"))?;
    Ok(())
}

fn run_key(id: RunId) -> String {
    format!("automation.domain.run.{id}")
}

fn bot_key(id: BotId) -> String {
    format!("automation.domain.bot.{id}")
}

fn attempt_key(id: AttemptId) -> String {
    format!("automation.domain.attempt.{id}")
}

fn approval_key(id: ApprovalId) -> String {
    format!("automation.domain.approval.{id}")
}

fn artifact_key(id: sheeps_core::ids::ArtifactId) -> String {
    format!("automation.domain.artifact.{id}")
}

fn memory_key(id: MemoryId) -> String {
    format!("automation.domain.memory.{id}")
}

fn schedule_key(id: ScheduleId) -> String {
    format!("automation.domain.schedule.{id}")
}

fn run_state_text(state: sheeps_core::model::RunState) -> &'static str {
    use sheeps_core::model::RunState as S;
    match state {
        S::Queued => "queued",
        S::Provisioning => "provisioning",
        S::Starting => "starting",
        S::Running => "running",
        S::WaitingApproval => "waiting_approval",
        S::BlockedHuman => "blocked_human",
        S::NeedsReview => "needs_review",
        S::Succeeded => "succeeded",
        S::Failed => "failed",
        S::Cancelled => "cancelled",
        S::Unknown => "unknown",
    }
}

fn attempt_state_text(state: sheeps_core::model::AttemptState) -> &'static str {
    use sheeps_core::model::AttemptState as S;
    match state {
        S::Starting => "starting",
        S::Running => "running",
        S::Finished => "succeeded",
        S::Unknown => "unknown",
    }
}

fn approval_state_text(status: sheeps_core::model::ApprovalStatus) -> &'static str {
    use sheeps_core::model::ApprovalStatus as S;
    match status {
        S::Pending => "pending",
        S::ApprovedOnce | S::ApprovedRun => "approved",
        S::Denied => "denied",
        S::Expired => "expired",
        S::Superseded => "consumed",
    }
}

fn event_kind_text(kind: EventKind) -> &'static str {
    match kind {
        EventKind::ApprovalRequested
        | EventKind::ApprovalDecided
        | EventKind::ApprovalConsumed
        | EventKind::ApprovalExpired
        | EventKind::ApprovalSuperseded => "approval_requested",
        EventKind::BotCreated | EventKind::BotUpdated | EventKind::BotArchived => "note",
        _ => "run_state_changed",
    }
}

fn aggregate(event: &DomainEvent) -> (&'static str, String) {
    match event.run_id {
        Some(run_id) => ("run", run_id.to_string()),
        None => ("bot", event.bot_id.to_string()),
    }
}

impl DomainTx<'_> {
    fn connection(&self) -> &Connection {
        &self.transaction
    }

    fn save_run_projection(&self, run: &Run) -> DomainResult<()> {
        let now = crate::connection::now_ms();
        let bot_version: i64 = self
            .connection()
            .query_row(
                "SELECT COALESCE(MAX(version), 1) FROM bot_versions WHERE bot_id = ?1",
                [run.bot_id.to_string()],
                |row| row.get(0),
            )
            .map_err(|_| store_failure("load bot version"))?;
        let acceptance = json("encode acceptance", &run.acceptance_criteria)?;
        let state = run_state_text(run.state);
        let outcome = json("encode run", &json!({"domain_run": run}))?;
        self.connection()
            .execute(
                "INSERT INTO runs(run_id, bot_id, bot_version, spec_hash, policy_version,
                     acceptance_json, desired_state, observed_state, idempotency_scope,
                     idempotency_key, request_hash, created_at_ms, updated_at_ms,
                     started_at_ms, finished_at_ms, outcome_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, ?8, ?9, ?4, ?10, ?11, ?12, ?13, ?14)
                 ON CONFLICT(run_id) DO UPDATE SET
                     desired_state = excluded.desired_state,
                     observed_state = excluded.observed_state,
                     updated_at_ms = excluded.updated_at_ms,
                     started_at_ms = excluded.started_at_ms,
                     finished_at_ms = excluded.finished_at_ms,
                     outcome_json = excluded.outcome_json",
                rusqlite::params![
                    run.id.to_string(),
                    run.bot_id.to_string(),
                    bot_version,
                    run.spec_hash.to_string(),
                    run.bot_snapshot.policy.version.to_string(),
                    acceptance,
                    state,
                    IDEMPOTENCY_SCOPE,
                    run.idempotency_key.as_str(),
                    run.created_at.as_millis() as i64,
                    now,
                    run.started_at.map(|value| value.as_millis() as i64),
                    run.finished_at.map(|value| value.as_millis() as i64),
                    outcome,
                ],
            )
            .map_err(|_| store_failure("save run projection"))?;
        Ok(())
    }

    fn save_attempt_projection(&self, attempt: &Attempt) -> DomainResult<()> {
        let now = crate::connection::now_ms();
        let state = attempt_state_text(attempt.state);
        self.connection()
            .execute(
                "INSERT INTO run_attempts(attempt_id, run_id, attempt_no, desired_state,
                     observed_state, started_at_ms, finished_at_ms, created_at_ms, updated_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(attempt_id) DO UPDATE SET
                     desired_state = excluded.desired_state,
                     observed_state = excluded.observed_state,
                     started_at_ms = excluded.started_at_ms,
                     finished_at_ms = excluded.finished_at_ms,
                     updated_at_ms = excluded.updated_at_ms",
                rusqlite::params![
                    attempt.id.to_string(),
                    attempt.run_id.to_string(),
                    i64::from(attempt.number),
                    state,
                    attempt.started_at.unwrap_or(attempt.created_at).as_millis() as i64,
                    attempt.finished_at.map(|value| value.as_millis() as i64),
                    attempt.created_at.as_millis() as i64,
                    now,
                ],
            )
            .map_err(|_| store_failure("save attempt projection"))?;
        Ok(())
    }

    fn save_approval_projection(&self, approval: &Approval) -> DomainResult<()> {
        let payload = json(
            "encode approval payload",
            &json!({
                "action": approval.action.as_str(),
                "reason_code": approval.reason_code.as_str(),
                "scope": approval.scope,
            }),
        )?;
        let hash = approval.payload_hash.to_string();
        self.connection()
            .execute(
                "INSERT INTO approvals(approval_id, run_id, action, payload_json, payload_hash,
                     policy_version, requested_by, state, requested_at_ms, expires_at_ms,
                     decided_at_ms, decided_by, decision_reason, consumed_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
                 ON CONFLICT(approval_id) DO UPDATE SET
                     state = excluded.state,
                     decided_at_ms = excluded.decided_at_ms,
                     decided_by = excluded.decided_by,
                     decision_reason = excluded.decision_reason,
                     consumed_at_ms = excluded.consumed_at_ms",
                rusqlite::params![
                    approval.id.to_string(),
                    approval.run_id.to_string(),
                    approval.action.as_str(),
                    payload,
                    hash,
                    approval.policy_version.to_string(),
                    approval.requested_by.to_string(),
                    approval_state_text(approval.status),
                    approval.requested_at.as_millis() as i64,
                    approval.expires_at.as_millis() as i64,
                    approval.decided_at.map(|value| value.as_millis() as i64),
                    approval.decided_by.as_ref().map(ToString::to_string),
                    approval.decision_reason.as_ref().map(ToString::to_string),
                    approval.consumed_at.map(|value| value.as_millis() as i64),
                ],
            )
            .map_err(|_| store_failure("save approval projection"))?;
        Ok(())
    }

    fn append_one(&self, event: &DomainEvent) -> DomainResult<()> {
        let payload = json("encode event", &event.payload)?;
        let hash = hex_digest(&payload);
        let kind = event_kind_text(event.kind());
        let (aggregate_type, aggregate_id) = aggregate(event);
        let occurred = event.occurred_at.as_millis() as i64;
        self.connection()
            .execute(
                "INSERT INTO run_events(event_id, run_id, attempt_id, kind, payload_json,
                     payload_hash, occurred_at_ms, actor, correlation_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                rusqlite::params![
                    event.event_id.to_string(),
                    event.run_id.map(|id| id.to_string()),
                    event.attempt_id.map(|id| id.to_string()),
                    kind,
                    payload,
                    hash,
                    occurred,
                    event.bot_id.to_string(),
                    event.correlation_id.to_string(),
                ],
            )
            .map_err(|_| store_failure("append event"))?;
        let seq = self.connection().last_insert_rowid();
        self.connection()
            .execute(
                "INSERT INTO outbox(outbox_id, aggregate_type, aggregate_id, aggregate_seq,
                     kind, event_version, consumer, payload_json, payload_hash,
                     idempotency_key, state, available_at_ms, created_at_ms, updated_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, 1, 'automation', ?6, ?7, ?8, 'pending', ?9, ?9, ?9)",
                rusqlite::params![
                    ulid::Ulid::new().to_string(),
                    aggregate_type,
                    aggregate_id,
                    seq,
                    kind,
                    payload,
                    hash,
                    event.event_id.to_string(),
                    occurred,
                ],
            )
            .map_err(|_| store_failure("append outbox"))?;
        let audit_payload = json("encode audit", &event.payload)?;
        self.connection()
            .execute(
                "INSERT INTO audit_events(event_id, actor, action, resource_type, resource_id,
                     decision, policy_version, payload_json, payload_hash, correlation_id,
                     occurred_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'observed', ?6, ?7, ?8, ?9, ?10)",
                rusqlite::params![
                    ulid::Ulid::new().to_string(),
                    event.bot_id.to_string(),
                    format!("automation.{kind}"),
                    aggregate_type,
                    aggregate_id,
                    event.policy_version.map(|value| value.to_string()),
                    audit_payload,
                    hex_digest(&audit_payload),
                    event.correlation_id.to_string(),
                    occurred,
                ],
            )
            .map_err(|_| store_failure("append audit"))?;
        Ok(())
    }
}

impl StoreTx for DomainTx<'_> {
    fn load_bot(&mut self, id: BotId) -> DomainResult<Option<Bot>> {
        load_json(self.connection(), &bot_key(id))
    }

    fn save_bot(&mut self, bot: &Bot) -> DomainResult<()> {
        save_json(
            self.connection(),
            &bot_key(bot.id),
            bot,
            bot.created_at.as_millis() as i64,
        )
    }

    fn load_run(&mut self, id: RunId) -> DomainResult<Option<Run>> {
        load_json(self.connection(), &run_key(id))
    }

    fn find_run_by_idempotency(
        &mut self,
        bot_id: BotId,
        key: &IdempotencyKey,
    ) -> DomainResult<Option<RunId>> {
        let raw: Option<String> = self
            .connection()
            .query_row(
                "SELECT run_id FROM runs
                 WHERE bot_id = ?1 AND idempotency_scope = ?2 AND idempotency_key = ?3
                 ORDER BY created_at_ms DESC LIMIT 1",
                rusqlite::params![bot_id.to_string(), IDEMPOTENCY_SCOPE, key.as_str()],
                |row| row.get(0),
            )
            .optional()
            .map_err(|_| store_failure("find run"))?;
        raw.map(|raw| RunId::parse(&raw).map_err(|_| storage_error("decode run id")))
            .transpose()
    }

    fn active_run_for_bot(&mut self, bot_id: BotId) -> DomainResult<Option<RunId>> {
        let raw: Option<String> = self
            .connection()
            .query_row(
                "SELECT run_id FROM runs WHERE bot_id = ?1
                 AND desired_state NOT IN ('succeeded', 'failed', 'cancelled')
                 ORDER BY created_at_ms DESC, run_id DESC LIMIT 1",
                [bot_id.to_string()],
                |row| row.get(0),
            )
            .optional()
            .map_err(|_| store_failure("find active run"))?;
        raw.map(|raw| RunId::parse(&raw).map_err(|_| storage_error("decode run id")))
            .transpose()
    }

    fn save_run(&mut self, run: &Run) -> DomainResult<()> {
        self.save_run_projection(run)?;
        save_json(
            self.connection(),
            &run_key(run.id),
            run,
            run.created_at.as_millis() as i64,
        )
    }

    fn load_attempt(&mut self, id: AttemptId) -> DomainResult<Option<Attempt>> {
        load_json(self.connection(), &attempt_key(id))
    }

    fn save_attempt(&mut self, attempt: &Attempt) -> DomainResult<()> {
        self.save_attempt_projection(attempt)?;
        save_json(
            self.connection(),
            &attempt_key(attempt.id),
            attempt,
            attempt.created_at.as_millis() as i64,
        )
    }

    fn load_approval(&mut self, id: ApprovalId) -> DomainResult<Option<Approval>> {
        load_json(self.connection(), &approval_key(id))
    }

    fn save_approval(&mut self, approval: &Approval) -> DomainResult<()> {
        self.save_approval_projection(approval)?;
        save_json(
            self.connection(),
            &approval_key(approval.id),
            approval,
            approval.requested_at.as_millis() as i64,
        )
    }

    fn save_artifact(&mut self, artifact: &Artifact) -> DomainResult<()> {
        save_json(
            self.connection(),
            &artifact_key(artifact.id),
            artifact,
            crate::connection::now_ms(),
        )
    }

    fn load_memory(&mut self, id: MemoryId) -> DomainResult<Option<Memory>> {
        load_json(self.connection(), &memory_key(id))
    }

    fn save_memory(&mut self, memory: &Memory) -> DomainResult<()> {
        save_json(
            self.connection(),
            &memory_key(memory.id),
            memory,
            crate::connection::now_ms(),
        )
    }

    fn load_schedule(&mut self, id: ScheduleId) -> DomainResult<Option<Schedule>> {
        load_json(self.connection(), &schedule_key(id))
    }

    fn save_schedule(&mut self, schedule: &Schedule) -> DomainResult<()> {
        save_json(
            self.connection(),
            &schedule_key(schedule.id),
            schedule,
            crate::connection::now_ms(),
        )
    }

    fn append_events(&mut self, events: &[DomainEvent]) -> DomainResult<()> {
        for event in events {
            self.append_one(event)?;
        }
        Ok(())
    }

    fn commit(self: Box<Self>) -> DomainResult<()> {
        let this = *self;
        this.transaction
            .commit()
            .map_err(|_| store_failure("commit"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::writer::Store;

    #[test]
    fn edge_tables_live_in_the_canonical_store_without_a_second_file() {
        let directory = tempfile::tempdir().unwrap();
        let mut store = Store::open(directory.path().join("state.sqlite3")).unwrap();
        // The edge tables are part of the canonical schema (migration 0008),
        // not a second database next to it.
        for table in ["work_items", "webhook_deliveries", "automation_audit"] {
            let found: i64 = store
                .connection()
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                    [table],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(found, 1, "{table} must exist in the canonical store");
        }
        // The port borrows the single writer connection; nothing else is opened.
        let _port = DomainStore::new(store.connection_mut());
        assert!(!directory.path().join("automation.sqlite3").exists());
    }
}
