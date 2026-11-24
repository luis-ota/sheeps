//! Fatos de domínio append-only, tipados e sem payload livre.

use serde::{Deserialize, Serialize};

use crate::ids::{
    ApprovalId, ArtifactId, AttemptId, BotId, CorrelationId, EventId, MemoryId, RunId, ScheduleId,
};
use crate::model::approval::ApprovalScope;
use crate::model::artifact::ArtifactKind;
use crate::model::attempt::FinishReason;
use crate::model::memory::{MemoryKind, MemoryOrigin, MemoryScope, Verification};
use crate::model::run::{RunState, RunTrigger};
use crate::model::schedule::{ScheduleState, ScheduleTrigger};
use crate::model::{HumanId, ReasonCode};
use crate::policy::{Action, PolicyVersion};
use crate::time::Timestamp;

/// Metadados fornecidos pelo chamador através do relógio e do gerador de IDs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventMeta {
    /// ID único do fato.
    pub event_id: EventId,
    /// Instante do fato.
    pub occurred_at: Timestamp,
    /// Correlação da operação.
    pub correlation_id: CorrelationId,
}

/// Envelope comum de todos os eventos.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DomainEvent {
    /// Identidade ordenável do evento.
    pub event_id: EventId,
    /// Instante em milissegundos desde Unix epoch.
    pub occurred_at: Timestamp,
    /// Correlação da operação que produziu o fato.
    pub correlation_id: CorrelationId,
    /// Bot relacionado ao fato.
    pub bot_id: BotId,
    /// Run relacionado, quando aplicável.
    pub run_id: Option<RunId>,
    /// Attempt relacionado, quando aplicável.
    pub attempt_id: Option<AttemptId>,
    /// Versão da política em vigor, quando aplicável.
    pub policy_version: Option<PolicyVersion>,
    /// Conteúdo tipado do fato.
    pub payload: EventPayload,
}

impl DomainEvent {
    /// Cria um evento de bot com metadados explícitos.
    pub fn new(payload: EventPayload, bot_id: BotId, meta: EventMeta) -> Self {
        Self {
            event_id: meta.event_id,
            occurred_at: meta.occurred_at,
            correlation_id: meta.correlation_id,
            bot_id,
            run_id: None,
            attempt_id: None,
            policy_version: None,
            payload,
        }
    }

    /// Relaciona o evento a um run.
    pub const fn for_run(mut self, run_id: RunId) -> Self {
        self.run_id = Some(run_id);
        self
    }

    /// Relaciona o evento a um attempt.
    pub const fn for_attempt(mut self, attempt_id: AttemptId) -> Self {
        self.attempt_id = Some(attempt_id);
        self
    }

    /// Registra a versão da política em vigor.
    pub const fn with_policy(mut self, version: PolicyVersion) -> Self {
        self.policy_version = Some(version);
        self
    }

    /// Retorna o tipo estável do evento.
    pub const fn kind(&self) -> EventKind {
        self.payload.kind()
    }
}

/// Tipo estável de um fato, útil para filtros e métricas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    /// Bot criado.
    BotCreated,
    /// Bot atualizado.
    BotUpdated,
    /// Bot arquivado.
    BotArchived,
    /// Run criado.
    RunCreated,
    /// Estado do run mudou.
    RunStateChanged,
    /// Run aceito por um humano.
    RunAccepted,
    /// Attempt iniciou.
    AttemptStarted,
    /// Attempt terminou.
    AttemptFinished,
    /// Aprovação solicitada.
    ApprovalRequested,
    /// Aprovação decidida.
    ApprovalDecided,
    /// Aprovação consumida.
    ApprovalConsumed,
    /// Aprovação expirou.
    ApprovalExpired,
    /// Aprovação substituída por outro payload.
    ApprovalSuperseded,
    /// Artefato registrado.
    ArtifactRecorded,
    /// Memória registrada.
    MemoryRecorded,
    /// Memória verificada ou rejeitada.
    MemoryVerified,
    /// Memória arquivada.
    MemoryArchived,
    /// Schedule criado.
    ScheduleCreated,
    /// Estado do schedule mudou.
    ScheduleStateChanged,
    /// Ocorrência de schedule processada.
    ScheduleFired,
}

