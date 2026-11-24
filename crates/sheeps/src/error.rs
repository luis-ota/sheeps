//! Erros públicos, envelope JSON e mapeamento de exit codes.
//!
//! O CLI nunca imprime erros de dependência crus: SQL, caminhos sensíveis e
//! stack traces ficam fora do contrato público.

use std::{error::Error, fmt, process::ExitCode};

use serde::{Deserialize, Serialize};
use sheeps_store::StoreError;

/// Categoria estável do erro. Novos casos devem acrescentar códigos, não
/// reutilizar um código existente com outro significado.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    Usage,
    InvalidConfig,
    NotFound,
    Conflict,
    PolicyDenied,
    CoordinatorUnavailable,
    CoordinatorBusy,
    NotInitialized,
    DependencyUnavailable,
    ProtocolIncompatible,
    ApprovalExpired,
    ApprovalReplay,
    Ambiguous,
    Timeout,
    Interrupted,
    PermissionDenied,
    Io,
    Internal,
    NotImplemented,
    WaitingHuman,
}

impl ErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Usage => "usage",
            Self::InvalidConfig => "invalid_config",
            Self::NotFound => "not_found",
            Self::Conflict => "conflict",
            Self::PolicyDenied => "policy_denied",
            Self::CoordinatorUnavailable => "coordinator_unavailable",
            Self::CoordinatorBusy => "coordinator_busy",
            Self::NotInitialized => "not_initialized",
            Self::DependencyUnavailable => "dependency_unavailable",
            Self::ProtocolIncompatible => "protocol_incompatible",
            Self::ApprovalExpired => "approval_expired",
            Self::ApprovalReplay => "approval_replay",
            Self::Ambiguous => "ambiguous",
            Self::Timeout => "timeout",
            Self::Interrupted => "interrupted",
            Self::PermissionDenied => "permission_denied",
            Self::Io => "io",
            Self::Internal => "internal",
            Self::NotImplemented => "not_implemented",
            Self::WaitingHuman => "waiting_human",
        }
    }

    pub fn exit_code(self) -> u8 {
        match self {
            Self::Usage => 2,
            Self::WaitingHuman => 3,
            Self::Timeout => 5,
            Self::Interrupted => 130,
            _ => 4,
        }
    }
}

/// Erro da aplicação, seguro para atravessar o IPC local.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppError {
    pub code: ErrorCode,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    pub retryable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

impl AppError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            hint: None,
            retryable: false,
            request_id: None,
        }
    }

    pub fn usage(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Usage, message)
    }

    pub fn not_found(what: &str) -> Self {
        Self::new(ErrorCode::NotFound, format!("{what} não encontrado"))
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Conflict, message)
    }

    pub fn policy(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::PolicyDenied, message)
    }

    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    pub fn retryable(mut self, retryable: bool) -> Self {
        self.retryable = retryable;
        self
    }

    pub fn with_request_id(mut self, request_id: impl Into<String>) -> Self {
        self.request_id = Some(request_id.into());
        self
    }

    pub fn internal() -> Self {
        Self::new(ErrorCode::Internal, "erro interno")
    }

    pub fn exit_code(&self) -> ExitCode {
        ExitCode::from(self.code.exit_code())
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl Error for AppError {}

impl From<std::io::Error> for AppError {
    fn from(_: std::io::Error) -> Self {
        Self::new(ErrorCode::Io, "operação de E/S falhou").retryable(true)
    }
}

impl From<serde_json::Error> for AppError {
    fn from(_: serde_json::Error) -> Self {
        Self::new(ErrorCode::Internal, "resposta JSON inválida")
    }
}

impl From<StoreError> for AppError {
    fn from(error: StoreError) -> Self {
        match error {
            StoreError::InvalidPath(_) => {
                Self::new(ErrorCode::InvalidConfig, "caminho de store inválido")
            }
            StoreError::Unimplemented(_) => Self::new(
                ErrorCode::DependencyUnavailable,
                "store SQLite ainda não expõe a API necessária",
            )
            .with_hint("use o adaptador provisório documentado em crates/sheeps/INTEGRATION.md"),
        }
    }
}

/// Envelope público de erro usado no stdout JSON e no IPC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorEnvelope {
    pub error: AppError,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_code_publico_esta_estavel() {
        assert_eq!(ErrorCode::Usage.exit_code(), 2);
        assert_eq!(ErrorCode::WaitingHuman.exit_code(), 3);
        assert_eq!(ErrorCode::PolicyDenied.exit_code(), 4);
        assert_eq!(ErrorCode::Timeout.exit_code(), 5);
        assert_eq!(ErrorCode::Interrupted.exit_code(), 130);
    }

    #[test]
    fn erro_de_io_nao_vaza_caminho() {
        let error: AppError = std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "/home/pessoa/segredo",
        )
        .into();
        assert!(!error.message.contains("/home/pessoa"));
        assert_eq!(error.code, ErrorCode::Io);
    }

    #[test]
    fn envelope_faz_roundtrip_json() {
        let envelope = ErrorEnvelope {
            error: AppError::policy("ação bloqueada")
                .with_hint("revise a cerca")
                .with_request_id("01ARZ3NDEKTSV4RRFFQ69G5FAV"),
        };
        let json = serde_json::to_string(&envelope).expect("serializável");
        let back: ErrorEnvelope = serde_json::from_str(&json).expect("desserializável");
        assert_eq!(back, envelope);
    }
}
