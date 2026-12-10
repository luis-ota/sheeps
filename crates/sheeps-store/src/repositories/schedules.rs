use rusqlite::Connection;

use super::{find_optional, page_limit, parse_bot_id, parse_ulid, require_row};
use crate::StoreError;
use crate::model::{
    MarkScheduleFired, MissedPolicy, NewSchedule, ScheduleRecord, ScheduleState, SetScheduleState,
};
use crate::validation::{json_text, payload_hash, validate_text, validate_timestamp};
use crate::writer::Store;

fn state_text(state: ScheduleState) -> &'static str {
    match state {
        ScheduleState::Enabled => "enabled",
        ScheduleState::Paused => "paused",
    }
}

fn parse_state(raw: &str) -> Result<ScheduleState, StoreError> {
    match raw {
        "enabled" => Ok(ScheduleState::Enabled),
        "paused" => Ok(ScheduleState::Paused),
        _ => Err(StoreError::Corrupt),
    }
}

fn missed_text(policy: MissedPolicy) -> &'static str {
    match policy {
        MissedPolicy::Skip => "skip",
        MissedPolicy::FireOnce => "fire_once",
        MissedPolicy::Backfill => "backfill",
    }
}

fn parse_missed(raw: &str) -> Result<MissedPolicy, StoreError> {
    match raw {
        "skip" => Ok(MissedPolicy::Skip),
        "fire_once" | "run_once" => Ok(MissedPolicy::FireOnce),
        "backfill" => Ok(MissedPolicy::Backfill),
        _ => Err(StoreError::Corrupt),
    }
}

fn map_schedule(row: &rusqlite::Row<'_>) -> rusqlite::Result<ScheduleRecord> {
    Ok(ScheduleRecord {
        schedule_id: parse_ulid(&row.get::<_, String>(0)?).map_err(crate::error::corrupt_row)?,
        bot_id: parse_bot_id(&row.get::<_, String>(1)?).map_err(crate::error::corrupt_row)?,
        name: row.get(2)?,
        cron: row.get(3)?,
        timezone: row.get(4)?,
        payload: crate::validation::parse_json(&row.get::<_, String>(5)?, "schedule payload")
            .map_err(crate::error::corrupt_row)?,
        state: parse_state(&row.get::<_, String>(7)?).map_err(crate::error::corrupt_row)?,
        next_fire_at_ms: row.get(8)?,
        last_fire_at_ms: row.get(9)?,
        missed_policy: parse_missed(&row.get::<_, String>(10)?)
            .map_err(crate::error::corrupt_row)?,
        created_at_ms: row.get(11)?,
        updated_at_ms: row.get(12)?,
    })
}

pub(crate) fn get_schedule(
    connection: &Connection,
    schedule_id: ulid::Ulid,
) -> Result<ScheduleRecord, StoreError> {
    let schedule = find_optional(
        connection,
        "SELECT schedule_id, bot_id, name, cron, timezone, payload_json, payload_hash,
             state, next_fire_at_ms, last_fire_at_ms, missed_policy, created_at_ms, updated_at_ms
         FROM schedules WHERE schedule_id = ?1",
        &[&schedule_id.to_string()],
        map_schedule,
    )?;
    require_row(schedule, "schedule")
}

fn insert_schedule(
    transaction: &rusqlite::Transaction<'_>,
    schedule: &NewSchedule,
) -> Result<ScheduleRecord, StoreError> {
    validate_timestamp(schedule.created_at_ms, "created_at_ms")?;
    if let Some(next_fire_at_ms) = schedule.next_fire_at_ms {
        validate_timestamp(next_fire_at_ms, "next_fire_at_ms")?;
    }
    validate_text(&schedule.name, "name", 200)?;
    validate_text(&schedule.cron, "cron", 512)?;
    validate_text(&schedule.timezone, "timezone", 128)?;
    let hash = payload_hash(&schedule.payload)?;
    transaction.execute(
        "INSERT INTO schedules(schedule_id, bot_id, name, cron, timezone, payload_json,
             payload_hash, state, next_fire_at_ms, last_fire_at_ms, missed_policy,
             created_at_ms, updated_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, NULL, ?10, ?11, ?11)",
        rusqlite::params![
            schedule.schedule_id.to_string(),
            schedule.bot_id.to_string(),
            schedule.name,
            schedule.cron,
            schedule.timezone,
            json_text(&schedule.payload)?,
            hash.as_str(),
            state_text(schedule.state),
            schedule.next_fire_at_ms,
            missed_text(schedule.missed_policy),
            schedule.created_at_ms
        ],
    )?;
    get_schedule(transaction, schedule.schedule_id)
}