/// Payload tipado. A tag `type` e o campo `data` fecham o schema JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type", content = "data")]
pub enum EventPayload {
    /// Bot criado.
    BotCreated { bot_id: BotId },
    /// Configuração do bot atualizada.
    BotUpdated {
        /// Bot atualizado.
        bot_id: BotId,
        /// Nova versão da política.
        policy_version: PolicyVersion,
    },
    /// Bot arquivado.
    BotArchived {
        /// Bot arquivado.
        bot_id: BotId,
    },
    /// Run criado; registra apenas a spec canônica, nunca a tarefa.
    RunCreated {
        /// Run criado.
        run_id: RunId,
        /// Gatilho sem prompt.
        trigger: RunTrigger,
        /// Hash de tarefa, critérios e snapshot.
        spec_hash: crate::hash::ContentHash,
    },
    /// Mudança de estado do run.
    RunStateChanged {
        /// Estado anterior.
        from: RunState,
        /// Novo estado.
        to: RunState,
        /// Código curto de motivo.
        reason: ReasonCode,
    },
    /// Aceitação humana separada da conclusão técnica.
    RunAccepted {
        /// Run aceito.
        run_id: RunId,
        /// Humano que aceitou.
        accepted_by: HumanId,
    },
    /// Attempt iniciou.
    AttemptStarted {
        /// Attempt iniciado.
        attempt_id: AttemptId,
        /// Número do attempt.
        number: u8,
    },
    /// Attempt terminou.
    AttemptFinished {
        /// Attempt terminado.
        attempt_id: AttemptId,
        /// Motivo estruturado do término.
        finish_reason: FinishReason,
    },
    /// Pedido de aprovação sem o payload externo.
    ApprovalRequested {
        /// Aprovação solicitada.
        approval_id: ApprovalId,
        /// Attempt que pediu a ação.
        attempt_id: AttemptId,
        /// Tipo da ação.
        action: Action,
        /// Hash do payload exato.
        payload_hash: crate::hash::ContentHash,
        /// Escopo solicitado.
        scope: ApprovalScope,
        /// Expiração absoluta.
        expires_at: Timestamp,
        /// Código curto do motivo.
        reason_code: ReasonCode,
        /// Versão da política.
        policy_version: PolicyVersion,
    },
    /// Decisão humana registrada.
    ApprovalDecided {
        /// Aprovação decidida.
        approval_id: ApprovalId,
        /// Humano que decidiu.
        decided_by: HumanId,
        /// Status resultante.
        status: crate::model::approval::ApprovalStatus,
        /// Justificativa curta.
        decision_reason: ReasonCode,
    },
    /// Payload aprovado foi consumido.
    ApprovalConsumed {
        /// Aprovação consumida.
        approval_id: ApprovalId,
        /// Hash exato consumido.
        payload_hash: crate::hash::ContentHash,
        /// Escopo aplicado.
        scope: ApprovalScope,
    },
    /// Aprovação expirou.
    ApprovalExpired {
        /// Aprovação expirada.
        approval_id: ApprovalId,
    },
    /// Aprovação substituída por um payload diferente.
    ApprovalSuperseded {
        /// Aprovação substituída.
        approval_id: ApprovalId,
        /// Nova aprovação que a substitui.
        superseded_by: ApprovalId,
    },
    /// Artefato registrado, sem conteúdo binário.
    ArtifactRecorded {
        /// Artefato registrado.
        artifact_id: ArtifactId,
        /// Attempt produtor.
        attempt_id: AttemptId,
        /// Tipo do artefato.
        kind: ArtifactKind,
        /// Hash do conteúdo.
        content_hash: crate::hash::ContentHash,
        /// Tamanho em bytes.
        size_bytes: u64,
    },
    /// Memória registrada, sem conteúdo.
    MemoryRecorded {
        /// Memória registrada.
        memory_id: MemoryId,
        /// Escopo da memória.
        scope: MemoryScope,
        /// Tipo da memória.
        kind: MemoryKind,
        /// Origem sem conteúdo.
        origin: MemoryOrigin,
        /// Confiança inicial.
        confidence: u8,
        /// Verificação inicial.
        verification: Verification,
    },
    /// Memória verificada ou rejeitada por humano.
    MemoryVerified {
        /// Memória revisada.
        memory_id: MemoryId,
        /// Humano revisor.
        verified_by: HumanId,
        /// Resultado da revisão.
        verification: Verification,
    },
    /// Memória arquivada.
    MemoryArchived {
        /// Memória arquivada.
        memory_id: MemoryId,
    },
    /// Schedule criado.
    ScheduleCreated {
        /// Schedule criado.
        schedule_id: ScheduleId,
    },
    /// Estado do schedule mudou.
    ScheduleStateChanged {
        /// Schedule alterado.
        schedule_id: ScheduleId,
        /// Estado anterior.
        from: ScheduleState,
        /// Novo estado.
        to: ScheduleState,
    },
    /// Ocorrência de schedule processada.
    ScheduleFired {
        /// Chave única da ocorrência.
        occurrence: crate::model::OccurrenceKey,
        /// Resultado do processamento.
        outcome: ScheduleOutcome,
    },
}

