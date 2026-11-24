//! Run: tarefa com critérios de aceite e máquina de estados explícita.

use serde::{Deserialize, Serialize};

use crate::error::{ConflictCode, DomainError, DomainResult};
use crate::events::{DomainEvent, EventMeta, EventPayload};
use crate::hash::ContentHash;
use crate::ids::{ApprovalId, AttemptId, BotId, RunId};
use crate::model::bot::{Bot, BotSnapshot, RunLimits};
use crate::model::schedule::RunTrigger;
use crate::model::{ActorId, HumanId, IdempotencyKey, ReasonCode};
use crate::policy::PolicyVersion;
use crate::ports::runtime::{BlockedReason, RuntimeStatus};
use crate::time::Timestamp;

/// Estados do run, conforme docs/architecture/target.md §3.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    /// Criado, aguardando pre-flight.
    Queued,
    /// Ambiente sendo preparado.
    Provisioning,
    /// Ambiente pronto, provider iniciando.
    Starting,
    /// Attempt em execução.
    Running,
    /// Aguardando aprovação humana de uma ação.
    WaitingApproval,
    /// Bloqueado por pergunta, autenticação ou bloqueio não estruturado.
    BlockedHuman,
    /// Execução concluída, aguardando checks de aceite/revisão.
    NeedsReview,
    /// Execução e checks concluídos com sucesso.
    Succeeded,
    /// Falhou.
    Failed,
    /// Cancelado por humano.
    Cancelled,
    /// Observação ausente ou não confiável.
    Unknown,
}

impl RunState {
    /// Retorna se é estado final.
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Succeeded | Self::Failed | Self::Cancelled)
    }

    /// Retorna se o run ainda pode progredir sem novo run.
    pub const fn is_active(self) -> bool {
        !self.is_terminal()
    }

    /// Consulta a tabela de transições a partir deste estado.
    pub const fn can_transition_to(self, to: Self) -> bool {
        Run::can_transition(self, to)
    }
}

/// Motivo estruturado de falha.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureKind {
    /// Falha da tarefa.
    Task,
    /// Falha de infraestrutura.
    Infrastructure,
    /// Timeout.
    TimedOut,
    /// Cancelamento.
    Cancelled,
}

/// Informação de falha, sem prompt nem saída de terminal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FailureInfo {
    /// Tipo da falha.
    pub kind: FailureKind,
    /// Exit code, quando conhecido.
    pub exit_code: Option<i32>,
    /// Código curto sanitizado.
    pub reason: ReasonCode,
}

/// Entrada para criar um run a partir de um bot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewRun {
    /// Chave de idempotência única por bot.
    pub idempotency_key: IdempotencyKey,
    /// Gatilho.
    pub trigger: RunTrigger,
    /// Tarefa.
    pub task: String,
    /// Critérios de aceite.
    pub acceptance_criteria: Vec<String>,
}

/// Resultado de uma observação de runtime sobre o run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuntimeDisposition {
    /// Uma transição foi aplicada e um evento produzido.
    Transitioned(DomainEvent),
    /// Ação estruturada exige criação e decisão de approval antes de migrar.
    ApprovalRequired(ActionNeed),
    /// Observação não muda o estado atual.
    Unchanged,
}

/// Ação aprovável solicitada pelo runtime.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionNeed {
    /// Attempt que pediu a ação, quando conhecido.
    pub attempt_id: Option<AttemptId>,
    /// Payload exato.
    pub payload: crate::model::approval::ActionPayload,
}

