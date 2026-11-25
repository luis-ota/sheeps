//! Schedule occurrence ledger.
//!
//! Before creating a work item, the scheduler runs `INSERT OR IGNORE` into
//! `schedule_occurrences`. If the row already exists there is no second run —
//! not after a restore, clock skew or a second process. The catch-up and
//! overlap decision is recorded on the occurrence itself.

use rusqlite::{Connection, OptionalExtension};

use crate::cron::CronSchedule;
use crate::error::{ServerError, ServerResult};
use crate::store::audit::{self, AuditDecision, AuditEntry};
use crate::store::queue::{self, NewWorkItem};
use crate::store::{ServerStore, Tx, new_id, parse_id};

const TICK_GRACE_MS: i64 = 60_000;

/// Recovery policy for missed windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatchUp {
    /// Records `missed` and does not run.
    Skip,
    /// Runs the latest occurrence within the maximum age.
    RunOnce,
}

impl CatchUp {
    /// Persisted value.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Skip => "skip",
            Self::RunOnce => "run_once",
        }
    }

    fn parse(value: &str) -> ServerResult<Self> {
        match value {
            "skip" => Ok(Self::Skip),
            "run_once" => Ok(Self::RunOnce),
            _ => Err(ServerError::BadRequest("invalid catch_up")),
        }
    }
}

/// Overlap policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overlap {
    /// Does not start if there is already active work.
    Skip,
    /// Keeps at most one pending occurrence.
    Queue,
    /// Same as `queue`, with a coalesced record.
    Coalesce,
}

impl Overlap {
    /// Persisted value.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Skip => "skip",
            Self::Queue => "queue",
            Self::Coalesce => "coalesce",
        }
    }

    fn parse(value: &str) -> ServerResult<Self> {
        match value {
            "skip" => Ok(Self::Skip),
            "queue" => Ok(Self::Queue),
            "coalesce" => Ok(Self::Coalesce),
            _ => Err(ServerError::BadRequest("invalid overlap")),
        }
    }
}

/// New schedule.
#[derive(Debug, Clone)]
pub struct NewSchedule<'a> {
    /// Owning workspace.
    pub workspace_id: &'a str,
    /// Triggered automation.
    pub automation_id: &'a str,
    /// Five-field cron expression.
    pub cron: &'a str,
    /// Timezone; only `UTC` on this edge.
    pub timezone: &'a str,
    /// Catch-up policy.
    pub catch_up: CatchUp,
    /// Overlap policy.
    pub overlap: Overlap,
    /// Maximum age for `run_once` (default 12 h).
    pub max_catch_up_age_ms: i64,
}

/// Persisted schedule.
#[derive(Debug, Clone, PartialEq)]
pub struct ScheduleRecord {
    /// `sch_...` id.
    pub schedule_id: String,
    /// Workspace.
    pub workspace_id: String,
    /// Automation.
    pub automation_id: String,
    /// Cron.
    pub cron: String,
    /// Next fire.
    pub next_fire_at_ms: i64,
    /// Last materialized fire.
    pub last_fire_at_ms: Option<i64>,
    /// Catch-up.
    pub catch_up: String,
    /// Overlap.
    pub overlap_policy: String,
    /// Maximum catch-up age.
    pub max_catch_up_age_ms: i64,
    /// Enabled.
    pub enabled: bool,
}

/// Occurrence materialized in a tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Occurrence {
    /// Schedule.
    pub schedule_id: String,
    /// Scheduled minute.
    pub scheduled_for_ms: i64,
    /// Final state of the occurrence in this tick.
    pub state: String,
    /// Closed reason.
    pub reason_code: Option<String>,
    /// Work item when the occurrence became work.
    pub work_item_id: Option<String>,
}