impl EventPayload {
    /// Retorna o tipo estável do payload.
    pub const fn kind(&self) -> EventKind {
        match self {
            Self::BotCreated { .. } => EventKind::BotCreated,
            Self::BotUpdated { .. } => EventKind::BotUpdated,
            Self::BotArchived { .. } => EventKind::BotArchived,
            Self::RunCreated { .. } => EventKind::RunCreated,
            Self::RunStateChanged { .. } => EventKind::RunStateChanged,
            Self::RunAccepted { .. } => EventKind::RunAccepted,
            Self::AttemptStarted { .. } => EventKind::AttemptStarted,
            Self::AttemptFinished { .. } => EventKind::AttemptFinished,
            Self::ApprovalRequested { .. } => EventKind::ApprovalRequested,
            Self::ApprovalDecided { .. } => EventKind::ApprovalDecided,
            Self::ApprovalConsumed { .. } => EventKind::ApprovalConsumed,
            Self::ApprovalExpired { .. } => EventKind::ApprovalExpired,
            Self::ApprovalSuperseded { .. } => EventKind::ApprovalSuperseded,
            Self::ArtifactRecorded { .. } => EventKind::ArtifactRecorded,
            Self::MemoryRecorded { .. } => EventKind::MemoryRecorded,
            Self::MemoryVerified { .. } => EventKind::MemoryVerified,
            Self::MemoryArchived { .. } => EventKind::MemoryArchived,
            Self::ScheduleCreated { .. } => EventKind::ScheduleCreated,
            Self::ScheduleStateChanged { .. } => EventKind::ScheduleStateChanged,
            Self::ScheduleFired { .. } => EventKind::ScheduleFired,
        }
    }

    /// Retorna o tipo da ação, exclusivamente para eventos de aprovação.
    pub fn approval_action(&self) -> Option<Action> {
        match self {
            Self::ApprovalRequested { action, .. } => Some(*action),
            _ => None,
        }
    }
}

/// Resultado do processamento de uma ocorrência de schedule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleOutcome {
    /// Um run deve ser criado para a ocorrência.
    Fire,
    /// A ocorrência foi perdida e ignorada.
    Skip,
}

