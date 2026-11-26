//! Serviço transacional do domínio: load-modify-save + eventos em uma transação.

use crate::error::{ConflictCode, DomainError, DomainResult};
use crate::events::{DomainEvent, EventMeta, EventPayload};
use crate::ids::{ApprovalId, AttemptId, BotId, RunId};
use crate::model::approval::{
    ActionPayload, Approval, ApprovalDecision, ApprovalRequest, ApprovalScope,
};
use crate::model::attempt::{Attempt, AttemptState, FinishReason};
use crate::model::run::{NewRun, Run, RunState};
use crate::ports::{Clock, IdGenerator, RuntimeObservation, StorePort, TerminalRef};
use crate::time::Timestamp;

/// Composição de relógio e gerador de IDs injetados pelo binário.
pub struct DomainService<'a> {
    /// Relógio lógico/real.
    clock: &'a dyn Clock,
    /// Gerador centralizado de IDs.
    ids: &'a mut dyn IdGenerator,
}

impl<'a> DomainService<'a> {
    /// Cria o serviço.
    pub fn new(clock: &'a dyn Clock, ids: &'a mut dyn IdGenerator) -> Self {
        Self { clock, ids }
    }

    /// Cria um run idempotente; a mesma chave/spec retorna o mesmo run.
    pub fn create_run(
        &mut self,
        store: &mut dyn StorePort,
        bot_id: BotId,
        request: NewRun,
    ) -> DomainResult<RunCreation> {
        let now = self.clock.now();
        let correlation_id = self.ids.correlation_id()?;
        let mut tx = store.transaction()?;
        let bot = tx
            .load_bot(bot_id)?
            .ok_or_else(|| DomainError::not_found("bot", bot_id))?;
        if bot.is_archived() {
            return Err(DomainError::Conflict(ConflictCode::BotBusy));
        }
        if let Some(existing_id) = tx.find_run_by_idempotency(bot.id, &request.idempotency_key)? {
            let existing = tx
                .load_run(existing_id)?
                .ok_or_else(|| DomainError::not_found("run", existing_id))?;
            let requested_hash = Run::compute_spec_hash(
                &request.task,
                &request.acceptance_criteria,
                &existing.bot_snapshot,
            )?;
            existing.validate()?;
            if requested_hash != existing.spec_hash {
                return Err(DomainError::Conflict(ConflictCode::IdempotencyMismatch));
            }
            tx.commit()?;
            return Ok(RunCreation::Existing(existing));
        }
        if tx.active_run_for_bot(bot.id)?.is_some() {
            return Err(DomainError::Conflict(ConflictCode::BotBusy));
        }
        let run_id = self.ids.run_id()?;
        let run = Run::create(run_id, &bot, request, now)?;
        let event_id = self.ids.event_id()?;
        let meta = EventMeta {
            event_id,
            occurred_at: now,
            correlation_id,
        };
        let event = DomainEvent::new(
            EventPayload::RunCreated {
                run_id: run.id,
                trigger: run.trigger,
                spec_hash: run.spec_hash,
            },
            bot.id,
            meta,
        )
        .for_run(run.id)
        .with_policy(run.policy_version());
        tx.save_run(&run)?;
        tx.append_events(std::slice::from_ref(&event))?;
        tx.commit()?;
        Ok(RunCreation::Created(run))
    }

    /// Aplica pre-flight aprovado e deixa o run pronto para attempt.
    pub fn prepare_run(&mut self, store: &mut dyn StorePort, run_id: RunId) -> DomainResult<()> {
        let now = self.clock.now();
        let correlation_id = self.ids.correlation_id()?;
        let mut tx = store.transaction()?;
        let mut run = tx
            .load_run(run_id)?
            .ok_or_else(|| DomainError::not_found("run", run_id))?;
        run.validate()?;
        let mut events = Vec::new();
        if run.state == RunState::Queued {
            let event_id = self.ids.event_id()?;
            events.push(run.transition(
                RunState::Provisioning,
                crate::model::ReasonCode::new("preflight_passed")?,
                EventMeta {
                    event_id,
                    occurred_at: now,
                    correlation_id,
                },
            )?);
        }
        if run.state == RunState::Provisioning {
            let event_id = self.ids.event_id()?;
            events.push(run.transition(
                RunState::Starting,
                crate::model::ReasonCode::new("environment_ready")?,
                EventMeta {
                    event_id,
                    occurred_at: now,
                    correlation_id,
                },
            )?);
        }
        if events.is_empty() {
            return Err(DomainError::invalid_transition(
                "run", run.state, "starting",
            ));
        }
        run.validate()?;
        tx.save_run(&run)?;
        tx.append_events(&events)?;
        tx.commit()?;
        Ok(())
    }

