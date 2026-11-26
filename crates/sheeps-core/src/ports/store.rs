//! Porta transacional do store. O drop sem `commit` faz rollback.

use crate::error::DomainResult;
use crate::events::DomainEvent;
use crate::ids::{ApprovalId, AttemptId, BotId, MemoryId, RunId, ScheduleId};
use crate::model::{Approval, Artifact, Attempt, Bot, IdempotencyKey, Memory, Run, Schedule};

/// Origem de transações explícitas.
pub trait StorePort {
    /// Abre uma transação. Nenhuma chamada de runtime deve ocorrer dentro dela.
    fn transaction(&mut self) -> DomainResult<Box<dyn StoreTx + '_>>;
}

/// Transação load-modify-save com outbox de eventos na mesma confirmação.
pub trait StoreTx {
    /// Carrega um bot.
    fn load_bot(&mut self, id: BotId) -> DomainResult<Option<Bot>>;
    /// Salva um bot.
    fn save_bot(&mut self, bot: &Bot) -> DomainResult<()>;

    /// Carrega um run.
    fn load_run(&mut self, id: RunId) -> DomainResult<Option<Run>>;
    /// Busca um run pela chave de idempotência do bot.
    fn find_run_by_idempotency(
        &mut self,
        bot_id: BotId,
        key: &IdempotencyKey,
    ) -> DomainResult<Option<RunId>>;
    /// Retorna o run ativo do bot, se houver.
    fn active_run_for_bot(&mut self, bot_id: BotId) -> DomainResult<Option<RunId>>;
    /// Salva um run.
    fn save_run(&mut self, run: &Run) -> DomainResult<()>;

    /// Carrega um attempt.
    fn load_attempt(&mut self, id: AttemptId) -> DomainResult<Option<Attempt>>;
    /// Salva um attempt.
    fn save_attempt(&mut self, attempt: &Attempt) -> DomainResult<()>;

    /// Carrega uma aprovação.
    fn load_approval(&mut self, id: ApprovalId) -> DomainResult<Option<Approval>>;
    /// Salva uma aprovação.
    fn save_approval(&mut self, approval: &Approval) -> DomainResult<()>;

    /// Salva um artefato.
    fn save_artifact(&mut self, artifact: &Artifact) -> DomainResult<()>;
    /// Carrega uma memória.
    fn load_memory(&mut self, id: MemoryId) -> DomainResult<Option<Memory>>;
    /// Salva uma memória.
    fn save_memory(&mut self, memory: &Memory) -> DomainResult<()>;
    /// Carrega um schedule.
    fn load_schedule(&mut self, id: ScheduleId) -> DomainResult<Option<Schedule>>;
    /// Salva um schedule.
    fn save_schedule(&mut self, schedule: &Schedule) -> DomainResult<()>;

    /// Acrescenta fatos à outbox transacional.
    fn append_events(&mut self, events: &[DomainEvent]) -> DomainResult<()>;
    /// Confirma a transação e seus eventos atomicamente.
    fn commit(self: Box<Self>) -> DomainResult<()>;
}
