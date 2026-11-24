//! Attempt: uma execução do run. O MVP cria exatamente um attempt por run.

use serde::{Deserialize, Serialize};

use crate::error::{DomainError, DomainResult};
use crate::events::{DomainEvent, EventMeta, EventPayload};
use crate::ids::{AttemptId, RunId};
use crate::ports::runtime::TerminalRef;
use crate::time::Timestamp;

/// Estado do attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttemptState {
    /// Criado, aguardando binding e início.
    Starting,
    /// Terminal em execução.
    Running,
    /// Execução encerrada.
    Finished,
    /// Estado desconhecido após perda de observação.
    Unknown,
}

impl AttemptState {
    /// Retorna se o estado é terminal.
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Finished)
    }
}

/// Motivo estruturado de término do attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "data")]
pub enum FinishReason {
    /// Processo encerrou com um código.
    Exited(i32),
    /// Parada solicitada.
    Stopped,
    /// Runtime foi perdido.
    RuntimeLost,
}

/// Tentativa de execução vinculada a um terminal do runtime.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Attempt {
    /// ID do attempt.
    pub id: AttemptId,
    /// Run dono.
    pub run_id: RunId,
    /// Número sequencial; sempre 1 no MVP.
    pub number: u8,
    /// Estado atual.
    pub state: AttemptState,
    /// Último estado conhecido antes de `Unknown`.
    pub state_before_unknown: Option<AttemptState>,
    /// Binding imutável depois de definido.
    pub terminal: Option<TerminalRef>,
    /// Instante de criação.
    pub created_at: Timestamp,
    /// Instante de início.
    pub started_at: Option<Timestamp>,
    /// Instante de término.
    pub finished_at: Option<Timestamp>,
    /// Motivo de término.
    pub finish_reason: Option<FinishReason>,
}

impl Attempt {
    /// Cria o attempt número 1.
    pub fn new(id: AttemptId, run_id: RunId, created_at: Timestamp) -> Self {
        Self {
            id,
            run_id,
            number: 1,
            state: AttemptState::Starting,
            state_before_unknown: None,
            terminal: None,
            created_at,
            started_at: None,
            finished_at: None,
            finish_reason: None,
        }
    }

    /// Valida um attempt reidratado.
    pub fn validate(&self) -> DomainResult<()> {
        if self.number != 1 {
            return Err(DomainError::invariant("MVP permite apenas attempt 1"));
        }
        match self.state {
            AttemptState::Starting => {
                if self.started_at.is_some()
                    || self.finished_at.is_some()
                    || self.finish_reason.is_some()
                {
                    return Err(DomainError::invariant("attempt Starting inconsistente"));
                }
            }
            AttemptState::Running => {
                if self.terminal.is_none()
                    || self.started_at.is_none()
                    || self.finished_at.is_some()
                    || self.finish_reason.is_some()
                {
                    return Err(DomainError::invariant("attempt Running inconsistente"));
                }
            }
            AttemptState::Finished => {
                if self.terminal.is_none()
                    || self.started_at.is_none()
                    || self.finished_at.is_none()
                    || self.finish_reason.is_none()
                {
                    return Err(DomainError::invariant("attempt Finished inconsistente"));
                }
            }
            AttemptState::Unknown => {
                if !matches!(
                    self.state_before_unknown,
                    Some(AttemptState::Starting | AttemptState::Running)
                ) || self.finished_at.is_some()
                    || self.finish_reason.is_some()
                {
                    return Err(DomainError::invariant("attempt Unknown inconsistente"));
                }
            }
        }
        if self
            .started_at
            .is_some_and(|started_at| started_at < self.created_at)
            || self
                .finished_at
                .is_some_and(|finished_at| finished_at < self.created_at)
        {
            return Err(DomainError::invalid_value("attempt_timestamp"));
        }
        Ok(())
    }

    /// Vincula o terminal retornado pelo runtime. Uma segunda ligação ao mesmo
    /// terminal é idempotente; trocar de terminal é proibido.
    pub fn bind_terminal(&mut self, terminal: TerminalRef) -> DomainResult<bool> {
        self.validate()?;
        if self.state == AttemptState::Finished {
            return Err(DomainError::invalid_transition(
                "attempt",
                self.state,
                "bind_terminal",
            ));
        }
        match &self.terminal {
            Some(existing) if existing == &terminal => Ok(false),
            Some(_) => Err(DomainError::invariant("terminal do attempt é imutável")),
            None => {
                self.terminal = Some(terminal);
                Ok(true)
            }
        }
    }

    /// Confirma o início após o binding.
    pub fn start(
        &mut self,
        bot_id: crate::ids::BotId,
        now: Timestamp,
        meta: EventMeta,
    ) -> DomainResult<DomainEvent> {
        self.validate()?;
        if self.state != AttemptState::Starting || self.terminal.is_none() {
            return Err(DomainError::invalid_transition(
                "attempt", self.state, "running",
            ));
        }
        if now < self.created_at {
            return Err(DomainError::invalid_value("started_at"));
        }
        self.state = AttemptState::Running;
        self.started_at = Some(now);
        Ok(DomainEvent::new(
            EventPayload::AttemptStarted {
                attempt_id: self.id,
                number: self.number,
            },
            bot_id,
            meta,
        )
        .for_run(self.run_id)
        .for_attempt(self.id))
    }

