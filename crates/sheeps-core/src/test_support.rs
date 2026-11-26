//! Fakes determinísticos usados apenas pelos testes do core.

#![allow(dead_code)]

use std::cell::{RefCell, RefMut};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Mutex;

use ulid::Ulid;

use crate::chat::ids::{
    AuditId, ChatApprovalId, ChatEventId, GrantId, MessageId, PartId, QueueItemId, SessionId,
    TurnId,
};
use crate::error::{ConflictCode, DomainError, DomainResult};
use crate::events::DomainEvent;
use crate::ids::{
    ApprovalId, ArtifactId, AttemptId, BotId, CorrelationId, EventId, MemoryId, RunId, ScheduleId,
};
use crate::model::approval::Approval;
use crate::model::artifact::Artifact;
use crate::model::attempt::{Attempt, AttemptState};
use crate::model::bot::Bot;
use crate::model::memory::Memory;
use crate::model::run::Run;
use crate::model::schedule::Schedule;
use crate::model::{IdempotencyKey, OccurrenceKey};
use crate::ports::clock::Clock;
use crate::ports::ids::IdGenerator;
use crate::ports::runtime::{RuntimeObservation, RuntimePort, SpawnRequest, TerminalRef};
use crate::ports::store::{StorePort, StoreTx};
use crate::time::Timestamp;

/// Relógio fixo, avançado manualmente nos testes.
#[derive(Debug)]
pub struct FixedClock(RefCell<Timestamp>);

impl FixedClock {
    /// Cria o relógio.
    pub const fn new(now: Timestamp) -> Self {
        Self(RefCell::new(now))
    }

    /// Avança o relógio.
    pub fn advance(&self, millis: u64) {
        let next = self
            .0
            .borrow()
            .checked_add(millis)
            .expect("relógio de teste não deve dar overflow");
        *self.0.borrow_mut() = next;
    }

    /// Define o instante.
    pub fn set(&self, now: Timestamp) {
        *self.0.borrow_mut() = now;
    }
}

impl Clock for FixedClock {
    fn now(&self) -> Timestamp {
        *self.0.borrow()
    }
}

/// Gerador sequencial determinístico de ULIDs.
#[derive(Debug, Default)]
pub struct SequentialIdGenerator {
    next: u128,
}

impl SequentialIdGenerator {
    /// Cria o gerador.
    pub fn new() -> Self {
        Self::default()
    }

    fn next_id<T: From<Ulid>>(&mut self) -> DomainResult<T> {
        self.next = self
            .next
            .checked_add(1)
            .ok_or(DomainError::IdGenerationFailed)?;
        Ok(T::from(Ulid::from(self.next)))
    }
}

impl IdGenerator for SequentialIdGenerator {
    fn bot_id(&mut self) -> DomainResult<BotId> {
        self.next_id()
    }

    fn run_id(&mut self) -> DomainResult<RunId> {
        self.next_id()
    }

    fn attempt_id(&mut self) -> DomainResult<AttemptId> {
        self.next_id()
    }

    fn approval_id(&mut self) -> DomainResult<ApprovalId> {
        self.next_id()
    }

    fn artifact_id(&mut self) -> DomainResult<ArtifactId> {
        self.next_id()
    }

    fn memory_id(&mut self) -> DomainResult<MemoryId> {
        self.next_id()
    }

    fn schedule_id(&mut self) -> DomainResult<ScheduleId> {
        self.next_id()
    }

    fn event_id(&mut self) -> DomainResult<EventId> {
        self.next_id()
    }

    fn correlation_id(&mut self) -> DomainResult<CorrelationId> {
        self.next_id()
    }

    fn session_id(&mut self) -> DomainResult<SessionId> {
        self.next_id()
    }

    fn message_id(&mut self) -> DomainResult<MessageId> {
        self.next_id()
    }

    fn part_id(&mut self) -> DomainResult<PartId> {
        self.next_id()
    }

    fn turn_id(&mut self) -> DomainResult<TurnId> {
        self.next_id()
    }

    fn queue_item_id(&mut self) -> DomainResult<QueueItemId> {
        self.next_id()
    }

    fn chat_approval_id(&mut self) -> DomainResult<ChatApprovalId> {
        self.next_id()
    }

    fn grant_id(&mut self) -> DomainResult<GrantId> {
        self.next_id()
    }

    fn chat_event_id(&mut self) -> DomainResult<ChatEventId> {
        self.next_id()
    }

    fn audit_id(&mut self) -> DomainResult<AuditId> {
        self.next_id()
    }
}