pub(crate) fn list_due_schedules(
    connection: &Connection,
    now_ms: i64,
    limit: u32,
) -> Result<Vec<ScheduleRecord>, StoreError> {
    validate_timestamp(now_ms, "now_ms")?;
    let limit = page_limit(limit)?;
    let mut statement = connection.prepare(
        "SELECT schedule_id, bot_id, name, cron, timezone, payload_json, payload_hash,
             state, next_fire_at_ms, last_fire_at_ms, missed_policy, created_at_ms, updated_at_ms
         FROM schedules WHERE state = 'enabled' AND next_fire_at_ms <= ?1
         ORDER BY next_fire_at_ms, schedule_id LIMIT ?2",
    )?;
    statement
        .query_map([now_ms, limit], map_schedule)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(StoreError::from_sqlite)
}

impl Store {
    pub fn create_schedule(&mut self, schedule: NewSchedule) -> Result<ScheduleRecord, StoreError> {
        let transaction = self.transaction()?;
        let record = insert_schedule(&transaction, &schedule)?;
        transaction.commit()?;
        Ok(record)
    }

    pub fn get_schedule(&self, schedule_id: ulid::Ulid) -> Result<ScheduleRecord, StoreError> {
        get_schedule(self.connection(), schedule_id)
    }

    pub fn list_due_schedules(
        &self,
        now_ms: i64,
        limit: u32,
    ) -> Result<Vec<ScheduleRecord>, StoreError> {
        list_due_schedules(self.connection(), now_ms, limit)
    }

    pub fn list_schedules(
        &self,
        bot_id: Option<sheeps_core::ids::BotId>,
        limit: u32,
    ) -> Result<Vec<ScheduleRecord>, StoreError> {
        let limit = page_limit(limit)?;
        match bot_id {
            Some(bot_id) => {
                let mut statement = self.connection().prepare(
                    "SELECT schedule_id, bot_id, name, cron, timezone, payload_json, payload_hash,
                         state, next_fire_at_ms, last_fire_at_ms, missed_policy, created_at_ms, updated_at_ms
                     FROM schedules WHERE bot_id = ?1
                     ORDER BY created_at_ms, schedule_id LIMIT ?2",
                )?;
                statement
                    .query_map(rusqlite::params![bot_id.to_string(), limit], map_schedule)?
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(StoreError::from_sqlite)
            }
            None => {
                let mut statement = self.connection().prepare(
                    "SELECT schedule_id, bot_id, name, cron, timezone, payload_json, payload_hash,
                         state, next_fire_at_ms, last_fire_at_ms, missed_policy, created_at_ms, updated_at_ms
                     FROM schedules
                     ORDER BY created_at_ms, schedule_id LIMIT ?1",
                )?;
                statement
                    .query_map([limit], map_schedule)?
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(StoreError::from_sqlite)
            }
        }
    }

    pub fn set_schedule_state(
        &mut self,
        command: SetScheduleState,
    ) -> Result<ScheduleRecord, StoreError> {
        validate_timestamp(command.updated_at_ms, "updated_at_ms")?;
        let transaction = self.transaction()?;
        let current = get_schedule(&transaction, command.schedule_id)?;
        if current.state != command.expected_state {
            return Err(StoreError::Conflict("schedule changed state".to_owned()));
        }
        if command.updated_at_ms < current.updated_at_ms {
            return Err(StoreError::InvalidValue(
                "update goes back in time".to_owned(),
            ));
        }
        transaction.execute(
            "UPDATE schedules SET state = ?2, updated_at_ms = ?3 WHERE schedule_id = ?1",
            rusqlite::params![
                command.schedule_id.to_string(),
                state_text(command.state),
                command.updated_at_ms
            ],
        )?;
        let schedule = get_schedule(&transaction, command.schedule_id)?;
        transaction.commit()?;
        Ok(schedule)
    }

    pub fn mark_schedule_fired(
        &mut self,
        command: MarkScheduleFired,
    ) -> Result<ScheduleRecord, StoreError> {
        validate_timestamp(command.fired_at_ms, "fired_at_ms")?;
        if let Some(next_fire_at_ms) = command.next_fire_at_ms {
            validate_timestamp(next_fire_at_ms, "next_fire_at_ms")?;
        }
        let transaction = self.transaction()?;
        let changed = transaction.execute(
            "UPDATE schedules SET last_fire_at_ms = ?3, next_fire_at_ms = ?4, updated_at_ms = ?3
             WHERE schedule_id = ?1 AND state = 'enabled' AND next_fire_at_ms = ?2",
            rusqlite::params![
                command.schedule_id.to_string(),
                command.expected_next_fire_at_ms,
                command.fired_at_ms,
                command.next_fire_at_ms
            ],
        )?;
        if changed != 1 {
            return Err(StoreError::Conflict(
                "schedule already fired or changed".to_owned(),
            ));
        }
        let schedule = get_schedule(&transaction, command.schedule_id)?;
        transaction.commit()?;
        Ok(schedule)
    }
}
