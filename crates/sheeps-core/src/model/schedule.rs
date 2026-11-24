//! Schedule: gatilho manual ou cron com timezone explícita.
//!
//! Cálculo de cron e ocorrências ficam no scheduler externo; o domínio recebe
//! `due_at` já calculado e decide apenas semântica do MVP.

use serde::{Deserialize, Serialize};

use crate::error::{ConflictCode, DomainError, DomainResult};
use crate::events::{DomainEvent, EventMeta, EventPayload, ScheduleOutcome};
use crate::ids::{BotId, ScheduleId};
use crate::model::OccurrenceKey;
use crate::time::Timestamp;

/// Política para ocorrências perdidas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MissedPolicy {
    /// Registra e ignora ocorrências perdidas.
    Skip,
    /// Cria no máximo um run para a última ocorrência perdida.
    RunOnce,
}

/// Gatilho do schedule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "data")]
pub enum ScheduleTrigger {
    /// Criação manual de run.
    Manual,
    /// Expressão cron e timezone IANA obrigatórias.
    Cron(CronSpec),
}

/// Especificação de cron; parsing fica fora do core.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CronSpec {
    /// Expressão cron.
    pub expression: String,
    /// Timezone IANA explícita.
    pub timezone: String,
}

impl CronSpec {
    /// Valida presença, tamanho e forma básica. Não calcula datas.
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

/// Template de tarefa de um schedule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunTemplate {
    /// Tarefa a criar.
    pub task: String,
    /// Critérios de aceite.
    pub acceptance_criteria: Vec<String>,
}

impl RunTemplate {
    /// Valida o template.
    pub fn new(task: String, acceptance_criteria: Vec<String>) -> DomainResult<Self> {
        crate::model::run::Run::validate_task(&task, &acceptance_criteria)?;
        Ok(Self {
            task,
            acceptance_criteria,
        })
    }

    /// Valida um registro reidratado.
    pub fn validate(&self) -> DomainResult<()> {
        crate::model::run::Run::validate_task(&self.task, &self.acceptance_criteria)
    }
}

/// Estado do schedule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleState {
    /// Pode disparar.
    Enabled,
    /// Não dispara, mas pode voltar.
    Paused,
    /// Estado terminal.
    Archived,
}

/// Gatilho recorrente ou eventual de runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Schedule {
    /// ID do schedule.
    pub id: ScheduleId,
    /// Bot dono.
    pub bot_id: BotId,
    /// Nome.
    pub name: String,
    /// Gatilho.
    pub trigger: ScheduleTrigger,
    /// Template do run.
    pub task_template: RunTemplate,
    /// Política de ocorrências perdidas.
    pub missed_policy: MissedPolicy,
    /// Estado.
    pub state: ScheduleState,
    /// Próxima ocorrência calculada externamente.
    pub next_fire_at: Option<Timestamp>,
    /// Última ocorrência registrada.
    pub last_fired_at: Option<Timestamp>,
    /// Criação.
    pub created_at: Timestamp,
}

impl Schedule {
    /// Cria um schedule habilitado.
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

    /// Valida um schedule reidratado.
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

    /// Verifica se pode processar uma ocorrência e qual seria o resultado.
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
            MissedPolicy::RunOnce => ScheduleOutcome::Fire,
        })
    }

    /// Registra uma ocorrência processada e emite o fato correspondente.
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

    /// Pausa o schedule.
    pub fn pause(&mut self, meta: EventMeta) -> DomainResult<Option<DomainEvent>> {
        self.change_state(ScheduleState::Paused, meta)
    }

    /// Reativa um schedule pausado.
    pub fn resume(&mut self, meta: EventMeta) -> DomainResult<Option<DomainEvent>> {
        self.change_state(ScheduleState::Enabled, meta)
    }

    /// Arquiva de forma terminal.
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

/// Gatilho de criação de um run, usado também em eventos.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "data")]
pub enum RunTrigger {
    /// Comando manual.
    Manual,
    /// Ocorrência de schedule.
    Schedule {
        /// Schedule que gerou o run.
        schedule_id: ScheduleId,
        /// Ocorrência que gerou o run.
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
            "rotina".into(),
            ScheduleTrigger::Cron(CronSpec::new("0 9 * * *", "America/Sao_Paulo").unwrap()),
            RunTemplate::new("Tarefa da rotina".into(), vec!["Critério".into()]).unwrap(),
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
    fn cron_sem_timezone_e_rejeitado() {
        assert!(CronSpec::new("0 9 * * *", "").is_err());
        assert!(CronSpec::new("", "America/Sao_Paulo").is_err());
        assert!(CronSpec::new("0 9 * * *", "America/Sao Paulo").is_err());
    }

    #[test]
    fn schedule_pausado_nao_dispara_e_arquivado_e_terminal() {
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
    fn schedule_nao_sobrepoe_run_ativo_ou_ocorrencia() {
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
    fn mesma_ocorrencia_nao_cria_dois_runs() {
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
    fn skip_e_run_once_definem_resultado() {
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
}