    /// Termina o attempt. O resultado não decide sucesso do run.
    pub fn finish(
        &mut self,
        bot_id: crate::ids::BotId,
        reason: FinishReason,
        now: Timestamp,
        meta: EventMeta,
    ) -> DomainResult<DomainEvent> {
        self.validate()?;
        if self.state != AttemptState::Running {
            return Err(DomainError::invalid_transition(
                "attempt", self.state, "finished",
            ));
        }
        if now < self.started_at.expect("attempt em execução tem início") {
            return Err(DomainError::invalid_value("finished_at"));
        }
        self.state = AttemptState::Finished;
        self.finished_at = Some(now);
        self.finish_reason = Some(reason);
        Ok(DomainEvent::new(
            EventPayload::AttemptFinished {
                attempt_id: self.id,
                finish_reason: reason,
            },
            bot_id,
            meta,
        )
        .for_run(self.run_id)
        .for_attempt(self.id))
    }

    /// Registra perda de observação sem inventar um término.
    pub fn mark_unknown(&mut self) -> DomainResult<()> {
        self.validate()?;
        if matches!(self.state, AttemptState::Starting | AttemptState::Running) {
            self.state_before_unknown = Some(self.state);
            self.state = AttemptState::Unknown;
        }
        Ok(())
    }

    /// Restaura o último estado conhecido após observação autoritativa.
    pub fn resolve_unknown(&mut self, observed: AttemptState) -> DomainResult<()> {
        self.validate()?;
        if self.state != AttemptState::Unknown {
            return Ok(());
        }
        if !matches!(observed, AttemptState::Starting | AttemptState::Running) {
            return Err(DomainError::invalid_transition(
                "attempt", self.state, observed,
            ));
        }
        self.state = observed;
        self.state_before_unknown = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::{BotId, CorrelationId, EventId};
    use ulid::Ulid;

    fn meta(now: u64) -> EventMeta {
        EventMeta {
            event_id: EventId::from(Ulid::from_parts(1, now.into())),
            occurred_at: Timestamp::from_millis(now),
            correlation_id: CorrelationId::from(Ulid::from_parts(1, (now + 1).into())),
        }
    }

    fn terminal() -> TerminalRef {
        TerminalRef::new("term-1", None).unwrap()
    }

    #[test]
    fn attempt_exige_binding_antes_de_iniciar() {
        let run = RunId::from(Ulid::from_parts(1, 1));
        let mut attempt = Attempt::new(
            AttemptId::from(Ulid::from_parts(1, 2)),
            run,
            Timestamp::from_millis(1),
        );
        let bot = BotId::from(Ulid::from_parts(1, 3));
        assert!(
            attempt
                .start(bot, Timestamp::from_millis(2), meta(2))
                .is_err()
        );
        assert!(attempt.bind_terminal(terminal()).unwrap());
        let event = attempt
            .start(bot, Timestamp::from_millis(2), meta(2))
            .unwrap();
        assert_eq!(event.bot_id, bot);
        assert_eq!(attempt.state, AttemptState::Running);
    }

    #[test]
    fn terminal_nao_pode_ser_trocado() {
        let mut attempt = Attempt::new(
            AttemptId::from(Ulid::from_parts(1, 1)),
            RunId::from(Ulid::from_parts(1, 2)),
            Timestamp::from_millis(1),
        );
        attempt.bind_terminal(terminal()).unwrap();
        assert!(
            attempt
                .bind_terminal(TerminalRef::new("term-2", None).unwrap())
                .is_err()
        );
    }

    #[test]
    fn unknown_volta_ao_ultimo_estado_conhecido() {
        let mut attempt = Attempt::new(
            AttemptId::from(Ulid::from_parts(1, 1)),
            RunId::from(Ulid::from_parts(1, 2)),
            Timestamp::from_millis(1),
        );
        attempt.bind_terminal(terminal()).unwrap();
        attempt
            .start(
                BotId::from(Ulid::from_parts(1, 3)),
                Timestamp::from_millis(2),
                meta(2),
            )
            .unwrap();
        attempt.mark_unknown().unwrap();
        assert_eq!(attempt.state, AttemptState::Unknown);
        assert_eq!(attempt.state_before_unknown, Some(AttemptState::Running));
        attempt.resolve_unknown(AttemptState::Running).unwrap();
        assert_eq!(attempt.state, AttemptState::Running);
        assert_eq!(attempt.state_before_unknown, None);
    }

    #[test]
    fn finish_e_terminal_e_nao_implica_sucesso_do_run() {
        let mut attempt = Attempt::new(
            AttemptId::from(Ulid::from_parts(1, 1)),
            RunId::from(Ulid::from_parts(1, 2)),
            Timestamp::from_millis(1),
        );
        attempt.bind_terminal(terminal()).unwrap();
        attempt
            .start(
                BotId::from(Ulid::from_parts(1, 3)),
                Timestamp::from_millis(2),
                meta(2),
            )
            .unwrap();
        let event = attempt
            .finish(
                BotId::from(Ulid::from_parts(1, 3)),
                FinishReason::Exited(0),
                Timestamp::from_millis(3),
                meta(3),
            )
            .unwrap();
        assert_eq!(event.kind(), crate::events::EventKind::AttemptFinished);
        assert!(attempt.state.is_terminal());
        assert!(
            attempt
                .finish(
                    BotId::from(Ulid::from_parts(1, 3)),
                    FinishReason::Stopped,
                    Timestamp::from_millis(4),
                    meta(4),
                )
                .is_err()
        );
    }
}