/// Run persistente. Snapshot e hash são imutáveis após a criação.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Run {
    /// ID do run.
    pub id: RunId,
    /// Bot dono.
    pub bot_id: BotId,
    /// Chave de idempotência.
    pub idempotency_key: IdempotencyKey,
    /// Gatilho.
    pub trigger: RunTrigger,
    /// Tarefa congelada.
    pub task: String,
    /// Critérios congelados.
    pub acceptance_criteria: Vec<String>,
    /// Snapshot do bot e política.
    pub bot_snapshot: BotSnapshot,
    /// Hash canônico da spec.
    pub spec_hash: ContentHash,
    /// Estado atual.
    pub state: RunState,
    /// Último estado ativo antes de `Unknown`.
    pub state_before_unknown: Option<RunState>,
    /// Attempt atual.
    pub current_attempt_id: Option<AttemptId>,
    /// Aprovação pendente; só existe em `WaitingApproval`.
    pub pending_approval_id: Option<ApprovalId>,
    /// Criação.
    pub created_at: Timestamp,
    /// Primeira entrada em `Running`.
    pub started_at: Option<Timestamp>,
    /// Entrada em estado terminal.
    pub finished_at: Option<Timestamp>,
    /// Aceitação humana.
    pub accepted_at: Option<Timestamp>,
    /// Humano que aceitou.
    pub accepted_by: Option<HumanId>,
    /// Falha.
    pub failure: Option<FailureInfo>,
}

impl std::fmt::Debug for Run {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Run")
            .field("id", &self.id)
            .field("bot_id", &self.bot_id)
            .field("idempotency_key", &self.idempotency_key)
            .field("trigger", &self.trigger)
            .field("task", &"[REDACTED]")
            .field("acceptance_criteria", &"[REDACTED]")
            .field("bot_snapshot", &self.bot_snapshot)
            .field("spec_hash", &self.spec_hash)
            .field("state", &self.state)
            .field("state_before_unknown", &self.state_before_unknown)
            .field("current_attempt_id", &self.current_attempt_id)
            .field("pending_approval_id", &self.pending_approval_id)
            .field("created_at", &self.created_at)
            .field("started_at", &self.started_at)
            .field("finished_at", &self.finished_at)
            .field("accepted_at", &self.accepted_at)
            .field("accepted_by", &self.accepted_by)
            .field("failure", &self.failure)
            .finish()
    }
}

impl Run {
    /// Cria um run a partir do bot, calculando o snapshot e o hash da spec.
    pub fn create(
        id: RunId,
        bot: &Bot,
        request: NewRun,
        created_at: Timestamp,
    ) -> DomainResult<Self> {
        if bot.is_archived() {
            return Err(DomainError::Conflict(ConflictCode::BotBusy));
        }
        let bot_snapshot = bot.snapshot();
        let spec_hash =
            Self::compute_spec_hash(&request.task, &request.acceptance_criteria, &bot_snapshot)?;
        Self::from_snapshot(
            id,
            bot.id,
            request.idempotency_key,
            request.trigger,
            request.task,
            request.acceptance_criteria,
            bot_snapshot,
            spec_hash,
            created_at,
        )
    }

    /// Reconstrói/valida um run com snapshot e hash explícitos.
    #[allow(clippy::too_many_arguments)]
    pub fn from_snapshot(
        id: RunId,
        bot_id: BotId,
        idempotency_key: IdempotencyKey,
        trigger: RunTrigger,
        task: String,
        acceptance_criteria: Vec<String>,
        bot_snapshot: BotSnapshot,
        spec_hash: ContentHash,
        created_at: Timestamp,
    ) -> DomainResult<Self> {
        Self::validate_task(&task, &acceptance_criteria)?;
        bot_snapshot.validate()?;
        if Self::compute_spec_hash(&task, &acceptance_criteria, &bot_snapshot)? != spec_hash {
            return Err(DomainError::invariant(
                "spec_hash não cobre task/critérios/snapshot",
            ));
        }
        Ok(Self {
            id,
            bot_id,
            idempotency_key,
            trigger,
            task,
            acceptance_criteria,
            bot_snapshot,
            spec_hash,
            state: RunState::Queued,
            state_before_unknown: None,
            current_attempt_id: None,
            pending_approval_id: None,
            created_at,
            started_at: None,
            finished_at: None,
            accepted_at: None,
            accepted_by: None,
            failure: None,
        })
    }