/// Helper para testes e adaptadores construírem metadados sem IDs globais.
pub fn event_meta(
    event_id: EventId,
    occurred_at: Timestamp,
    correlation_id: CorrelationId,
) -> EventMeta {
    EventMeta {
        event_id,
        occurred_at,
        correlation_id,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hash::ContentHash;
    use crate::model::approval::{ActionPayload, ApprovalStatus};
    use crate::model::memory::{MemoryKind, MemoryScope, Verification};
    use ulid::Ulid;

    fn id<T: From<Ulid>>(value: u64) -> T {
        T::from(Ulid::from_parts(1, value))
    }

    #[test]
    fn todos_os_payloads_fazem_roundtrip_json() {
        let bot: BotId = id(1);
        let run: RunId = id(2);
        let attempt: AttemptId = id(3);
        let approval: ApprovalId = id(4);
        let artifact: ArtifactId = id(5);
        let memory: MemoryId = id(6);
        let schedule: ScheduleId = id(7);
        let human = HumanId::new("user-1").unwrap();
        let reason = ReasonCode::new("requested").unwrap();
        let payloads = [
            EventPayload::BotCreated { bot_id: bot },
            EventPayload::BotUpdated {
                bot_id: bot,
                policy_version: PolicyVersion::new(1),
            },
            EventPayload::BotArchived { bot_id: bot },
            EventPayload::RunCreated {
                run_id: run,
                trigger: RunTrigger::Manual,
                spec_hash: ContentHash::compute_bytes(b"spec"),
            },
            EventPayload::RunStateChanged {
                from: RunState::Running,
                to: RunState::NeedsReview,
                reason: reason.clone(),
            },
            EventPayload::RunAccepted {
                run_id: run,
                accepted_by: human.clone(),
            },
            EventPayload::AttemptStarted {
                attempt_id: attempt,
                number: 1,
            },
            EventPayload::AttemptFinished {
                attempt_id: attempt,
                finish_reason: FinishReason::Exited(0),
            },
            EventPayload::ApprovalRequested {
                approval_id: approval,
                attempt_id: attempt,
                action: Action::Deploy,
                payload_hash: ContentHash::compute_bytes(b"payload"),
                scope: ApprovalScope::Once,
                expires_at: Timestamp::from_millis(20),
                reason_code: reason.clone(),
                policy_version: PolicyVersion::new(1),
            },
            EventPayload::ApprovalDecided {
                approval_id: approval,
                decided_by: human.clone(),
                status: ApprovalStatus::ApprovedOnce,
                decision_reason: reason.clone(),
            },
            EventPayload::ApprovalConsumed {
                approval_id: approval,
                payload_hash: ContentHash::compute_bytes(b"payload"),
                scope: ApprovalScope::Once,
            },
            EventPayload::ApprovalExpired {
                approval_id: approval,
            },
            EventPayload::ApprovalSuperseded {
                approval_id: approval,
                superseded_by: id(8),
            },
            EventPayload::ArtifactRecorded {
                artifact_id: artifact,
                attempt_id: attempt,
                kind: ArtifactKind::Report,
                content_hash: ContentHash::compute_bytes(b"artifact"),
                size_bytes: 10,
            },
            EventPayload::MemoryRecorded {
                memory_id: memory,
                scope: MemoryScope::Bot(bot),
                kind: MemoryKind::Fact,
                origin: MemoryOrigin::External,
                confidence: 10,
                verification: Verification::Unverified,
            },
            EventPayload::MemoryVerified {
                memory_id: memory,
                verified_by: human,
                verification: Verification::Verified,
            },
            EventPayload::MemoryArchived { memory_id: memory },
            EventPayload::ScheduleCreated {
                schedule_id: schedule,
            },
            EventPayload::ScheduleStateChanged {
                schedule_id: schedule,
                from: ScheduleState::Enabled,
                to: ScheduleState::Paused,
            },
            EventPayload::ScheduleFired {
                occurrence: crate::model::OccurrenceKey {
                    schedule_id: schedule,
                    scheduled_for: Timestamp::from_millis(10),
                },
                outcome: ScheduleOutcome::Skip,
            },
        ];
        let meta = event_meta(id(100), Timestamp::from_millis(1), id(101));
        for payload in payloads {
            let event = DomainEvent::new(payload.clone(), bot, meta).for_run(run);
            let encoded = serde_json::to_string(&event).unwrap();
            let decoded: DomainEvent = serde_json::from_str(&encoded).unwrap();
            assert_eq!(decoded, event);
            assert_eq!(decoded.kind(), payload.kind());
        }
    }

    #[test]
    fn debug_do_evento_nao_vaza_payload_externo() {
        let payload = ActionPayload::Push {
            workspace: "/workspace/private".into(),
            remote: "origin".into(),
            branch: "secret-branch".into(),
            commit: "a".repeat(40),
        };
        let event = EventPayload::ApprovalRequested {
            approval_id: id(1),
            attempt_id: id(2),
            action: payload.action(),
            payload_hash: ContentHash::compute_json(&payload).unwrap(),
            scope: ApprovalScope::Run,
            expires_at: Timestamp::from_millis(10),
            reason_code: ReasonCode::new("external_write").unwrap(),
            policy_version: PolicyVersion::new(1),
        };
        let rendered = format!("{event:?}");
        assert!(!rendered.contains("secret-branch"));
        assert!(!rendered.contains("/workspace/private"));
    }
}
