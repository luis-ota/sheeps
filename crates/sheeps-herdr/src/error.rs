//! Erros tipados do adaptador Herdr.
//!
//! A classificação usa `data.kind` do JSON-RPC, nunca o texto de `message`.
//! Conteúdo de terminal, argv e ambiente não são incluídos nos erros.

use thiserror::Error;

/// Erros do adaptador do `herdr-core`.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum HerdrError {
    /// O runtime ou uma capacidade opcional não está disponível.
    #[error("herdr-core indisponível: {0}")]
    Unavailable(String),

    /// Falha de transporte, EOF ou subprocesso `hc connect`.
    #[error("falha de transporte do herdr-core: {0}")]
    Transport(String),

    /// Timeout local. O Core pode ter executado a operação.
    #[error("timeout em {method} (request {request_id}); resultado ambíguo")]
    Timeout {
        /// Método JSON-RPC.
        method: String,
        /// ID da requisição JSON-RPC.
        request_id: u64,
    },

    /// Uma operação não idempotente teve resultado incerto.
    #[error("resultado ambíguo em {method} (request {request_id}); reconcilie antes de repetir")]
    AmbiguousOperation {
        /// Método JSON-RPC.
        method: String,
        /// ID da requisição JSON-RPC.
        request_id: u64,
    },

    /// A conexão precisa de uma nova leitura autoritativa antes de operar.
    #[error("reconciliação necessária: {0}")]
    ReconcileRequired(String),

    /// Geração de protocolo incompatível.
    #[error("geração de protocolo {found} não suportada; esperada {expected}")]
    UnsupportedProtocolGeneration {
        /// Geração anunciada pelo Core.
        found: u32,
        /// Geração suportada pelo cliente.
        expected: u32,
    },

    /// Versão do Core abaixo da mínima suportada.
    #[error("versão do core {found} não suportada; mínima {minimum}")]
    UnsupportedCoreVersion {
        /// Versão anunciada pelo Core.
        found: String,
        /// Versão mínima suportada.
        minimum: String,
    },

    /// Versão acima da matriz testada em modo estrito.
    #[error("versão do core {found} ainda não testada (testada: {tested})")]
    UntestedCoreVersion {
        /// Versão anunciada pelo Core.
        found: String,
        /// Versão mais alta validada.
        tested: String,
    },

    /// Método obrigatório ausente no `hello`.
    #[error("capacidade obrigatória ausente: {0}")]
    MissingCapability(String),

    /// Erro JSON-RPC preservando metadados estáveis.
    #[error("erro JSON-RPC {kind} (code {code}, request {request_id}): {message}")]
    Rpc {
        /// Código JSON-RPC.
        code: i64,
        /// `data.kind` estável, quando presente.
        kind: String,
        /// Mensagem do Core; não contém saída de terminal.
        message: String,
        /// Dica do Core, quando presente.
        hint: Option<String>,
        /// ID da requisição.
        request_id: u64,
    },

    /// Terminal não encontrado.
    #[error("terminal desconhecido: {0}")]
    UnknownTerminal(crate::model::TerminalRef),

    /// Máquina permanente desconhecida ou sem alias atual.
    #[error("máquina desconhecida: {0}")]
    MachineUnknown(String),

    /// Parâmetros locais inválidos.
    #[error("parâmetros inválidos: {0}")]
    InvalidParams(String),

    /// Conflito de labels, turno ou identidade.
    #[error("conflito: {0}")]
    Conflict(String),

    /// O terminal está bloqueado pelo programa.
    #[error("terminal bloqueado: {0}")]
    Blocked(String),

    /// O estado observado não corresponde ao esperado.
    #[error("status não corresponde ao esperado: {0}")]
    StatusMismatch(String),

    /// Nome de terminal duplicado no Core.
    #[error("nome de terminal já está em uso")]
    NameTaken,

    /// O spawn não conseguiu iniciar o programa.
    #[error("spawn falhou: {0}")]
    SpawnFailed(String),

    /// O spawn inicial está pendente e não deve ser repetido.
    #[error("spawn pendente; reconcilie ou cancele explicitamente")]
    SpawnPending(crate::model::TerminalRef),

    /// O terminal já terminou.
    #[error("terminal já terminou")]
    Finished,

    /// Operação exige modo framed, fora do cliente plain MVP.
    #[error("operação exige modo framed: {0}")]
    NeedsFramed(String),

    /// Attach interativo exige TTY.
    #[error("attach interativo exige TTY")]
    RequiresTty,

    /// O cancelamento não observou o fim de toda a árvore.
    #[error("cancelamento incompleto: {0}")]
    CleanupIncomplete(String),

    /// Erro interno do adaptador.
    #[error("erro interno do adaptador: {0}")]
    Internal(String),
}

