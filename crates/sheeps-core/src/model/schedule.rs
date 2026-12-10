//! Schedule: manual trigger or cron with an explicit timezone.
//!
//! Cron calculation and occurrences live in the external scheduler; the domain receives
//! an already computed `due_at` and only decides the MVP semantics.

use serde::{Deserialize, Serialize};

use crate::error::{ConflictCode, DomainError, DomainResult};
use crate::events::{DomainEvent, EventMeta, EventPayload, ScheduleOutcome};
use crate::ids::{BotId, ScheduleId};
use crate::model::OccurrenceKey;
use crate::time::Timestamp;

/// Policy for missed occurrences.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MissedPolicy {
    /// Records and ignores missed occurrences.
    Skip,
    /// Creates at most one run for the last missed occurrence.
    #[serde(alias = "run_once")]
    FireOnce,
    /// Dispatches each missed occurrence in chronological order (bounded by scheduler policy).
    Backfill,
}

impl MissedPolicy {
    /// Backwards-compatible alias for [`MissedPolicy::FireOnce`].
    #[allow(non_upper_case_globals)]
    pub const RunOnce: Self = Self::FireOnce;
}

/// Schedule trigger.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "data")]
pub enum ScheduleTrigger {
    /// Manual run creation.
    Manual,
    /// Cron expression and IANA timezone are required.
    Cron(CronSpec),
}

/// Cron specification; parsing lives outside the core.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CronSpec {
    /// Cron expression.
    pub expression: String,
    /// Explicit IANA timezone.
    pub timezone: String,
}

impl CronSpec {
    /// Validates presence, size and basic shape. Does not compute dates.
    pub fn new(expression: impl Into<String>, timezone: impl Into<String>) -> DomainResult<Self> {
        let expression = expression.into();
        let timezone = timezone.into();
        if expression.trim().is_empty()
            || expression.len() > 128
            || expression.chars().any(char::is_control)
        {
            return Err(DomainError::invalid_value("cron_expression"));
        }
        let valid_timezone = !timezone.trim().is_empty()
            && timezone.len() <= 64
            && timezone.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'/' | b'-' | b'+')
            });
        if !valid_timezone {
            return Err(DomainError::invalid_value("cron_timezone"));
        }
        Ok(Self {
            expression,
            timezone,
        })
    }
}

/// Task template of a schedule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunTemplate {
    /// Task to create.
    pub task: String,
    /// Acceptance criteria.
    pub acceptance_criteria: Vec<String>,
}

impl RunTemplate {
    /// Validates the template.
    pub fn new(task: String, acceptance_criteria: Vec<String>) -> DomainResult<Self> {
        crate::model::run::Run::validate_task(&task, &acceptance_criteria)?;
        Ok(Self {
            task,
            acceptance_criteria,
        })
    }

    /// Validates a rehydrated record.
    pub fn validate(&self) -> DomainResult<()> {
        crate::model::run::Run::validate_task(&self.task, &self.acceptance_criteria)
    }
}

/// Schedule state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleState {
    /// May fire.
    Enabled,
    /// Does not fire, but can come back.
    Paused,
    /// Terminal state.
    Archived,
}

/// Recurring or occasional trigger of runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Schedule {
    /// ID do schedule.
    pub id: ScheduleId,
    /// Owning bot.
    pub bot_id: BotId,
    /// Name.
    pub name: String,
    /// Trigger.
    pub trigger: ScheduleTrigger,
    /// Run template.
    pub task_template: RunTemplate,
    /// Policy for missed occurrences.
    pub missed_policy: MissedPolicy,
    /// State.
    pub state: ScheduleState,
    /// Next occurrence calculated externally.
    pub next_fire_at: Option<Timestamp>,
    /// Last recorded occurrence.
    pub last_fired_at: Option<Timestamp>,
    /// Creation.
    pub created_at: Timestamp,
}