    /// Cria o attempt único do run. O binding e o início são confirmados
    /// depois, quando o runtime já devolveu um terminal.
    pub fn create_attempt(
        &mut self,
        store: &mut dyn StorePort,
        run_id: RunId,
    ) -> DomainResult<Attempt> {
        let now = self.clock.now();
        let mut tx = store.transaction()?;
        let run = tx
            .load_run(run_id)?
            .ok_or_else(|| DomainError::not_found("run", run_id))?;
        run.validate()?;
        if run.current_attempt_id.is_some() || run.state != RunState::Starting {
            return Err(DomainError::invariant(
                "MVP cria um attempt apenas com run Starting",
            ));
        }
        let attempt_id = self.ids.attempt_id()?;
        let attempt = Attempt::new(attempt_id, run.id, now);
        tx.save_attempt(&attempt)?;
        tx.commit()?;
        Ok(attempt)
    }

    /// Vincula o terminal e confirma `Starting -> Running` em uma transação.
    pub fn confirm_attempt_start(
        &mut self,
        store: &mut dyn StorePort,
        run_id: RunId,
        attempt_id: AttemptId,
        terminal: TerminalRef,
    ) -> DomainResult<()> {
        let now = self.clock.now();
        let correlation_id = self.ids.correlation_id()?;
        let mut tx = store.transaction()?;
        let mut run = tx
            .load_run(run_id)?
            .ok_or_else(|| DomainError::not_found("run", run_id))?;
        let mut attempt = tx
            .load_attempt(attempt_id)?
            .ok_or_else(|| DomainError::not_found("attempt", attempt_id))?;
        if attempt.run_id != run.id {
            return Err(DomainError::invariant("attempt pertence a outro run"));
        }
        run.validate()?;
        attempt.bind_terminal(terminal)?;
        let event_id = self.ids.event_id()?;
        let meta = EventMeta {
            event_id,
            occurred_at: now,
            correlation_id,
        };
        let mut attempt_event = attempt.start(run.bot_id, now, meta)?;
        attempt_event = attempt_event.with_policy(run.policy_version());
        let run_event = run.start_attempt(
            attempt_id,
            crate::model::ReasonCode::new("attempt_started")?,
            meta,
        )?;
        run.validate()?;
        attempt.validate()?;
        tx.save_attempt(&attempt)?;
        tx.save_run(&run)?;
        tx.append_events(&[attempt_event, run_event])?;
        tx.commit()?;
        Ok(())
    }

    /// Aplica uma observação autoritativa do runtime fora da transação.
    pub fn apply_runtime_observation(
        &mut self,
        store: &mut dyn StorePort,
        run_id: RunId,
        observation: RuntimeObservation,
    ) -> DomainResult<crate::model::run::RuntimeDisposition> {
        let now = self.clock.now();
        let correlation_id = self.ids.correlation_id()?;
        let event_id = self.ids.event_id()?;
        let meta = EventMeta {
            event_id,
            occurred_at: now,
            correlation_id,
        };
        let mut tx = store.transaction()?;
        let mut run = tx
            .load_run(run_id)?
            .ok_or_else(|| DomainError::not_found("run", run_id))?;
        let disposition = run.observe_runtime(observation.status, meta)?;
        if let crate::model::run::RuntimeDisposition::Transitioned(event) = &disposition {
            run.validate()?;
            tx.save_run(&run)?;
            tx.append_events(std::slice::from_ref(event))?;
            tx.commit()?;
        } else {
            tx.commit()?;
        }
        Ok(disposition)
    }

