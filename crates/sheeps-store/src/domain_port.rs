//! `StorePort` adapter over the canonical single-writer store.
//!
//! The composition root uses this adapter to run `sheeps_core::DomainService`
//! on the same connection as the HTTP edge. Every aggregate is persisted in
//! its canonical row, inside the `BEGIN IMMEDIATE` transaction of the
//! operation:
//!
//! - bots: `bots` plus immutable `bot_versions` (a new version only when the
//!   content hash of the bot changes);
//! - runs: `runs` (projection columns and `outcome_json`, the aggregate);
//! - attempts: `run_attempts` (projection columns and `attempt_json`);
//! - approvals: `approvals` (projection columns and `approval_json`), the same
//!   table the edge gates use;
//! - events: `run_events`, `outbox` and `audit_events`.
//!
//! No aggregate is written to `settings`. Artifacts, memories and schedules
//! have no mapping in the automation edge and fail closed.

use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::json;
use sha2::{Digest, Sha256};
use sheeps_core::error::{DomainError, DomainResult};
use sheeps_core::events::{DomainEvent, EventKind};
use sheeps_core::hash::ContentHash;
use sheeps_core::ids::{ApprovalId, AttemptId, BotId, MemoryId, RunId, ScheduleId};
use sheeps_core::model::{Approval, Artifact, Attempt, Bot, IdempotencyKey, Memory, Run, Schedule};
use sheeps_core::ports::store::{StorePort, StoreTx};

const IDEMPOTENCY_SCOPE: &str = "automation";

/// Borrowed adapter from the coordinator's writer connection to the
/// transactional port. It is not `Clone`: one operation borrows the single
/// writer at a time.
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

fn json<T: Serialize>(operation: &'static str, value: &T) -> DomainResult<String> {
    serde_json::to_string(value).map_err(|_| storage_error(operation))
}

fn decode<T: DeserializeOwned>(operation: &'static str, raw: &str) -> DomainResult<T> {
    serde_json::from_str(raw).map_err(|_| storage_error(operation))
}

/// Envelope of `runs.outcome_json`: the run aggregate lives under `domain_run`.
#[derive(serde::Deserialize)]
struct RunEnvelope {
    domain_run: Run,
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
        let aggregate = json("encode attempt", attempt)?;
        self.connection()
            .execute(
                "INSERT INTO run_attempts(attempt_id, run_id, attempt_no, desired_state,
                     observed_state, started_at_ms, finished_at_ms, created_at_ms, updated_at_ms,
                     attempt_json)
                 VALUES (?1, ?2, ?3, ?4, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT(attempt_id) DO UPDATE SET
                     desired_state = excluded.desired_state,
                     observed_state = excluded.observed_state,
                     started_at_ms = excluded.started_at_ms,
                     finished_at_ms = excluded.finished_at_ms,
                     updated_at_ms = excluded.updated_at_ms,
                     attempt_json = excluded.attempt_json",
                rusqlite::params![
                    attempt.id.to_string(),
                    attempt.run_id.to_string(),
                    i64::from(attempt.number),
                    state,
                    attempt.started_at.unwrap_or(attempt.created_at).as_millis() as i64,
                    attempt.finished_at.map(|value| value.as_millis() as i64),
                    attempt.created_at.as_millis() as i64,
                    now,
                    aggregate,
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
        let aggregate = json("encode approval", approval)?;
        let hash = approval.payload_hash.to_string();
        self.connection()
            .execute(
                "INSERT INTO approvals(approval_id, run_id, action, payload_json, payload_hash,
                     policy_version, requested_by, state, requested_at_ms, expires_at_ms,
                     decided_at_ms, decided_by, decision_reason, consumed_at_ms, approval_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
                 ON CONFLICT(approval_id) DO UPDATE SET
                     state = excluded.state,
                     decided_at_ms = excluded.decided_at_ms,
                     decided_by = excluded.decided_by,
                     decision_reason = excluded.decision_reason,
                     consumed_at_ms = excluded.consumed_at_ms,
                     approval_json = excluded.approval_json",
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
                    aggregate,
                ],
            )
            .map_err(|_| store_failure("save approval projection"))?;
        Ok(())
    }