impl Schedule {
    /// Creates an enabled schedule.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: ScheduleId,
        bot_id: BotId,
        name: String,
        trigger: ScheduleTrigger,
        task_template: RunTemplate,
        missed_policy: MissedPolicy,
        next_fire_at: Option<Timestamp>,
        created_at: Timestamp,
        meta: EventMeta,
    ) -> DomainResult<(Self, DomainEvent)> {
        crate::model::validate_nonempty("schedule_name", &name, 256)?;
        if let ScheduleTrigger::Cron(cron) = &trigger {
            if cron.timezone.trim().is_empty() {
                return Err(DomainError::invalid_value("cron_timezone"));
            }
        }
        task_template.validate()?;
        let schedule = Self {
            id,
            bot_id,
            name,
            trigger,
            task_template,
            missed_policy,
            state: ScheduleState::Enabled,
            next_fire_at,
            last_fired_at: None,
            created_at,
        };
        let event = DomainEvent::new(
            EventPayload::ScheduleCreated {
                schedule_id: schedule.id,
            },
            bot_id,
            meta,
        )
        .with_policy(crate::policy::PolicyVersion::new(1));
        Ok((schedule, event))
    }

    /// Validates a rehydrated schedule.
    pub fn validate(&self) -> DomainResult<()> {
        crate::model::validate_nonempty("schedule_name", &self.name, 256)?;
        self.task_template.validate()?;
        if self.created_at.as_millis() == 0 {
            return Err(DomainError::invalid_value("created_at"));
        }
        if let Some(last_fired_at) = self.last_fired_at {
            if last_fired_at < self.created_at {
                return Err(DomainError::invalid_value("last_fired_at"));
            }
        }
        Ok(())
    }

    /// Checks whether an occurrence can be processed and what the result would be.
    pub fn plan_occurrence(
        &self,
        occurrence: OccurrenceKey,
        now: Timestamp,
        bot_has_active_run: bool,
    ) -> DomainResult<ScheduleOutcome> {
        self.validate()?;
        if self.state != ScheduleState::Enabled {
            return Err(DomainError::invalid_transition(
                "schedule", self.state, "fired",
            ));
        }
        if occurrence.scheduled_for > now {
            return Err(DomainError::invalid_value("scheduled_for"));
        }
        if self
            .last_fired_at
            .is_some_and(|last_fired_at| occurrence.scheduled_for <= last_fired_at)
        {
            return Err(DomainError::Conflict(ConflictCode::ScheduleOverlap));
        }
        if bot_has_active_run {
            return Err(DomainError::Conflict(ConflictCode::BotBusy));
        }
        Ok(match self.missed_policy {
            MissedPolicy::Skip => ScheduleOutcome::Skip,
            MissedPolicy::FireOnce | MissedPolicy::Backfill => ScheduleOutcome::Fire,
        })
    }

    /// Records a processed occurrence and emits the corresponding fact.
    pub fn record_occurrence(
        &mut self,
        occurrence: OccurrenceKey,
        outcome: ScheduleOutcome,
        next_fire_at: Option<Timestamp>,
        now: Timestamp,
        meta: EventMeta,
    ) -> DomainResult<DomainEvent> {
        self.validate()?;
        if self.state != ScheduleState::Enabled {
            return Err(DomainError::invalid_transition(
                "schedule", self.state, "fired",
            ));
        }
        if occurrence.scheduled_for > now {
            return Err(DomainError::invalid_value("scheduled_for"));
        }
        if self
            .last_fired_at
            .is_some_and(|last_fired_at| occurrence.scheduled_for <= last_fired_at)
        {
            return Err(DomainError::Conflict(ConflictCode::ScheduleOverlap));
        }
        self.last_fired_at = Some(now.max(occurrence.scheduled_for));
        self.next_fire_at = next_fire_at;
        Ok(DomainEvent::new(
            EventPayload::ScheduleFired {
                occurrence,
                outcome,
            },
            self.bot_id,
            meta,
        ))
    }

    /// Pauses the schedule.
    pub fn pause(&mut self, meta: EventMeta) -> DomainResult<Option<DomainEvent>> {
        self.change_state(ScheduleState::Paused, meta)
    }

    /// Reactivates a paused schedule.
    pub fn resume(&mut self, meta: EventMeta) -> DomainResult<Option<DomainEvent>> {
        self.change_state(ScheduleState::Enabled, meta)
    }

    /// Archives terminally.
    pub fn archive(&mut self, meta: EventMeta) -> DomainResult<Option<DomainEvent>> {
        self.change_state(ScheduleState::Archived, meta)
    }

    fn change_state(
        &mut self,
        to: ScheduleState,
        meta: EventMeta,
    ) -> DomainResult<Option<DomainEvent>> {
        self.validate()?;
        if self.state == to {
            return Ok(None);
        }
        if self.state == ScheduleState::Archived {
            return Err(DomainError::invalid_transition("schedule", self.state, to));
        }
        let from = self.state;
        self.state = to;
        Ok(Some(DomainEvent::new(
            EventPayload::ScheduleStateChanged {
                schedule_id: self.id,
                from,
                to,
            },
            self.bot_id,
            meta,
        )))
    }
}