/// Creates the schedule with the next fire computed.
pub fn create(
    store: &mut ServerStore,
    new: NewSchedule<'_>,
    now_ms: i64,
) -> ServerResult<ScheduleRecord> {
    if new.timezone != "UTC" {
        return Err(ServerError::BadRequest("timezone must be UTC"));
    }
    if new.max_catch_up_age_ms < 0 || new.max_catch_up_age_ms > 7 * 86_400_000 {
        return Err(ServerError::BadRequest("invalid max_catch_up_age"));
    }
    let cron = CronSchedule::parse(new.cron)?;
    let next = cron
        .next_after_ms(now_ms)
        .ok_or(ServerError::BadRequest("cron never fires"))?;
    let schedule_id = new_id("sch_");
    let tx = store.transaction()?;
    tx.execute(
        "INSERT INTO automation_schedules(
            schedule_id, workspace_id, automation_id, cron, timezone,
            next_fire_at_ms, catch_up, overlap_policy, max_catch_up_age_ms,
            enabled, created_at_ms, updated_at_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 1, ?10, ?10)",
        rusqlite::params![
            schedule_id,
            new.workspace_id,
            new.automation_id,
            new.cron,
            new.timezone,
            next,
            new.catch_up.as_str(),
            new.overlap.as_str(),
            new.max_catch_up_age_ms,
            now_ms,
        ],
    )?;
    audit::append(
        &tx,
        AuditEntry {
            workspace_id: new.workspace_id,
            actor: "system:autonomy",
            action: "schedule.created",
            decision: AuditDecision::Accepted,
            object_kind: "schedule",
            object_id: &schedule_id,
            reason_code: None,
            detail: &serde_json::json!({
                "cron": new.cron,
                "next_fire_at_ms": next,
                "catch_up": new.catch_up.as_str(),
                "overlap": new.overlap.as_str(),
            }),
            occurred_at_ms: now_ms,
        },
    )?;
    let record = get_from(&tx, &schedule_id)?.ok_or(ServerError::Internal)?;
    tx.commit()?;
    Ok(record)
}

/// Materializes due schedules; each occurrence is unique.
pub fn materialize_due(
    store: &mut ServerStore,
    now_ms: i64,
    limit: u32,
) -> ServerResult<Vec<Occurrence>> {
    let mut tx = store.transaction()?;
    let due = due_schedules(&tx, now_ms, limit)?;
    let mut occurrences = Vec::with_capacity(due.len());
    for schedule in due {
        let occurrence = materialize_one(&mut tx, &schedule, now_ms)?;
        occurrences.push(occurrence);
    }
    tx.commit()?;
    Ok(occurrences)
}