    /// Cria a aprovação e move `Running -> WaitingApproval` atomicamente.
    pub fn request_approval(
        &mut self,
        store: &mut dyn StorePort,
        run_id: RunId,
        payload: ActionPayload,
        scope: ApprovalScope,
        reason_code: crate::model::ReasonCode,
        ttl_ms: Option<u64>,
    ) -> DomainResult<Approval> {
        let now = self.clock.now();
        let correlation_id = self.ids.correlation_id()?;
        let mut tx = store.transaction()?;
        let mut run = tx
            .load_run(run_id)?
            .ok_or_else(|| DomainError::not_found("run", run_id))?;
        run.validate()?;
        let attempt_id = run
            .current_attempt_id
            .ok_or_else(|| DomainError::invariant("run em execução sem attempt"))?;
        let approval_id = self.ids.approval_id()?;
        let request = ApprovalRequest {
            run_id: run.id,
            attempt_id,
            requested_by: run.bot_id,
            action: payload,
            reason_code,
            policy_version: run.policy_version(),
            scope,
        };
        let event_id = self.ids.event_id()?;
        let meta = EventMeta {
            event_id,
            occurred_at: now,
            correlation_id,
        };
        let (approval, approval_event) =
            Approval::request(approval_id, request, now, ttl_ms, meta)?;
        let run_event = run.begin_approval(approval.id, meta)?;
        run.validate()?;
        approval.validate()?;
        tx.save_approval(&approval)?;
        tx.save_run(&run)?;
        tx.append_events(&[approval_event, run_event])?;
        tx.commit()?;
        Ok(approval)
    }

    /// Registra decisão humana e resolve o estado do run.
    pub fn decide_approval(
        &mut self,
        store: &mut dyn StorePort,
        approval_id: ApprovalId,
        actor: crate::model::ActorId,
        decision: ApprovalDecision,
        reason: crate::model::ReasonCode,
    ) -> DomainResult<()> {
        let now = self.clock.now();
        let correlation_id = self.ids.correlation_id()?;
        let mut tx = store.transaction()?;
        let mut approval = tx
            .load_approval(approval_id)?
            .ok_or_else(|| DomainError::not_found("approval", approval_id))?;
        let mut run = tx
            .load_run(approval.run_id)?
            .ok_or_else(|| DomainError::not_found("run", approval.run_id))?;
        approval.validate()?;
        let event_id = self.ids.event_id()?;
        let meta = EventMeta {
            event_id,
            occurred_at: now,
            correlation_id,
        };
        let decision_event = approval.decide(actor, decision, reason, now, meta)?;
        run.validate()?;
        if decision_event.kind() == crate::events::EventKind::ApprovalExpired {
            let run_event = run.transition(
                RunState::BlockedHuman,
                crate::model::ReasonCode::new("approval_expired")?,
                meta,
            )?;
            tx.append_events(&[decision_event, run_event])?;
        } else {
            let run_event = run.resolve_approval(meta)?;
            tx.append_events(&[decision_event, run_event])?;
        }
        approval.validate()?;
        run.validate()?;
        tx.save_approval(&approval)?;
        tx.save_run(&run)?;
        tx.commit()?;
        Ok(())
    }

    /// Consome a aprovação antes da ação externa; a transação garante o fato.
    pub fn consume_approval(
        &mut self,
        store: &mut dyn StorePort,
        approval_id: ApprovalId,
        payload: &ActionPayload,
    ) -> DomainResult<()> {
        let now = self.clock.now();
        let correlation_id = self.ids.correlation_id()?;
        let mut tx = store.transaction()?;
        let mut approval = tx
            .load_approval(approval_id)?
            .ok_or_else(|| DomainError::not_found("approval", approval_id))?;
        approval.validate()?;
        let event_id = self.ids.event_id()?;
        let meta = EventMeta {
            event_id,
            occurred_at: now,
            correlation_id,
        };
        let event = approval.consume(approval.run_id, payload, now, meta)?;
        approval.validate()?;
        tx.save_approval(&approval)?;
        tx.append_events(std::slice::from_ref(&event))?;
        tx.commit()?;
        Ok(())
    }