    fn save_bot_version(&self, bot: &Bot) -> DomainResult<()> {
        let conn = self.connection();
        let spec_json = json("encode bot", bot)?;
        let spec_hash = ContentHash::compute_json(bot)
            .map_err(|_| storage_error("hash bot"))?
            .to_string();
        let policy_json = json("encode policy", &bot.policy)?;
        let policy_hash = ContentHash::compute_json(&bot.policy)
            .map_err(|_| storage_error("hash policy"))?
            .to_string();
        let latest: Option<(i64, String)> = conn
            .query_row(
                "SELECT version, spec_hash FROM bot_versions
                 WHERE bot_id = ?1 ORDER BY version DESC LIMIT 1",
                [bot.id.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|_| store_failure("load bot version"))?;
        let version = match latest {
            // Same configuration hash: the current version still describes it.
            Some((_, hash)) if hash == spec_hash => return Ok(()),
            Some((version, _)) => version + 1,
            None => 1,
        };
        let now = crate::connection::now_ms();
        conn.execute(
            "INSERT INTO bots(bot_id, name, role, provider, workspace, policy_version,
                 archived_at_ms, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, NULL, NULL, ?3, ?4, ?5, ?6, ?6)
             ON CONFLICT(bot_id) DO UPDATE SET
                 name = excluded.name,
                 workspace = excluded.workspace,
                 policy_version = excluded.policy_version,
                 archived_at_ms = excluded.archived_at_ms,
                 updated_at_ms = excluded.updated_at_ms",
            rusqlite::params![
                bot.id.to_string(),
                bot.name,
                bot.workspace.to_string_lossy().into_owned(),
                bot.policy.version.to_string(),
                bot.archived_at.map(|value| value.as_millis() as i64),
                now,
            ],
        )
        .map_err(|_| store_failure("save bot"))?;
        conn.execute(
            "INSERT INTO bot_versions(bot_id, version, spec_json, spec_hash,
                 policy_snapshot_json, policy_hash, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            rusqlite::params![
                bot.id.to_string(),
                version,
                spec_json,
                spec_hash,
                policy_json,
                policy_hash,
                now,
            ],
        )
        .map_err(|_| store_failure("save bot version"))?;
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
        let raw: Option<String> = self
            .connection()
            .query_row(
                "SELECT spec_json FROM bot_versions WHERE bot_id = ?1
                 ORDER BY version DESC LIMIT 1",
                [id.to_string()],
                |row| row.get(0),
            )
            .optional()
            .map_err(|_| store_failure("load bot"))?;
        raw.map(|raw| decode("decode bot", &raw)).transpose()
    }

    fn save_bot(&mut self, bot: &Bot) -> DomainResult<()> {
        self.save_bot_version(bot)
    }

    fn load_run(&mut self, id: RunId) -> DomainResult<Option<Run>> {
        let raw: Option<String> = self
            .connection()
            .query_row(
                "SELECT outcome_json FROM runs WHERE run_id = ?1",
                [id.to_string()],
                |row| row.get(0),
            )
            .optional()
            .map_err(|_| store_failure("load run"))?
            .flatten();
        raw.map(|raw| decode::<RunEnvelope>("decode run", &raw).map(|envelope| envelope.domain_run))
            .transpose()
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
        self.save_run_projection(run)
    }

    fn load_attempt(&mut self, id: AttemptId) -> DomainResult<Option<Attempt>> {
        let raw: Option<String> = self
            .connection()
            .query_row(
                "SELECT attempt_json FROM run_attempts WHERE attempt_id = ?1",
                [id.to_string()],
                |row| row.get(0),
            )
            .optional()
            .map_err(|_| store_failure("load attempt"))?
            .flatten();
        raw.map(|raw| decode("decode attempt", &raw)).transpose()
    }

    fn save_attempt(&mut self, attempt: &Attempt) -> DomainResult<()> {
        self.save_attempt_projection(attempt)
    }

    fn load_approval(&mut self, id: ApprovalId) -> DomainResult<Option<Approval>> {
        let raw: Option<String> = self
            .connection()
            .query_row(
                "SELECT approval_json FROM approvals WHERE approval_id = ?1",
                [id.to_string()],
                |row| row.get(0),
            )
            .optional()
            .map_err(|_| store_failure("load approval"))?
            .flatten();
        raw.map(|raw| decode("decode approval", &raw)).transpose()
    }

    fn save_approval(&mut self, approval: &Approval) -> DomainResult<()> {
        self.save_approval_projection(approval)
    }

    fn save_artifact(&mut self, _artifact: &Artifact) -> DomainResult<()> {
        Err(storage_error(
            "artifacts are not persisted by the automation edge",
        ))
    }

    fn load_memory(&mut self, _id: MemoryId) -> DomainResult<Option<Memory>> {
        Err(storage_error(
            "memories are not persisted by the automation edge",
        ))
    }

    fn save_memory(&mut self, _memory: &Memory) -> DomainResult<()> {
        Err(storage_error(
            "memories are not persisted by the automation edge",
        ))
    }

    fn load_schedule(&mut self, _id: ScheduleId) -> DomainResult<Option<Schedule>> {
        Err(storage_error(
            "schedules are not persisted by the automation edge",
        ))
    }

    fn save_schedule(&mut self, _schedule: &Schedule) -> DomainResult<()> {
        Err(storage_error(
            "schedules are not persisted by the automation edge",
        ))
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
        for table in [
            "work_items",
            "webhook_deliveries",
            "audit_events",
            "approvals",
        ] {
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
        for legacy in ["automation_approvals", "automation_audit"] {
            let found: i64 = store
                .connection()
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE name = ?1",
                    [legacy],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(found, 0, "{legacy} must not exist");
        }
        // The port borrows the single writer connection; nothing else is opened.
        let _port = DomainStore::new(store.connection_mut());
        assert!(!directory.path().join("automation.sqlite3").exists());
    }
}