impl HerdrError {
    /// Identificador estável para logs e CLI.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Unavailable(_) => "unavailable",
            Self::Transport(_) => "transport",
            Self::Timeout { .. } => "timeout",
            Self::AmbiguousOperation { .. } => "ambiguous",
            Self::ReconcileRequired(_) => "reconcile_required",
            Self::UnsupportedProtocolGeneration { .. } => "unsupported_generation",
            Self::UnsupportedCoreVersion { .. } => "unsupported_version",
            Self::UntestedCoreVersion { .. } => "untested_version",
            Self::MissingCapability(_) => "missing_capability",
            Self::Rpc { .. } => "rpc_error",
            Self::UnknownTerminal(_) => "not_found",
            Self::MachineUnknown(_) => "machine_unknown",
            Self::InvalidParams(_) => "invalid_params",
            Self::Conflict(_) => "conflict",
            Self::Blocked(_) => "blocked",
            Self::StatusMismatch(_) => "status_mismatch",
            Self::NameTaken => "name_taken",
            Self::SpawnFailed(_) => "spawn_failed",
            Self::SpawnPending(_) => "spawn_pending",
            Self::Finished => "finished",
            Self::NeedsFramed(_) => "needs_framed",
            Self::RequiresTty => "requires_tty",
            Self::CleanupIncomplete(_) => "cleanup_incomplete",
            Self::Internal(_) => "internal",
        }
    }

    /// ID JSON-RPC, quando disponível.
    pub fn request_id(&self) -> Option<u64> {
        match self {
            Self::Timeout { request_id, .. }
            | Self::AmbiguousOperation { request_id, .. }
            | Self::Rpc { request_id, .. } => Some(*request_id),
            _ => None,
        }
    }

    /// Se a operação deve ser reconciliada antes de qualquer retry.
    pub fn requires_reconciliation(&self) -> bool {
        matches!(
            self,
            Self::Timeout { .. }
                | Self::AmbiguousOperation { .. }
                | Self::ReconcileRequired(_)
                | Self::SpawnPending(_)
        )
    }

    /// Se o erro representa um terminal ausente após um bind já confirmado.
    pub fn is_not_found(&self) -> bool {
        matches!(self, Self::UnknownTerminal(_)) || self.rpc_kind() == Some("not_found")
    }

    pub(crate) fn rpc_kind(&self) -> Option<&str> {
        match self {
            Self::Rpc { kind, .. } => Some(kind),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifica_timeout_como_ambiguo() {
        let err = HerdrError::Timeout {
            method: "terminal.send".into(),
            request_id: 9,
        };
        assert!(err.requires_reconciliation());
        assert_eq!(err.request_id(), Some(9));
        assert_eq!(err.kind(), "timeout");
    }

    #[test]
    fn nao_confunde_mensagem_com_kind() {
        let err = HerdrError::Rpc {
            code: -32000,
            kind: "not_found".into(),
            message: "texto livre".into(),
            hint: None,
            request_id: 2,
        };
        assert!(err.is_not_found());
    }
}