/// Runtime scriptado com fila de terminais e observações.
#[derive(Debug, Default)]
pub struct ScriptedRuntime {
    /// Terminais devolvidos por `spawn`, em ordem.
    terminals: Mutex<VecDeque<TerminalRef>>,
    /// Observações devolvidas por `observe`, em ordem.
    observations: Mutex<VecDeque<RuntimeObservation>>,
    /// Chamadas registradas, sem conteúdo de input.
    pub calls: Mutex<Vec<&'static str>>,
}

impl ScriptedRuntime {
    /// Cria um runtime vazio.
    pub fn new() -> Self {
        Self::default()
    }

    /// Agenda um terminal para o próximo spawn.
    pub fn push_terminal(&self, terminal: TerminalRef) {
        self.terminals.lock().unwrap().push_back(terminal);
    }

    /// Agenda a próxima observação.
    pub fn push_observation(&self, observation: RuntimeObservation) {
        self.observations.lock().unwrap().push_back(observation);
    }

    /// Retorna a fila de chamadas sem clonar o mutex.
    pub fn call_count(&self) -> usize {
        self.calls.lock().unwrap().len()
    }
}

impl RuntimePort for ScriptedRuntime {
    fn spawn(&self, request: SpawnRequest) -> DomainResult<TerminalRef> {
        self.calls.lock().unwrap().push("spawn");
        let _ = request;
        self.terminals
            .lock()
            .unwrap()
            .pop_front()
            .ok_or(DomainError::RuntimeFailure {
                operation: "spawn",
                retryable: false,
            })
    }

    fn send(&self, _terminal: &TerminalRef, _input: &str) -> DomainResult<()> {
        self.calls.lock().unwrap().push("send");
        Ok(())
    }

    fn observe(&self, _terminal: &TerminalRef) -> DomainResult<RuntimeObservation> {
        self.calls.lock().unwrap().push("observe");
        self.observations
            .lock()
            .unwrap()
            .pop_front()
            .ok_or(DomainError::RuntimeFailure {
                operation: "observe",
                retryable: false,
            })
    }

    fn stop(&self, _terminal: &TerminalRef) -> DomainResult<()> {
        self.calls.lock().unwrap().push("stop");
        Ok(())
    }
}

#[derive(Debug, Default, Clone)]
struct StoreData {
    bots: BTreeMap<BotId, Bot>,
    runs: BTreeMap<RunId, Run>,
    idempotency: HashMap<(BotId, IdempotencyKey), RunId>,
    attempts: BTreeMap<AttemptId, Attempt>,
    approvals: BTreeMap<ApprovalId, Approval>,
    artifacts: BTreeMap<ArtifactId, Artifact>,
    memories: BTreeMap<MemoryId, Memory>,
    schedules: BTreeMap<ScheduleId, Schedule>,
    occurrences: BTreeSet<OccurrenceKey>,
    events: Vec<DomainEvent>,
}

/// Store em memória com as constraints do MVP e rollback por drop.
#[derive(Debug, Default, Clone)]
pub struct MemoryStore {
    shared: Rc<RefCell<StoreData>>,
}

impl MemoryStore {
    /// Cria um store vazio.
    pub fn new() -> Self {
        Self::default()
    }

    /// Semeia um bot diretamente para testes.
    pub fn seed_bot(&self, bot: Bot) {
        self.shared.borrow_mut().bots.insert(bot.id, bot);
    }

    /// Acessa um bot persistido.
    pub fn load_bot(&self, id: BotId) -> DomainResult<Option<Bot>> {
        Ok(self.shared.borrow().bots.get(&id).cloned())
    }

    /// Acessa um run persistido.
    pub fn load_run(&self, id: RunId) -> DomainResult<Option<Run>> {
        Ok(self.shared.borrow().runs.get(&id).cloned())
    }

    /// Retorna todos os runs persistidos.
    pub fn load_run_all(&self) -> Vec<Run> {
        self.shared.borrow().runs.values().cloned().collect()
    }

    /// Retorna eventos persistidos.
    pub fn events(&self) -> Vec<DomainEvent> {
        self.shared.borrow().events.clone()
    }

    /// Retorna runs ativos.
    pub fn active_runs(&self) -> Vec<RunId> {
        self.shared
            .borrow()
            .runs
            .values()
            .filter(|run| run.state.is_active())
            .map(|run| run.id)
            .collect()
    }

    /// Registra uma ocorrência de schedule para testes de unicidade.
    pub fn seed_occurrence(&self, occurrence: OccurrenceKey) -> bool {
        self.shared.borrow_mut().occurrences.insert(occurrence)
    }
}

impl StorePort for MemoryStore {
    fn transaction(&mut self) -> DomainResult<Box<dyn StoreTx + '_>> {
        let state = self.shared.borrow().clone();
        Ok(Box::new(MemoryTx {
            shared: Rc::clone(&self.shared),
            state: RefCell::new(Some(state)),
        }))
    }
}