fn materialize_one(
    tx: &mut Tx<'_>,
    schedule: &ScheduleRecord,
    now_ms: i64,
) -> ServerResult<Occurrence> {
    let scheduled_for = schedule.next_fire_at_ms;
    let cron = CronSchedule::parse(&schedule.cron)?;
    let next_fire = cron.next_after_ms(scheduled_for);
    tx.execute(
        "UPDATE automation_schedules
         SET next_fire_at_ms = ?2, last_fire_at_ms = ?3, updated_at_ms = ?4,
             enabled = CASE WHEN ?2 IS NULL THEN 0 ELSE enabled END
         WHERE schedule_id = ?1",
        rusqlite::params![schedule.schedule_id, next_fire, scheduled_for, now_ms],
    )?;

    let inserted = tx.execute(
        "INSERT OR IGNORE INTO schedule_occurrences(
            schedule_id, scheduled_for_ms, state, starts, updated_at_ms
         ) VALUES (?1, ?2, 'queued', 0, ?3)",
        rusqlite::params![schedule.schedule_id, scheduled_for, now_ms],
    )?;

    let mut occurrence = Occurrence {
        schedule_id: schedule.schedule_id.clone(),
        scheduled_for_ms: scheduled_for,
        state: "queued".to_owned(),
        reason_code: None,
        work_item_id: None,
    };

    if inserted == 0 {
        occurrence.state = "superseded".to_owned();
        occurrence.reason_code = Some("occurrence_exists".to_owned());
        audit_occurrence(tx, schedule, &occurrence, now_ms)?;
        return Ok(occurrence);
    }

    let catch_up = CatchUp::parse(&schedule.catch_up)?;
    let overlap = Overlap::parse(&schedule.overlap_policy)?;
    let lateness = now_ms.saturating_sub(scheduled_for);
    let missed = lateness > TICK_GRACE_MS
        && (catch_up == CatchUp::Skip || lateness > schedule.max_catch_up_age_ms);

    if missed {
        occurrence.state = "missed".to_owned();
        occurrence.reason_code = Some("schedule_missed".to_owned());
        update_occurrence(tx, &occurrence, now_ms)?;
        audit_occurrence(tx, schedule, &occurrence, now_ms)?;
        return Ok(occurrence);
    }

    let active =
        queue::has_active_for_automation(tx, &schedule.workspace_id, &schedule.automation_id)?;
    if active && overlap == Overlap::Skip {
        occurrence.state = "skipped".to_owned();
        occurrence.reason_code = Some("overlap_skipped".to_owned());
        update_occurrence(tx, &occurrence, now_ms)?;
        audit_occurrence(tx, schedule, &occurrence, now_ms)?;
        return Ok(occurrence);
    }

    let dedupe_key = if active {
        format!("automation:{id}:pending", id = schedule.automation_id)
    } else {
        format!(
            "schedule:{schedule}:{for_ms}",
            schedule = schedule.schedule_id,
            for_ms = occurrence.scheduled_for_ms
        )
    };
    let payload = serde_json::json!({
        "automation_id": &schedule.automation_id,
        "source": "schedule",
        "schedule_id": &schedule.schedule_id,
        "scheduled_for_ms": occurrence.scheduled_for_ms,
        "catch_up": occurrence.reason_code.clone(),
    });
    let outcome = queue::insert(
        tx,
        NewWorkItem {
            workspace_id: &schedule.workspace_id,
            automation_id: &schedule.automation_id,
            kind: "schedule",
            priority: 2,
            dedupe_key: &dedupe_key,
            available_at_ms: now_ms,
            start_deadline_at_ms: Some(now_ms + 15 * 60_000),
            deadline_at_ms: Some(now_ms + 60 * 60_000),
            max_attempts: 3,
            payload: &payload,
            now_ms,
        },
    )?;
    let work_item_id = outcome.id().to_owned();
    occurrence.state = "queued".to_owned();
    occurrence.reason_code = if active {
        Some(
            if overlap == Overlap::Coalesce {
                "overlap_coalesced"
            } else {
                "overlap_queued"
            }
            .to_owned(),
        )
    } else {
        Some("materialized".to_owned())
    };
    occurrence.work_item_id = Some(work_item_id.clone());
    update_occurrence(tx, &occurrence, now_ms)?;
    audit_occurrence(tx, schedule, &occurrence, now_ms)?;
    tx.execute(
        "UPDATE schedule_occurrences
         SET starts = starts + 1,
             first_started_at_ms = COALESCE(first_started_at_ms, ?3)
         WHERE schedule_id = ?1 AND scheduled_for_ms = ?2",
        rusqlite::params![schedule.schedule_id, scheduled_for, now_ms],
    )?;
    Ok(occurrence)
}

fn update_occurrence(tx: &Tx<'_>, occurrence: &Occurrence, now_ms: i64) -> ServerResult<()> {
    tx.execute(
        "UPDATE schedule_occurrences
         SET state = ?3, reason_code = ?4, work_item_id = ?5, updated_at_ms = ?6
         WHERE schedule_id = ?1 AND scheduled_for_ms = ?2",
        rusqlite::params![
            occurrence.schedule_id,
            occurrence.scheduled_for_ms,
            occurrence.state,
            occurrence.reason_code,
            occurrence.work_item_id,
            now_ms,
        ],
    )?;
    Ok(())
}