    /// Finaliza um attempt com motivo estruturado.
    pub fn finish_attempt(
        &mut self,
        store: &mut dyn StorePort,
        run_id: RunId,
        attempt_id: AttemptId,
        reason: FinishReason,
    ) -> DomainResult<()> {
        let now = self.clock.now();
        let correlation_id = self.ids.correlation_id()?;
        let mut tx = store.transaction()?;
        let run = tx
            .load_run(run_id)?
            .ok_or_else(|| DomainError::not_found("run", run_id))?;
        let mut attempt = tx
            .load_attempt(attempt_id)?
            .ok_or_else(|| DomainError::not_found("attempt", attempt_id))?;
        if attempt.run_id != run.id {
            return Err(DomainError::invariant("attempt pertence a outro run"));
        }
        attempt.validate()?;
        let event_id = self.ids.event_id()?;
        let meta = EventMeta {
            event_id,
            occurred_at: now,
            correlation_id,
        };
        let mut event = attempt.finish(run.bot_id, reason, now, meta)?;
        event = event.with_policy(run.policy_version());
        attempt.validate()?;
        tx.save_attempt(&attempt)?;
        tx.append_events(std::slice::from_ref(&event))?;
        tx.commit()?;
        Ok(())
    }

    /// Finaliza um run ativo como falha terminal.
    ///
    /// Used when the runtime cannot start the attempt after the run was
    /// persisted, so the bot is not blocked by a non-terminal run. The attempt
    /// is left as persisted: the run's terminal state is what gates new runs.
    pub fn fail_run(
        &mut self,
        store: &mut dyn StorePort,
        run_id: RunId,
        kind: crate::model::run::FailureKind,
        reason: crate::model::ReasonCode,
    ) -> DomainResult<()> {
        let now = self.clock.now();
        let correlation_id = self.ids.correlation_id()?;
        let mut tx = store.transaction()?;
        let mut run = tx
            .load_run(run_id)?
            .ok_or_else(|| DomainError::not_found("run", run_id))?;
        run.validate()?;
        let event_id = self.ids.event_id()?;
        let meta = EventMeta {
            event_id,
            occurred_at: now,
            correlation_id,
        };
        let event = run.fail(kind, None, reason, meta)?;
        run.validate()?;
        tx.save_run(&run)?;
        tx.append_events(std::slice::from_ref(&event))?;
        tx.commit()?;
        Ok(())
    }

    /// Observa o runtime a partir de um terminal já vinculado.
    pub fn observe_runtime(
        &mut self,
        runtime: &dyn crate::ports::RuntimePort,
        terminal: &TerminalRef,
    ) -> DomainResult<RuntimeObservation> {
        runtime.observe(terminal)
    }
}

/// Resultado de criação idempotente de run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunCreation {
    /// Novo run criado nesta operação.
    Created(Run),
    /// Run já existente com a mesma chave e spec.
    Existing(Run),
}

impl RunCreation {
    /// Retorna o run, criado ou existente.
    pub fn into_run(self) -> Run {
        match self {
            Self::Created(run) | Self::Existing(run) => run,
        }
    }

    /// Retorna se foi criado agora.
    pub const fn is_new(&self) -> bool {
        matches!(self, Self::Created(_))
    }
}

/// Estado inicial do attempt após criação.
pub const INITIAL_ATTEMPT_STATE: AttemptState = AttemptState::Starting;

