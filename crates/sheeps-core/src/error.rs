//! Erros de domínio tipados, estáveis e seguros para logs.

use std::fmt;

use thiserror::Error;

use crate::ids::ApprovalId;
use crate::policy::{Action, PolicyVersion};

/// Erro de domínio. Nenhuma variante embute prompts, payloads, segredos ou
/// mensagens brutas de adaptadores.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DomainError {
    /// Valor recebido fora do contrato; somente o nome do campo é registrado.
    #[error("valor inválido no campo {field}")]
    InvalidValue { field: &'static str },

    /// Transição proibida na máquina de estados.
    #[error("transição inválida para {entity}: {from} -> {to}")]
    InvalidTransition {
        entity: &'static str,
        from: String,
        to: String,
    },

    /// Entidade persistida não encontrada.
    #[error("{entity} não encontrada: {id}")]
    NotFound { entity: &'static str, id: String },

    /// Conflito de concorrência ou idempotência.
    #[error("conflito de domínio: {0}")]
    Conflict(ConflictCode),

    /// A política nega a ação.
    #[error("política {policy_version} nega a ação {action}")]
    PolicyDenied {
        action: Action,
        policy_version: PolicyVersion,
    },

    /// A ação só pode ocorrer com aprovação humana.
    #[error("aprovação humana necessária para {action}")]
    ApprovalRequired { action: Action },

    /// A aprovação não está mais dentro do prazo.
    #[error("aprovação expirada: {approval_id}")]
    ApprovalExpired { approval_id: ApprovalId },

    /// O hash do payload não corresponde ao aprovado.
    #[error("payload diferente da aprovação: {approval_id}")]
    ApprovalPayloadMismatch { approval_id: ApprovalId },

    /// Um bot nunca pode decidir uma aprovação.
    #[error("somente um humano pode decidir aprovações")]
    NotHumanApprover,

    /// Falha sanitizada de runtime.
    #[error("falha de runtime na operação {operation}")]
    RuntimeFailure {
        operation: &'static str,
        retryable: bool,
    },

    /// Falha sanitizada de persistência.
    #[error("falha de store na operação {operation}")]
    StoreFailure {
        operation: &'static str,
        retryable: bool,
    },

    /// O gerador de IDs não conseguiu produzir uma identidade.
    #[error("geração de ID falhou")]
    IdGenerationFailed,

    /// Invariante interna violada; a mensagem é sempre estática e segura.
    #[error("invariante violada: {0}")]
    InvariantViolated(&'static str),
}

/// Códigos estáveis de conflito.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum ConflictCode {
    /// O bot já possui um run ativo.
    #[error("bot ocupado")]
    BotBusy,
    /// A mesma chave de idempotência foi usada com outra spec.
    #[error("chave de idempotência com spec diferente")]
    IdempotencyMismatch,
    /// Uma ocorrência de schedule se sobreporia a outra.
    #[error("sobreposição de schedule")]
    ScheduleOverlap,
    /// A aprovação já recebeu uma decisão.
    #[error("aprovação já decidida")]
    ApprovalAlreadyDecided,
}

/// Resultado padrão do domínio.
pub type DomainResult<T> = Result<T, DomainError>;

impl DomainError {
    /// Cria um erro de valor inválido sem incluir o valor recebido.
    pub const fn invalid_value(field: &'static str) -> Self {
        Self::InvalidValue { field }
    }

    /// Cria um erro de transição inválida.
    pub fn invalid_transition(
        entity: &'static str,
        from: impl fmt::Debug,
        to: impl fmt::Debug,
    ) -> Self {
        Self::InvalidTransition {
            entity,
            from: format!("{from:?}"),
            to: format!("{to:?}"),
        }
    }

    /// Cria um erro de entidade não encontrada.
    pub fn not_found(entity: &'static str, id: impl fmt::Display) -> Self {
        Self::NotFound {
            entity,
            id: id.to_string(),
        }
    }

    /// Cria um erro de invariante com explicação estática segura.
    pub const fn invariant(message: &'static str) -> Self {
        Self::InvariantViolated(message)
    }

    /// Código estável para integração e telemetria.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::InvalidValue { .. } => "invalid_value",
            Self::InvalidTransition { .. } => "invalid_transition",
            Self::NotFound { .. } => "not_found",
            Self::Conflict(_) => "conflict",
            Self::PolicyDenied { .. } => "policy_denied",
            Self::ApprovalRequired { .. } => "approval_required",
            Self::ApprovalExpired { .. } => "approval_expired",
            Self::ApprovalPayloadMismatch { .. } => "approval_payload_mismatch",
            Self::NotHumanApprover => "not_human_approver",
            Self::RuntimeFailure { .. } => "runtime_failure",
            Self::StoreFailure { .. } => "store_failure",
            Self::IdGenerationFailed => "id_generation_failed",
            Self::InvariantViolated(_) => "invariant_violated",
        }
    }

    /// Se uma nova tentativa da mesma operação pode ser segura.
    pub const fn retryable(&self) -> bool {
        match self {
            Self::RuntimeFailure { retryable, .. } | Self::StoreFailure { retryable, .. } => {
                *retryable
            }
            Self::Conflict(ConflictCode::BotBusy | ConflictCode::ScheduleOverlap) => true,
            _ => false,
        }
    }

    /// Orientação curta e segura para operadores/CLI.
    pub const fn hint(&self) -> &'static str {
        match self {
            Self::InvalidValue { .. } => "corrija o campo indicado",
            Self::InvalidTransition { .. } => "recarregue o agregado antes de continuar",
            Self::NotFound { .. } => "verifique o identificador informado",
            Self::Conflict(ConflictCode::BotBusy) => "aguarde o run ativo terminar",
            Self::Conflict(ConflictCode::IdempotencyMismatch) => "use outra chave para outra spec",
            Self::Conflict(ConflictCode::ScheduleOverlap) => "aguarde a ocorrência anterior",
            Self::Conflict(ConflictCode::ApprovalAlreadyDecided) => "consulte a decisão registrada",
            Self::PolicyDenied { .. } => "não tente contornar a política",
            Self::ApprovalRequired { .. } => "solicite aprovação humana",
            Self::ApprovalExpired { .. } => "crie uma nova aprovação",
            Self::ApprovalPayloadMismatch { .. } => "crie uma aprovação para o novo payload",
            Self::NotHumanApprover => "autentique um aprovador humano",
            Self::RuntimeFailure { retryable, .. } => {
                if *retryable {
                    "reconciliar antes de repetir"
                } else {
                    "verifique o adaptador de runtime"
                }
            }
            Self::StoreFailure { retryable, .. } => {
                if *retryable {
                    "repita a transação após reconciliar"
                } else {
                    "verifique a integridade do store"
                }
            }
            Self::IdGenerationFailed => "verifique o gerador de IDs",
            Self::InvariantViolated(_) => "registre o incidente sem expor dados do run",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::BotId;
    use crate::policy::Fence;

    #[test]
    fn erros_nao_incluem_valor_recebido() {
        let error = DomainError::invalid_value("task");
        let rendered = format!("{error:?} {error}");
        assert!(!rendered.contains("prompt-sensível"));
        assert_eq!(error.code(), "invalid_value");
    }

    #[test]
    fn codificacao_e_orientacao_sao_estaveis() {
        let error = DomainError::PolicyDenied {
            action: Action::Deploy,
            policy_version: PolicyVersion::new(3),
        };
        assert_eq!(error.code(), "policy_denied");
        assert!(!error.retryable());
        assert_eq!(error.hint(), "não tente contornar a política");
        assert!(!format!("{error}").contains("Deploy {"));
    }

    #[test]
    fn conflitos_sabem_quando_podem_ser_repetidos() {
        assert!(DomainError::Conflict(ConflictCode::BotBusy).retryable());
        assert!(!DomainError::Conflict(ConflictCode::IdempotencyMismatch).retryable());
        assert!(
            DomainError::StoreFailure {
                operation: "commit",
                retryable: true,
            }
            .retryable()
        );
    }

    #[test]
    fn fence_e_compilavel_no_teste_de_importacao() {
        assert_eq!(Fence::Read.as_str(), "read");
        assert_ne!(
            BotId::from_ulid(ulid::Ulid::nil()),
            BotId::from_ulid(ulid::Ulid::from_parts(0, 1))
        );
    }
}