    /// Valida todas as invariantes de um run reidratado.
    pub fn validate(&self) -> DomainResult<()> {
        Self::validate_task(&self.task, &self.acceptance_criteria)?;
        self.bot_snapshot.validate()?;
        if Self::compute_spec_hash(&self.task, &self.acceptance_criteria, &self.bot_snapshot)?
            != self.spec_hash
        {
            return Err(DomainError::invariant("spec_hash inválido"));
        }
        if self.state_before_unknown.is_some() != (self.state == RunState::Unknown) {
            return Err(DomainError::invariant("estado Unknown inconsistente"));
        }
        if self.pending_approval_id.is_some() != (self.state == RunState::WaitingApproval) {
            return Err(DomainError::invariant("pending_approval_id inconsistente"));
        }
        if self.state.is_terminal() {
            if self.finished_at.is_none() {
                return Err(DomainError::invariant("run terminal sem finished_at"));
            }
        } else if self.finished_at.is_some() || self.failure.is_some() {
            return Err(DomainError::invariant("run não terminal com término"));
        }
        if self.state == RunState::Queued && self.started_at.is_some() {
            return Err(DomainError::invariant("run em fila não pode ter iniciado"));
        }
        if self.accepted_at.is_some() {
            if self.accepted_by.is_none() || self.state != RunState::Succeeded {
                return Err(DomainError::invariant("aceitação exige run succeeded"));
            }
        } else if self.accepted_by.is_some() {
            return Err(DomainError::invariant("aceitação sem instante"));
        }
        if let Some(failure) = &self.failure {
            if self.state != RunState::Failed
                || failure.kind == FailureKind::Cancelled
                || failure.reason.as_str().is_empty()
            {
                return Err(DomainError::invariant("falha do run inconsistente"));
            }
        }
        Ok(())
    }

    /// Valida tarefa e critérios.
    pub fn validate_task(task: &str, acceptance_criteria: &[String]) -> DomainResult<()> {
        crate::model::validate_nonempty("task", task, 65_536)?;
        if acceptance_criteria.is_empty() || acceptance_criteria.len() > 64 {
            return Err(DomainError::invalid_value("acceptance_criteria"));
        }
        for criterion in acceptance_criteria {
            crate::model::validate_nonempty("acceptance_criteria", criterion, 4_096)?;
        }
        Ok(())
    }