struct MemoryTx {
    shared: Rc<RefCell<StoreData>>,
    state: RefCell<Option<StoreData>>,
}

impl MemoryTx {
    fn state(&mut self) -> RefMut<'_, StoreData> {
        RefMut::map(self.state.borrow_mut(), |state| {
            state
                .as_mut()
                .expect("transação foi confirmada ou descartada")
        })
    }
}

impl StoreTx for MemoryTx {
    fn load_bot(&mut self, id: BotId) -> DomainResult<Option<Bot>> {
        Ok(self.state().bots.get(&id).cloned())
    }

    fn save_bot(&mut self, bot: &Bot) -> DomainResult<()> {
        bot.validate()?;
        self.state().bots.insert(bot.id, bot.clone());
        Ok(())
    }

    fn load_run(&mut self, id: RunId) -> DomainResult<Option<Run>> {
        Ok(self.state().runs.get(&id).cloned())
    }

    fn find_run_by_idempotency(
        &mut self,
        bot_id: BotId,
        key: &IdempotencyKey,
    ) -> DomainResult<Option<RunId>> {
        let state = self.state();
        Ok(state.idempotency.get(&(bot_id, key.clone())).copied())
    }

    fn active_run_for_bot(&mut self, bot_id: BotId) -> DomainResult<Option<RunId>> {
        let state = self.state();
        Ok(state
            .runs
            .values()
            .filter(|run| run.bot_id == bot_id && run.state.is_active())
            .map(|run| run.id)
            .next())
    }

    fn save_run(&mut self, run: &Run) -> DomainResult<()> {
        run.validate()?;
        let mut state = self.state();
        if let Some(existing_id) = state
            .idempotency
            .get(&(run.bot_id, run.idempotency_key.clone()))
        {
            if *existing_id != run.id {
                return Err(DomainError::Conflict(ConflictCode::IdempotencyMismatch));
            }
        }
        if run.state.is_active()
            && state.runs.values().any(|existing| {
                existing.bot_id == run.bot_id && existing.id != run.id && existing.state.is_active()
            })
        {
            return Err(DomainError::Conflict(ConflictCode::BotBusy));
        }
        state
            .idempotency
            .insert((run.bot_id, run.idempotency_key.clone()), run.id);
        state.runs.insert(run.id, run.clone());
        Ok(())
    }

    fn load_attempt(&mut self, id: AttemptId) -> DomainResult<Option<Attempt>> {
        Ok(self.state().attempts.get(&id).cloned())
    }

    fn save_attempt(&mut self, attempt: &Attempt) -> DomainResult<()> {
        attempt.validate()?;
        let mut state = self.state();
        if !state.runs.contains_key(&attempt.run_id) {
            return Err(DomainError::not_found("run", attempt.run_id));
        }
        if attempt.state != AttemptState::Starting {
            let run = state
                .runs
                .get(&attempt.run_id)
                .ok_or_else(|| DomainError::not_found("run", attempt.run_id))?;
            if run.current_attempt_id.is_some_and(|id| id != attempt.id) {
                return Err(DomainError::invariant("run já tem attempt"));
            }
        }
        state.attempts.insert(attempt.id, attempt.clone());
        Ok(())
    }

    fn load_approval(&mut self, id: ApprovalId) -> DomainResult<Option<Approval>> {
        Ok(self.state().approvals.get(&id).cloned())
    }

    fn save_approval(&mut self, approval: &Approval) -> DomainResult<()> {
        approval.validate()?;
        let mut state = self.state();
        if approval.status == crate::model::approval::ApprovalStatus::Pending
            && state.approvals.values().any(|existing| {
                existing.run_id == approval.run_id
                    && existing.id != approval.id
                    && existing.status == crate::model::approval::ApprovalStatus::Pending
            })
        {
            return Err(DomainError::invariant("run já tem approval pendente"));
        }
        state.approvals.insert(approval.id, approval.clone());
        Ok(())
    }

    fn save_artifact(&mut self, artifact: &Artifact) -> DomainResult<()> {
        artifact.validate()?;
        let mut state = self.state();
        let run = state
            .runs
            .get(&artifact.run_id)
            .ok_or_else(|| DomainError::not_found("run", artifact.run_id))?;
        if run.current_attempt_id != Some(artifact.attempt_id) {
            return Err(DomainError::invariant("artefato tem attempt inválido"));
        }
        state.artifacts.insert(artifact.id, artifact.clone());
        Ok(())
    }

    fn load_memory(&mut self, id: MemoryId) -> DomainResult<Option<Memory>> {
        Ok(self.state().memories.get(&id).cloned())
    }