fn audit_occurrence(
    tx: &Tx<'_>,
    schedule: &ScheduleRecord,
    occurrence: &Occurrence,
    now_ms: i64,
) -> ServerResult<()> {
    audit::append(
        tx,
        AuditEntry {
            workspace_id: &schedule.workspace_id,
            actor: "system:scheduler",
            action: "schedule.occurrence",
            decision: if occurrence.state == "queued" {
                AuditDecision::Accepted
            } else {
                AuditDecision::Observed
            },
            object_kind: "schedule_occurrence",
            object_id: &format!(
                "{schedule}:{for_ms}",
                schedule = occurrence.schedule_id,
                for_ms = occurrence.scheduled_for_ms
            ),
            reason_code: occurrence.reason_code.as_deref(),
            detail: &serde_json::json!({
                "state": &occurrence.state,
                "work_item_id": &occurrence.work_item_id,
            }),
            occurred_at_ms: now_ms,
        },
    )?;
    Ok(())
}

fn due_schedules(
    connection: &Connection,
    now_ms: i64,
    limit: u32,
) -> ServerResult<Vec<ScheduleRecord>> {
    let mut statement = connection.prepare(
        "SELECT schedule_id, workspace_id, automation_id, cron, next_fire_at_ms,
                last_fire_at_ms, catch_up, overlap_policy, max_catch_up_age_ms, enabled
         FROM automation_schedules
         WHERE enabled = 1 AND next_fire_at_ms <= ?1
         ORDER BY next_fire_at_ms ASC, schedule_id ASC LIMIT ?2",
    )?;
    let rows = statement.query_map(rusqlite::params![now_ms, i64::from(limit)], map_schedule)?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(ServerError::from)
}

/// Looks up a schedule by id.
pub fn get(store: &ServerStore, schedule_id: &str) -> ServerResult<Option<ScheduleRecord>> {
    get_from(store.connection(), schedule_id)
}

fn get_from(connection: &Connection, schedule_id: &str) -> ServerResult<Option<ScheduleRecord>> {
    connection
        .query_row(
            "SELECT schedule_id, workspace_id, automation_id, cron, next_fire_at_ms,
                    last_fire_at_ms, catch_up, overlap_policy, max_catch_up_age_ms, enabled
             FROM automation_schedules WHERE schedule_id = ?1",
            [schedule_id],
            map_schedule,
        )
        .optional()
        .map_err(ServerError::from)
}

fn map_schedule(row: &rusqlite::Row<'_>) -> rusqlite::Result<ScheduleRecord> {
    Ok(ScheduleRecord {
        schedule_id: row.get(0)?,
        workspace_id: row.get(1)?,
        automation_id: row.get(2)?,
        cron: row.get(3)?,
        next_fire_at_ms: row.get(4)?,
        last_fire_at_ms: row.get(5)?,
        catch_up: row.get(6)?,
        overlap_policy: row.get(7)?,
        max_catch_up_age_ms: row.get(8)?,
        enabled: row.get::<_, i64>(9)? == 1,
    })
}