/// Trigger that creates a run, also used in events.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "data")]
pub enum RunTrigger {
    /// Manual command.
    Manual,
    /// Schedule occurrence.
    Schedule {
        /// Schedule that generated the run.
        schedule_id: ScheduleId,
        /// Occurrence that generated the run.
        scheduled_for: Timestamp,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::{CorrelationId, EventId};
    use ulid::Ulid;

    fn cron() -> Schedule {
        Schedule::new(
            ScheduleId::from(Ulid::from_parts(1, 1)),
            BotId::from(Ulid::from_parts(1, 2)),
            "routine".into(),
            ScheduleTrigger::Cron(CronSpec::new("0 9 * * *", "America/Sao_Paulo").unwrap()),
            RunTemplate::new("Routine task".into(), vec!["Criterion".into()]).unwrap(),
            MissedPolicy::Skip,
            None,
            Timestamp::from_millis(1),
            meta(1),
        )
        .unwrap()
        .0
    }

    fn meta(now: u64) -> EventMeta {
        EventMeta {
            event_id: EventId::from(Ulid::from_parts(1, now.into())),
            occurred_at: Timestamp::from_millis(now),
            correlation_id: CorrelationId::from(Ulid::from_parts(1, (now + 1).into())),
        }
    }

    fn occurrence(schedule: &Schedule, at: u64) -> OccurrenceKey {
        OccurrenceKey {
            schedule_id: schedule.id,
            scheduled_for: Timestamp::from_millis(at),
        }
    }

    #[test]
    fn cron_without_timezone_is_rejected() {
        assert!(CronSpec::new("0 9 * * *", "").is_err());
        assert!(CronSpec::new("", "America/Sao_Paulo").is_err());
        assert!(CronSpec::new("0 9 * * *", "America/Sao Paulo").is_err());
    }

    #[test]
    fn paused_schedule_does_not_fire_and_archived_is_terminal() {
        let mut value = cron();
        let key = occurrence(&value, 10);
        assert_eq!(
            value
                .plan_occurrence(key, Timestamp::from_millis(11), false)
                .unwrap(),
            ScheduleOutcome::Skip
        );
        value.pause(meta(2)).unwrap();
        assert!(
            value
                .plan_occurrence(key, Timestamp::from_millis(11), false)
                .is_err()
        );
        value.resume(meta(3)).unwrap();
        value.archive(meta(4)).unwrap();
        assert!(value.archive(meta(5)).unwrap().is_none());
        assert!(
            value
                .plan_occurrence(key, Timestamp::from_millis(11), false)
                .is_err()
        );
    }

    #[test]
    fn schedule_does_not_overlap_active_run_or_occurrence() {
        let value = cron();
        let key = occurrence(&value, 10);
        assert_eq!(
            value
                .plan_occurrence(key, Timestamp::from_millis(11), true)
                .unwrap_err(),
            DomainError::Conflict(ConflictCode::BotBusy)
        );
        assert_eq!(
            value
                .plan_occurrence(key, Timestamp::from_millis(11), false)
                .unwrap(),
            ScheduleOutcome::Skip
        );
        let mut firing = cron();
        firing
            .record_occurrence(
                key,
                ScheduleOutcome::Fire,
                None,
                Timestamp::from_millis(11),
                meta(11),
            )
            .unwrap();
        assert!(
            firing
                .record_occurrence(
                    key,
                    ScheduleOutcome::Fire,
                    None,
                    Timestamp::from_millis(12),
                    meta(12)
                )
                .is_err()
        );
    }

    #[test]
    fn same_occurrence_does_not_create_two_runs() {
        let mut value = cron();
        let key = occurrence(&value, 10);
        value
            .record_occurrence(
                key,
                ScheduleOutcome::Fire,
                None,
                Timestamp::from_millis(10),
                meta(10),
            )
            .unwrap();
        assert_eq!(
            value
                .plan_occurrence(key, Timestamp::from_millis(11), false)
                .unwrap_err(),
            DomainError::Conflict(ConflictCode::ScheduleOverlap)
        );
    }

    #[test]
    fn skip_and_run_once_define_result() {
        let skip = cron();
        let skip_key = occurrence(&skip, 10);
        assert_eq!(
            skip.plan_occurrence(skip_key, Timestamp::from_millis(11), false)
                .unwrap(),
            ScheduleOutcome::Skip
        );
        let mut run_once = cron();
        run_once.missed_policy = MissedPolicy::RunOnce;
        let key = occurrence(&run_once, 10);
        assert_eq!(
            run_once
                .plan_occurrence(key, Timestamp::from_millis(11), false)
                .unwrap(),
            ScheduleOutcome::Fire
        );
        run_once
            .record_occurrence(
                key,
                ScheduleOutcome::Fire,
                None,
                Timestamp::from_millis(11),
                meta(11),
            )
            .unwrap();
    }

    #[test]
    fn missed_policy_aligns_with_store_and_aliases_run_once() {
        assert_eq!(MissedPolicy::RunOnce, MissedPolicy::FireOnce);
        assert_eq!(
            serde_json::from_str::<MissedPolicy>("\"run_once\"").unwrap(),
            MissedPolicy::FireOnce
        );
        assert_eq!(
            serde_json::from_str::<MissedPolicy>("\"fire_once\"").unwrap(),
            MissedPolicy::FireOnce
        );
        assert_eq!(
            serde_json::from_str::<MissedPolicy>("\"backfill\"").unwrap(),
            MissedPolicy::Backfill
        );
        assert_eq!(
            serde_json::to_string(&MissedPolicy::FireOnce).unwrap(),
            "\"fire_once\""
        );
        assert_eq!(
            serde_json::to_string(&MissedPolicy::Backfill).unwrap(),
            "\"backfill\""
        );

        let mut backfill = cron();
        backfill.missed_policy = MissedPolicy::Backfill;
        let key = occurrence(&backfill, 10);
        assert_eq!(
            backfill
                .plan_occurrence(key, Timestamp::from_millis(11), false)
                .unwrap(),
            ScheduleOutcome::Fire
        );
    }
}