    /// Hash canônico da spec; qualquer mudança exige novo run.
    pub fn compute_spec_hash(
        task: &str,
        acceptance_criteria: &[String],
        bot_snapshot: &BotSnapshot,
    ) -> DomainResult<ContentHash> {
        #[derive(Serialize)]
        struct RunSpec<'a> {
            task: &'a str,
            acceptance_criteria: &'a [String],
            bot_snapshot: &'a BotSnapshot,
        }
        ContentHash::compute_json(&RunSpec {
            task,
            acceptance_criteria,
            bot_snapshot,
        })
    }

    /// Aplica uma transição da máquina de estados e emite exatamente um evento.
    pub fn transition(
        &mut self,
        to: RunState,
        reason: ReasonCode,
        meta: EventMeta,
    ) -> DomainResult<DomainEvent> {
        self.validate()?;
        self.transition_validated(to, reason, meta)
    }

    fn transition_validated(
        &mut self,
        to: RunState,
        reason: ReasonCode,
        meta: EventMeta,
    ) -> DomainResult<DomainEvent> {
        if !Self::can_transition(self.state, to) {
            return Err(DomainError::invalid_transition("run", self.state, to));
        }
        let from = self.state;
        let previous_before_unknown = self.state_before_unknown;
        if to == RunState::Running && self.current_attempt_id.is_none() {
            return Err(DomainError::invariant(
                "Running exige attempt criado e vinculado",
            ));
        }
        self.state = to;
        if from == RunState::Unknown {
            self.state_before_unknown = None;
        } else if to == RunState::Unknown {
            self.state_before_unknown = Some(from);
        }
        if to == RunState::WaitingApproval && self.pending_approval_id.is_none() {
            self.state = from;
            self.state_before_unknown = previous_before_unknown;
            return Err(DomainError::invariant(
                "WaitingApproval exige approval pendente",
            ));
        }
        if from == RunState::WaitingApproval {
            self.pending_approval_id = None;
        }
        if to == RunState::Running && self.started_at.is_none() {
            self.started_at = Some(meta.occurred_at);
        }
        if to.is_terminal() {
            self.finished_at = Some(meta.occurred_at);
        }
        let mut event = DomainEvent::new(
            EventPayload::RunStateChanged { from, to, reason },
            self.bot_id,
            meta,
        )
        .for_run(self.id)
        .with_policy(self.bot_snapshot.policy.version);
        if let Some(attempt_id) = self.current_attempt_id {
            event = event.for_attempt(attempt_id);
        }
        Ok(event)
    }

    /// Tabela explícita de transições.
    pub const fn can_transition(from: RunState, to: RunState) -> bool {
        use RunState::*;
        matches!(
            (from, to),
            (Queued, Provisioning)
                | (Queued, Failed)
                | (Queued, Cancelled)
                | (Provisioning, Starting)
                | (Provisioning, Failed)
                | (Provisioning, Cancelled)
                | (Starting, Running)
                | (Starting, Failed)
                | (Starting, Cancelled)
                | (Starting, Unknown)
                | (Running, WaitingApproval)
                | (Running, BlockedHuman)
                | (Running, NeedsReview)
                | (Running, Failed)
                | (Running, Cancelled)
                | (Running, Unknown)
                | (WaitingApproval, Running)
                | (WaitingApproval, BlockedHuman)
                | (WaitingApproval, Failed)
                | (WaitingApproval, Cancelled)
                | (WaitingApproval, Unknown)
                | (BlockedHuman, Running)
                | (BlockedHuman, Failed)
                | (BlockedHuman, Cancelled)
                | (BlockedHuman, Unknown)
                | (NeedsReview, Succeeded)
                | (NeedsReview, Running)
                | (NeedsReview, Failed)
                | (NeedsReview, Cancelled)
                | (NeedsReview, Unknown)
                | (
                    Unknown,
                    Provisioning
                        | Starting
                        | Running
                        | WaitingApproval
                        | BlockedHuman
                        | NeedsReview
                        | Failed
                        | Cancelled
                )
        )
    }

    /// Registra o attempt atual quando `Starting -> Running`.
    pub fn start_attempt(
        &mut self,
        attempt_id: AttemptId,
        reason: ReasonCode,
        meta: EventMeta,
    ) -> DomainResult<DomainEvent> {
        if let Some(current) = self.current_attempt_id {
            if current != attempt_id {
                return Err(DomainError::invariant("MVP permite um attempt por run"));
            }
        } else {
            self.current_attempt_id = Some(attempt_id);
        }
        match self.transition(RunState::Running, reason, meta) {
            Ok(event) => Ok(event),
            Err(error) => {
                if self.current_attempt_id == Some(attempt_id) {
                    self.current_attempt_id = None;
                }
                Err(error)
            }
        }
    }

    /// Inicia o fluxo de aprovação; o approval já deve existir na transação.
    pub fn begin_approval(
        &mut self,
        approval_id: ApprovalId,
        meta: EventMeta,
    ) -> DomainResult<DomainEvent> {
        if self.pending_approval_id.is_some() {
            return Err(DomainError::Conflict(ConflictCode::ApprovalAlreadyDecided));
        }
        if self.state != RunState::Running {
            return Err(DomainError::invalid_transition(
                "run",
                self.state,
                RunState::WaitingApproval,
            ));
        }
        self.validate()?;
        self.pending_approval_id = Some(approval_id);
        match self.transition_validated(
            RunState::WaitingApproval,
            ReasonCode::new("approval_requested")?,
            meta,
        ) {
            Ok(event) => Ok(event),
            Err(error) => {
                self.pending_approval_id = None;
                Err(error)
            }
        }
    }

    /// Retoma o run após decisão ou expiração da aprovação.
    pub fn resolve_approval(&mut self, meta: EventMeta) -> DomainResult<DomainEvent> {
        self.transition(
            RunState::Running,
            ReasonCode::new("approval_resolved")?,
            meta,
        )
    }

    /// Retoma o run após entrada humana registrada.
    pub fn provide_human_input(&mut self, meta: EventMeta) -> DomainResult<DomainEvent> {
        self.transition(RunState::Running, ReasonCode::new("human_input")?, meta)
    }

    /// Retoma o run após revisão pedir mudanças.
    pub fn request_changes(&mut self, meta: EventMeta) -> DomainResult<DomainEvent> {
        self.transition(
            RunState::Running,
            ReasonCode::new("changes_requested")?,
            meta,
        )
    }

    /// Conclui com sucesso após artefatos e checks passarem.
    pub fn succeed(&mut self, meta: EventMeta) -> DomainResult<DomainEvent> {
        self.transition(RunState::Succeeded, ReasonCode::new("checks_passed")?, meta)
    }

    /// Falha com tipo e código sanitizado. Timeout usa `TimedOut`.
    pub fn fail(
        &mut self,
        kind: FailureKind,
        exit_code: Option<i32>,
        reason: ReasonCode,
        meta: EventMeta,
    ) -> DomainResult<DomainEvent> {
        if kind == FailureKind::Cancelled {
            return Err(DomainError::invalid_value("failure_kind"));
        }
        if !self.state.is_active() {
            return Err(DomainError::invalid_transition(
                "run",
                self.state,
                RunState::Failed,
            ));
        }
        let event = self.transition(RunState::Failed, reason.clone(), meta)?;
        self.failure = Some(FailureInfo {
            kind,
            exit_code,
            reason,
        });
        Ok(event)
    }

    /// Cancelamento humano; o coordenador emite stop do runtime.
    pub fn cancel(&mut self, actor: ActorId, meta: EventMeta) -> DomainResult<DomainEvent> {
        if matches!(actor, ActorId::Bot(_)) {
            return Err(DomainError::invalid_value("actor"));
        }
        if !self.state.is_active() {
            return Err(DomainError::invalid_transition(
                "run",
                self.state,
                RunState::Cancelled,
            ));
        }
        let event = self.transition(
            RunState::Cancelled,
            ReasonCode::new("cancelled_by_human")?,
            meta,
        )?;
        self.failure = Some(FailureInfo {
            kind: FailureKind::Cancelled,
            exit_code: None,
            reason: ReasonCode::new("cancelled_by_human")?,
        });
        Ok(event)
    }

    /// Perda de observação. Nunca é terminal e nunca significa sucesso.
    pub fn mark_unknown(
        &mut self,
        reason: ReasonCode,
        meta: EventMeta,
    ) -> DomainResult<DomainEvent> {
        self.transition(RunState::Unknown, reason, meta)
    }

    /// Traduz observação tipada do runtime em transição ou pedido de approval.
    pub fn observe_runtime(
        &mut self,
        observation: RuntimeStatus,
        meta: EventMeta,
    ) -> DomainResult<RuntimeDisposition> {
        match observation {
            RuntimeStatus::Working => {
                if self.state == RunState::Running {
                    return Ok(RuntimeDisposition::Unchanged);
                }
                Ok(RuntimeDisposition::Transitioned(self.transition(
                    RunState::Running,
                    ReasonCode::new("runtime_working")?,
                    meta,
                )?))
            }
            RuntimeStatus::Done | RuntimeStatus::Idle => {
                if self.state == RunState::NeedsReview {
                    return Ok(RuntimeDisposition::Unchanged);
                }
                Ok(RuntimeDisposition::Transitioned(self.transition(
                    RunState::NeedsReview,
                    ReasonCode::new("runtime_done")?,
                    meta,
                )?))
            }
            RuntimeStatus::Exited { code } => {
                if code == 0 {
                    Ok(RuntimeDisposition::Transitioned(self.transition(
                        RunState::NeedsReview,
                        ReasonCode::new("runtime_exited_zero")?,
                        meta,
                    )?))
                } else {
                    Ok(RuntimeDisposition::Transitioned(self.fail(
                        FailureKind::Task,
                        Some(code),
                        ReasonCode::new("runtime_exited_nonzero")?,
                        meta,
                    )?))
                }
            }
            RuntimeStatus::Blocked(reason) => match reason {
                BlockedReason::StructuredAction(payload) => {
                    Ok(RuntimeDisposition::ApprovalRequired(ActionNeed {
                        attempt_id: self.current_attempt_id,
                        payload,
                    }))
                }
                BlockedReason::Question | BlockedReason::Auth | BlockedReason::Unknown => {
                    Ok(RuntimeDisposition::Transitioned(self.transition(
                        RunState::BlockedHuman,
                        ReasonCode::new("runtime_blocked")?,
                        meta,
                    )?))
                }
            },
            RuntimeStatus::Error => Ok(RuntimeDisposition::Transitioned(self.fail(
                FailureKind::Infrastructure,
                None,
                ReasonCode::new("runtime_error")?,
                meta,
            )?)),
            RuntimeStatus::Lost => Ok(RuntimeDisposition::Transitioned(
                self.mark_unknown(ReasonCode::new("runtime_lost")?, meta)?,
            )),
        }
    }

    /// Timeout observado.
    pub fn timed_out(&mut self, meta: EventMeta) -> DomainResult<DomainEvent> {
        self.fail(
            FailureKind::TimedOut,
            None,
            ReasonCode::new("timeout")?,
            meta,
        )
    }

    /// Aceitação humana separada da conclusão técnica. É idempotente quando o
    /// mesmo humano repete o comando.
    pub fn accept(
        &mut self,
        actor: ActorId,
        now: Timestamp,
        meta: EventMeta,
    ) -> DomainResult<Option<DomainEvent>> {
        let human = match actor {
            ActorId::Human(human) => human,
            ActorId::Bot(_) => return Err(DomainError::invalid_value("actor")),
        };
        if self.state != RunState::Succeeded {
            return Err(DomainError::invalid_transition(
                "run", self.state, "accepted",
            ));
        }
        if let Some(accepted_by) = &self.accepted_by {
            if accepted_by == &human {
                return Ok(None);
            }
            return Err(DomainError::Conflict(ConflictCode::ApprovalAlreadyDecided));
        }
        if now < self.finished_at.expect("succeeded tem término") {
            return Err(DomainError::invalid_value("accepted_at"));
        }
        self.accepted_at = Some(now);
        self.accepted_by = Some(human.clone());
        Ok(Some(
            DomainEvent::new(
                EventPayload::RunAccepted {
                    run_id: self.id,
                    accepted_by: human,
                },
                self.bot_id,
                meta,
            )
            .for_run(self.id)
            .with_policy(self.bot_snapshot.policy.version),
        ))
    }

    /// Versão da política congelada.
    pub const fn policy_version(&self) -> PolicyVersion {
        self.bot_snapshot.policy.version
    }

    /// Limites congelados.
    pub const fn limits(&self) -> &RunLimits {
        &self.bot_snapshot.limits
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::{CorrelationId, EventId};
    use crate::policy::{Fence, PolicySnapshot};
    use std::collections::BTreeSet;
    use std::path::PathBuf;
    use ulid::Ulid;

    fn bot() -> Bot {
        Bot::new(
            BotId::from(Ulid::from_parts(1, 1)),
            "helper".into(),
            HumanId::new("user-1").unwrap(),
            "Instruções do bot".into(),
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
        .unwrap()
    }

    fn run() -> Run {
        Run::create(
            RunId::from(Ulid::from_parts(1, 2)),
            &bot(),
            NewRun {
                idempotency_key: IdempotencyKey::new("key-1").unwrap(),
                trigger: RunTrigger::Manual,
                task: "Tarefa".into(),
                acceptance_criteria: vec!["Critério".into()],
            },
            Timestamp::from_millis(2),
        )
        .unwrap()
    }

    fn meta(now: u64) -> EventMeta {
        EventMeta {
            event_id: EventId::from(Ulid::from_parts(1, now.into())),
            occurred_at: Timestamp::from_millis(now),
            correlation_id: CorrelationId::from(Ulid::from_parts(1, (now + 1).into())),
        }
    }

    #[test]
    fn run_rejeita_tarefa_vazia_e_snapshot_inconsistente() {
        let bot = bot();
        let invalid = Run::create(
            RunId::from(Ulid::from_parts(1, 3)),
            &bot,
            NewRun {
                idempotency_key: IdempotencyKey::new("key-2").unwrap(),
                trigger: RunTrigger::Manual,
                task: " ".into(),
                acceptance_criteria: vec!["Critério".into()],
            },
            Timestamp::from_millis(2),
        );
        assert!(invalid.is_err());
        let mut inconsistent = run();
        inconsistent.task = "Outra tarefa".into();
        assert!(inconsistent.validate().is_err());
    }

    #[test]
    fn tabela_de_transicoes_bloqueia_caminhos_proibidos() {
        assert!(RunState::Queued.can_transition_to(RunState::Provisioning));
        assert!(!RunState::Queued.can_transition_to(RunState::Running));
        assert!(!RunState::Queued.can_transition_to(RunState::Succeeded));
        assert!(!RunState::NeedsReview.can_transition_to(RunState::WaitingApproval));
        assert!(!RunState::Succeeded.can_transition_to(RunState::NeedsReview));
        assert!(RunState::Unknown.can_transition_to(RunState::Running));
        assert!(RunState::Unknown.can_transition_to(RunState::Failed));
        assert!(!RunState::Unknown.can_transition_to(RunState::Succeeded));
        assert!(!RunState::Unknown.can_transition_to(RunState::Queued));
    }

    fn to_running(value: &mut Run, now: u64) {
        value
            .transition(
                RunState::Provisioning,
                ReasonCode::new("p").unwrap(),
                meta(now),
            )
            .unwrap();
        value
            .transition(
                RunState::Starting,
                ReasonCode::new("s").unwrap(),
                meta(now + 1),
            )
            .unwrap();
        value
            .start_attempt(
                AttemptId::from(Ulid::from_parts(1, 8)),
                ReasonCode::new("r").unwrap(),
                meta(now + 2),
            )
            .unwrap();
    }

    #[test]
    fn fluxo_critico_muda_estado_e_emite_um_evento() {
        let mut value = run();
        value
            .transition(
                RunState::Provisioning,
                ReasonCode::new("preflight").unwrap(),
                meta(3),
            )
            .unwrap();
        value
            .transition(
                RunState::Starting,
                ReasonCode::new("ready").unwrap(),
                meta(4),
            )
            .unwrap();
        value
            .start_attempt(
                AttemptId::from(Ulid::from_parts(1, 8)),
                ReasonCode::new("started").unwrap(),
                meta(5),
            )
            .unwrap();
        assert_eq!(value.started_at, Some(Timestamp::from_millis(5)));
        let approval = ApprovalId::from(Ulid::from_parts(1, 9));
        value.begin_approval(approval, meta(6)).unwrap();
        assert_eq!(value.pending_approval_id, Some(approval));
        value.resolve_approval(meta(7)).unwrap();
        assert_eq!(value.pending_approval_id, None);
        value
            .transition(
                RunState::NeedsReview,
                ReasonCode::new("done").unwrap(),
                meta(8),
            )
            .unwrap();
        value.succeed(meta(9)).unwrap();
        assert!(value.state.is_terminal());
        let human = HumanId::new("user-1").unwrap();
        assert!(
            value
                .accept(
                    ActorId::Human(human.clone()),
                    Timestamp::from_millis(10),
                    meta(10)
                )
                .unwrap()
                .is_some()
        );
        assert!(
            value
                .accept(ActorId::Human(human), Timestamp::from_millis(11), meta(11))
                .unwrap()
                .is_none()
        );
        assert!(
            value
                .accept(
                    ActorId::Human(HumanId::new("user-2").unwrap()),
                    Timestamp::from_millis(11),
                    meta(11),
                )
                .is_err()
        );
    }

    #[test]
    fn idle_done_e_exit_zero_vao_para_needs_review() {
        for status in [
            RuntimeStatus::Done,
            RuntimeStatus::Idle,
            RuntimeStatus::Exited { code: 0 },
        ] {
            let mut value = run();
            to_running(&mut value, 3);
            value.observe_runtime(status, meta(6)).unwrap();
            assert_eq!(value.state, RunState::NeedsReview);
        }
    }

    #[test]
    fn bloqueio_nao_classificado_vira_blocked_human() {
        let mut value = run();
        to_running(&mut value, 3);
        let disposition = value
            .observe_runtime(RuntimeStatus::Blocked(BlockedReason::Unknown), meta(6))
            .unwrap();
        assert!(matches!(disposition, RuntimeDisposition::Transitioned(_)));
        assert_eq!(value.state, RunState::BlockedHuman);
    }

    #[test]
    fn acao_estruturada_exige_aprovacao_sem_transicao_direta() {
        let mut value = run();
        to_running(&mut value, 3);
        let payload = crate::model::approval::ActionPayload::Push {
            workspace: "/workspace".into(),
            remote: "origin".into(),
            branch: "main".into(),
            commit: "a".repeat(40),
        };
        let disposition = value
            .observe_runtime(
                RuntimeStatus::Blocked(BlockedReason::StructuredAction(payload.clone())),
                meta(6),
            )
            .unwrap();
        let RuntimeDisposition::ApprovalRequired(need) = disposition else {
            panic!("ação estruturada deveria pedir approval");
        };
        assert_eq!(need.payload, payload);
        assert_eq!(value.state, RunState::Running);
        assert!(
            value
                .transition(
                    RunState::WaitingApproval,
                    ReasonCode::new("forced").unwrap(),
                    meta(7),
                )
                .is_err()
        );
        let approval = ApprovalId::from(Ulid::from_parts(1, 9));
        value.begin_approval(approval, meta(7)).unwrap();
        assert_eq!(value.state, RunState::WaitingApproval);
    }

    #[test]
    fn timeout_resulta_em_failed_timed_out() {
        let mut value = run();
        value
            .transition(
                RunState::Provisioning,
                ReasonCode::new("p").unwrap(),
                meta(3),
            )
            .unwrap();
        value.timed_out(meta(4)).unwrap();
        assert_eq!(value.state, RunState::Failed);
        assert_eq!(value.failure.expect("falha").kind, FailureKind::TimedOut);
    }

    #[test]
    fn terminal_nao_muda_e_unknown_nao_e_sucesso() {
        let mut value = run();
        value
            .transition(
                RunState::Provisioning,
                ReasonCode::new("p").unwrap(),
                meta(3),
            )
            .unwrap();
        value
            .transition(RunState::Starting, ReasonCode::new("s").unwrap(), meta(4))
            .unwrap();
        value
            .mark_unknown(ReasonCode::new("lost").unwrap(), meta(5))
            .unwrap();
        assert_eq!(value.state_before_unknown, Some(RunState::Starting));
        value
            .transition(
                RunState::Starting,
                ReasonCode::new("observed").unwrap(),
                meta(6),
            )
            .unwrap();
        assert_eq!(value.state, RunState::Starting);
        assert_eq!(value.state_before_unknown, None);
        value.timed_out(meta(7)).unwrap();
        assert!(
            value
                .transition(
                    RunState::NeedsReview,
                    ReasonCode::new("illegal").unwrap(),
                    meta(8),
                )
                .is_err()
        );
    }
}