/// Validates a schedule id received through the API.
pub fn validate_id(schedule_id: &str) -> ServerResult<&str> {
    parse_id("schedule_id", schedule_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schedule<'a>(automation: &'a str, overlap: Overlap) -> NewSchedule<'a> {
        NewSchedule {
            workspace_id: "ws",
            automation_id: automation,
            cron: "* * * * *",
            timezone: "UTC",
            catch_up: CatchUp::Skip,
            overlap,
            max_catch_up_age_ms: 12 * 3_600_000,
        }
    }

    #[test]
    fn single_occurrence_and_second_tick_does_not_duplicate_the_run() {
        let mut store = ServerStore::open_memory().unwrap();
        let created = create(&mut store, schedule("auto", Overlap::Queue), 1_000).unwrap();
        let first = materialize_due(&mut store, created.next_fire_at_ms, 10).unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].state, "queued");
        assert!(first[0].work_item_id.is_some());
        let second = materialize_due(&mut store, created.next_fire_at_ms + 60_000, 10).unwrap();
        assert_eq!(second.len(), 1, "the next minute is also an occurrence");
        assert_ne!(second[0].scheduled_for_ms, first[0].scheduled_for_ms);
        let ledger: i64 = store
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM schedule_occurrences
                 WHERE schedule_id = ?1 AND scheduled_for_ms = ?2",
                rusqlite::params![created.schedule_id, created.next_fire_at_ms],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(ledger, 1);
    }

    #[test]
    fn catch_up_skip_records_missed_without_a_run() {
        let mut store = ServerStore::open_memory().unwrap();
        let created = create(&mut store, schedule("auto", Overlap::Queue), 1_000).unwrap();
        let late = created.next_fire_at_ms + 10 * 60_000;
        let result = materialize_due(&mut store, late, 10).unwrap();
        assert_eq!(result[0].state, "missed");
        assert_eq!(result[0].reason_code.as_deref(), Some("schedule_missed"));
        assert_eq!(store.count(crate::store::Table::WorkItems).unwrap(), 0);
    }

    #[test]
    fn catch_up_run_once_materializes_once() {
        let mut store = ServerStore::open_memory().unwrap();
        let mut new = schedule("auto", Overlap::Queue);
        new.catch_up = CatchUp::RunOnce;
        let created = create(&mut store, new, 1_000).unwrap();
        let late = created.next_fire_at_ms + 10 * 60_000;
        let result = materialize_due(&mut store, late, 10).unwrap();
        assert_eq!(result[0].state, "queued");
        assert_eq!(result[0].reason_code.as_deref(), Some("materialized"));
        assert_eq!(store.count(crate::store::Table::WorkItems).unwrap(), 1);
    }

    #[test]
    fn overlap_skip_when_there_is_active_work() {
        let mut store = ServerStore::open_memory().unwrap();
        let created = create(&mut store, schedule("auto", Overlap::Skip), 1_000).unwrap();
        materialize_due(&mut store, created.next_fire_at_ms, 10).unwrap();
        let next = created.next_fire_at_ms + 60_000;
        let result = materialize_due(&mut store, next, 10).unwrap();
        assert_eq!(result[0].state, "skipped");
        assert_eq!(result[0].reason_code.as_deref(), Some("overlap_skipped"));
        assert_eq!(store.count(crate::store::Table::WorkItems).unwrap(), 1);
    }

    #[test]
    fn timezone_other_than_utc_is_rejected() {
        let mut store = ServerStore::open_memory().unwrap();
        let mut new = schedule("auto", Overlap::Queue);
        new.timezone = "America/Sao_Paulo";
        assert!(create(&mut store, new, 1_000).is_err());
    }

    #[test]
    fn existing_occurrence_does_not_create_a_second_item() {
        let mut store = ServerStore::open_memory().unwrap();
        let created = create(&mut store, schedule("auto", Overlap::Queue), 1_000).unwrap();
        let scheduled = created.next_fire_at_ms;
        {
            let tx = store.transaction().unwrap();
            tx.execute(
                "UPDATE automation_schedules SET next_fire_at_ms = next_fire_at_ms
                 WHERE schedule_id = ?1",
                [&created.schedule_id],
            )
            .unwrap();
            tx.commit().unwrap();
        }
        materialize_due(&mut store, scheduled, 10).unwrap();
        // Simulates a second process that finds the same occurrence again.
        {
            let tx = store.transaction().unwrap();
            tx.execute(
                "UPDATE automation_schedules SET next_fire_at_ms = ?2 WHERE schedule_id = ?1",
                rusqlite::params![created.schedule_id, scheduled],
            )
            .unwrap();
            tx.commit().unwrap();
        }
        let result = materialize_due(&mut store, scheduled + 1, 10).unwrap();
        assert_eq!(result[0].state, "superseded");
        let count: i64 = store
            .connection()
            .query_row("SELECT COUNT(*) FROM work_items", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 1);
    }
}