/// Instante inicial conveniente para testes e CLI que não tem relógio.
pub const EPOCH: Timestamp = Timestamp::from_millis(0);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::schedule::RunTrigger;
    use crate::model::{IdempotencyKey, RunLimits};
    use crate::policy::{Fence, PolicySnapshot, PolicyVersion};
    use crate::ports::runtime::RuntimeStatus;
    use crate::test_support::{FixedClock, MemoryStore, ScriptedRuntime, SequentialIdGenerator};
    use std::collections::BTreeSet;
    use std::path::PathBuf;

    fn store() -> MemoryStore {
        MemoryStore::new()
    }

    fn service<'a>(clock: &'a FixedClock, ids: &'a mut SequentialIdGenerator) -> DomainService<'a> {
        DomainService::new(clock, ids)
    }

    fn bot_id() -> BotId {
        crate::ids::BotId::from(ulid::Ulid::from_parts(1, 1))
    }

    fn insert_bot(store: &MemoryStore) {
        let bot = crate::model::Bot::new(
            bot_id(),
            "helper".into(),
            crate::model::HumanId::new("user-1").unwrap(),
            "Instruções".into(),
            crate::model::ProviderConfig::new(
                "generic".into(),
                vec!["provider".into()],
                "small".into(),
            )
            .unwrap(),
            PathBuf::from("/workspace"),
            PolicySnapshot::new(PolicyVersion::new(1), Fence::Act, BTreeSet::new()),
            RunLimits::default(),
            Timestamp::from_millis(1),
        )
        .unwrap();
        store.seed_bot(bot);
    }

    fn new_run(key: &str) -> NewRun {
        NewRun {
            idempotency_key: IdempotencyKey::new(key).unwrap(),
            trigger: RunTrigger::Manual,
            task: "Tarefa".into(),
            acceptance_criteria: vec!["Critério".into()],
        }
    }

    #[test]
    fn cria_run_uma_vez_e_reusa_a_mesma_chave() {
        let clock = FixedClock::new(Timestamp::from_millis(10));
        let mut ids = SequentialIdGenerator::new();
        let mut store = store();
        insert_bot(&store);
        let request = new_run("key-1");
        let first = service(&clock, &mut ids)
            .create_run(&mut store, bot_id(), request.clone())
            .unwrap();
        assert!(first.is_new());
        let second = service(&clock, &mut ids)
            .create_run(&mut store, bot_id(), request)
            .unwrap();
        assert_eq!(first.into_run().id, second.into_run().id);
    }

    #[test]
    fn chave_com_spec_diferente_e_run_ativo_conflitam() {
        let clock = FixedClock::new(Timestamp::from_millis(10));
        let mut ids = SequentialIdGenerator::new();
        let mut store = store();
        insert_bot(&store);
        let first = service(&clock, &mut ids)
            .create_run(&mut store, bot_id(), new_run("key-1"))
            .unwrap()
            .into_run();
        assert_eq!(
            service(&clock, &mut ids)
                .create_run(
                    &mut store,
                    bot_id(),
                    NewRun {
                        task: "Outra tarefa".into(),
                        ..new_run("key-1")
                    },
                )
                .unwrap_err(),
            DomainError::Conflict(ConflictCode::IdempotencyMismatch)
        );
        assert_eq!(
            service(&clock, &mut ids)
                .create_run(&mut store, bot_id(), new_run("key-2"))
                .unwrap_err(),
            DomainError::Conflict(ConflictCode::BotBusy)
        );
        let _ = first;
    }

    #[test]
    fn transacao_abortada_nao_persiste_nada() {
        let mut store = store();
        insert_bot(&store);
        let bot = store.load_bot(bot_id()).unwrap().unwrap();
        {
            let mut tx = store.transaction().unwrap();
            let run = Run::create(
                crate::ids::RunId::from(ulid::Ulid::from_parts(1, 2)),
                &bot,
                new_run("key-abort"),
                Timestamp::from_millis(1),
            )
            .unwrap();
            tx.save_run(&run).unwrap();
            drop(tx);
        }
        assert!(store.load_run_all().is_empty());
        assert!(store.events().is_empty());
    }

    #[test]
    fn observacao_de_runtime_e_aprovacao_segue_fluxo_happy_path() {
        let clock = FixedClock::new(Timestamp::from_millis(10));
        let mut ids = SequentialIdGenerator::new();
        let mut store = store();
        insert_bot(&store);
        let runtime = ScriptedRuntime::new();
        let run = service(&clock, &mut ids)
            .create_run(&mut store, bot_id(), new_run("key-1"))
            .unwrap()
            .into_run();
        service(&clock, &mut ids)
            .prepare_run(&mut store, run.id)
            .unwrap();
        let attempt = service(&clock, &mut ids)
            .create_attempt(&mut store, run.id)
            .unwrap();
        let terminal = TerminalRef::new("term-1", None).unwrap();
        runtime.push_terminal(terminal.clone());
        service(&clock, &mut ids)
            .confirm_attempt_start(&mut store, run.id, attempt.id, terminal)
            .unwrap();
        service(&clock, &mut ids)
            .apply_runtime_observation(
                &mut store,
                run.id,
                RuntimeObservation::new(RuntimeStatus::Working),
            )
            .unwrap();
        let payload = ActionPayload::Deploy {
            service: "api".into(),
            environment: "staging".into(),
            revision: "abc".into(),
        };
        let approval = service(&clock, &mut ids)
            .request_approval(
                &mut store,
                run.id,
                payload.clone(),
                ApprovalScope::Once,
                crate::model::ReasonCode::new("external_write").unwrap(),
                None,
            )
            .unwrap();
        service(&clock, &mut ids)
            .decide_approval(
                &mut store,
                approval.id,
                crate::model::ActorId::Human(crate::model::HumanId::new("user-1").unwrap()),
                ApprovalDecision::Approve(ApprovalScope::Once),
                crate::model::ReasonCode::new("reviewed").unwrap(),
            )
            .unwrap();
        service(&clock, &mut ids)
            .consume_approval(&mut store, approval.id, &payload)
            .unwrap();
        let stored = store.load_run(run.id).unwrap().unwrap();
        assert_eq!(stored.state, RunState::Running);
        service(&clock, &mut ids)
            .apply_runtime_observation(
                &mut store,
                run.id,
                RuntimeObservation::new(RuntimeStatus::Exited { code: 0 }),
            )
            .unwrap();
        let stored = store.load_run(run.id).unwrap().unwrap();
        assert_eq!(stored.state, RunState::NeedsReview);
    }

    #[test]
    fn bot_arquivado_nao_recebe_novo_run() {
        let clock = FixedClock::new(Timestamp::from_millis(10));
        let mut ids = SequentialIdGenerator::new();
        let mut store = store();
        insert_bot(&store);
        {
            let mut tx = store.transaction().unwrap();
            let mut bot = tx.load_bot(bot_id()).unwrap().unwrap();
            let meta = EventMeta {
                event_id: ids.event_id().unwrap(),
                occurred_at: clock.now(),
                correlation_id: ids.correlation_id().unwrap(),
            };
            bot.archive(clock.now(), meta).unwrap();
            tx.save_bot(&bot).unwrap();
            tx.commit().unwrap();
        }
        assert_eq!(
            service(&clock, &mut ids)
                .create_run(&mut store, bot_id(), new_run("key-archived"))
                .unwrap_err(),
            DomainError::Conflict(ConflictCode::BotBusy)
        );
    }

    #[test]
    fn run_criado_registra_hash_e_nao_a_tarefa() {
        let clock = FixedClock::new(Timestamp::from_millis(10));
        let mut ids = SequentialIdGenerator::new();
        let mut store = store();
        insert_bot(&store);
        let created = service(&clock, &mut ids)
            .create_run(&mut store, bot_id(), new_run("key-secretive"))
            .unwrap();
        let events = store.events();
        assert_eq!(events.len(), 1);
        let encoded = serde_json::to_string(&events[0]).unwrap();
        assert!(!encoded.contains("Tarefa"));
        assert!(!encoded.contains("Critério"));
        assert!(encoded.contains("spec_hash"));
        assert!(matches!(
            created.into_run().trigger,
            crate::model::schedule::RunTrigger::Manual
        ));
    }

    #[test]
    fn runtime_scriptado_registra_chamadas() {
        let runtime = ScriptedRuntime::new();
        runtime.push_observation(RuntimeObservation::new(RuntimeStatus::Lost));
        let terminal = TerminalRef::new("term-1", None).unwrap();
        let observed = crate::ports::RuntimePort::observe(&runtime, &terminal).unwrap();
        assert_eq!(observed.status, RuntimeStatus::Lost);
        assert_eq!(runtime.calls.lock().unwrap().len(), 1);
    }
}
