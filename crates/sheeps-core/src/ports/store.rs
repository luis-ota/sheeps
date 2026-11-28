//! Transactional store port. Dropping without `commit` rolls back.

use crate::error::DomainResult;
use crate::events::DomainEvent;
use crate::ids::{ApprovalId, AttemptId, BotId, MemoryId, RunId, ScheduleId};
use crate::model::{Approval, Artifact, Attempt, Bot, IdempotencyKey, Memory, Run, Schedule};

/// Source of explicit transactions.
pub trait StorePort {
    /// Opens a transaction. No runtime call should happen inside it.
    fn transaction(&mut self) -> DomainResult<Box<dyn StoreTx + '_>>;
}

/// Load-modify-save transaction with an event outbox in the same commit.
pub trait StoreTx {
    /// Loads a bot.
    fn load_bot(&mut self, id: BotId) -> DomainResult<Option<Bot>>;
    /// Saves a bot.
    fn save_bot(&mut self, bot: &Bot) -> DomainResult<()>;

    /// Loads a run.
    fn load_run(&mut self, id: RunId) -> DomainResult<Option<Run>>;
    /// Finds a run by the bot's idempotency key.
    fn find_run_by_idempotency(
        &mut self,
        bot_id: BotId,
        key: &IdempotencyKey,
    ) -> DomainResult<Option<RunId>>;
    /// Returns the bot's active run, if any.
    fn active_run_for_bot(&mut self, bot_id: BotId) -> DomainResult<Option<RunId>>;
    /// Saves a run.
    fn save_run(&mut self, run: &Run) -> DomainResult<()>;

    /// Loads an attempt.
    fn load_attempt(&mut self, id: AttemptId) -> DomainResult<Option<Attempt>>;
    /// Saves an attempt.
    fn save_attempt(&mut self, attempt: &Attempt) -> DomainResult<()>;

    /// Loads an approval.
    fn load_approval(&mut self, id: ApprovalId) -> DomainResult<Option<Approval>>;
    /// Saves an approval.
    fn save_approval(&mut self, approval: &Approval) -> DomainResult<()>;

    /// Saves an artifact.
    fn save_artifact(&mut self, artifact: &Artifact) -> DomainResult<()>;
    /// Loads a memory.
    fn load_memory(&mut self, id: MemoryId) -> DomainResult<Option<Memory>>;
    /// Saves a memory.
    fn save_memory(&mut self, memory: &Memory) -> DomainResult<()>;
    /// Loads a schedule.
    fn load_schedule(&mut self, id: ScheduleId) -> DomainResult<Option<Schedule>>;
    /// Saves a schedule.
    fn save_schedule(&mut self, schedule: &Schedule) -> DomainResult<()>;

    /// Appends facts to the transactional outbox.
    fn append_events(&mut self, events: &[DomainEvent]) -> DomainResult<()>;
    /// Commits the transaction and its events atomically.
    fn commit(self: Box<Self>) -> DomainResult<()>;
}