    fn save_memory(&mut self, memory: &Memory) -> DomainResult<()> {
        memory.validate()?;
        self.state().memories.insert(memory.id, memory.clone());
        Ok(())
    }

    fn load_schedule(&mut self, id: ScheduleId) -> DomainResult<Option<Schedule>> {
        Ok(self.state().schedules.get(&id).cloned())
    }

    fn save_schedule(&mut self, schedule: &Schedule) -> DomainResult<()> {
        schedule.validate()?;
        self.state().schedules.insert(schedule.id, schedule.clone());
        Ok(())
    }

    fn append_events(&mut self, events: &[DomainEvent]) -> DomainResult<()> {
        let mut state = self.state();
        for event in events {
            if state
                .events
                .iter()
                .any(|existing| existing.event_id == event.event_id)
            {
                return Err(DomainError::invariant("evento duplicado"));
            }
        }
        state.events.extend(events.iter().cloned());
        Ok(())
    }

    fn commit(self: Box<Self>) -> DomainResult<()> {
        let state = self
            .state
            .take()
            .ok_or_else(|| DomainError::invariant("transação já confirmada"))?;
        *self.shared.borrow_mut() = state;
        Ok(())
    }
}

impl Drop for MemoryTx {
    fn drop(&mut self) {
        // Drop sem commit simplesmente descarta o clone da transação.
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::{EventMeta, EventPayload, event_meta};
    use crate::model::{HumanId, ProviderConfig, RunLimits, RunTrigger};
    use crate::policy::{Fence, PolicySnapshot, PolicyVersion};
    use std::collections::BTreeSet;

    fn bot() -> Bot {
        Bot::new(
            BotId::from(Ulid::from_parts(1, 1)),
            "helper".into(),
            HumanId::new("user-1").unwrap(),
            "Instruções".into(),
            ProviderConfig::new("generic".into(), vec!["provider".into()], "small".into()).unwrap(),
            PathBuf::from("/workspace"),
            PolicySnapshot::new(PolicyVersion::new(1), Fence::Act, BTreeSet::new()),
            RunLimits::default(),
            Timestamp::from_millis(1),
        )
        .unwrap()
    }

    fn run(bot: &Bot, id: u64) -> Run {
        Run::create(
            RunId::from(Ulid::from_parts(1, id.into())),
            bot,
            crate::model::NewRun {
                idempotency_key: IdempotencyKey::new(format!("key-{id}")).unwrap(),
                trigger: RunTrigger::Manual,
                task: "Tarefa".into(),
                acceptance_criteria: vec!["Critério".into()],
            },
            Timestamp::from_millis(2),
        )
        .unwrap()
    }

    fn meta() -> EventMeta {
        event_meta(
            EventId::from(Ulid::from_parts(1, 99)),
            Timestamp::from_millis(10),
            CorrelationId::from(Ulid::from_parts(1, 100)),
        )
    }

    #[test]
    fn rollback_nao_persiste_eventos_nem_agregados() {
        let mut store = MemoryStore::new();
        let value = bot();
        {
            let mut tx = store.transaction().unwrap();
            tx.save_bot(&value).unwrap();
            tx.append_events(&[DomainEvent::new(
                EventPayload::BotCreated { bot_id: value.id },
                value.id,
                meta(),
            )])
            .unwrap();
            drop(tx);
        }
        assert!(store.load_bot_local(value.id).is_none());
        assert!(store.events().is_empty());
    }

    #[test]
    fn constraints_bloqueiam_segundo_run_ativo() {
        let mut store = MemoryStore::new();
        let value = bot();
        store.seed_bot(value.clone());
        let first = run(&value, 2);
        let second = run(&value, 3);
        {
            let mut tx = store.transaction().unwrap();
            tx.save_run(&first).unwrap();
            tx.commit().unwrap();
        }
        {
            let mut tx = store.transaction().unwrap();
            assert!(tx.save_run(&second).is_err());
        }
        assert_eq!(store.active_runs().len(), 1);
    }

    #[test]
    fn evento_duplicado_e_rejeitado() {
        let mut store = MemoryStore::new();
        let value = bot();
        let event = DomainEvent::new(
            EventPayload::BotCreated { bot_id: value.id },
            value.id,
            meta(),
        );
        {
            let mut tx = store.transaction().unwrap();
            tx.append_events(std::slice::from_ref(&event)).unwrap();
            tx.commit().unwrap();
        }
        {
            let mut tx = store.transaction().unwrap();
            assert!(tx.append_events(std::slice::from_ref(&event)).is_err());
        }
    }

    impl MemoryStore {
        fn load_bot_local(&self, id: BotId) -> Option<Bot> {
            self.load_bot(id).unwrap()
        }
    }
}
