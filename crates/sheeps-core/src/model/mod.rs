//! Agregados e valores do domínio. Todos os construtores validam invariantes;
//! adaptadores devem chamar `validate()` ao reidratar registros persistidos.

pub mod approval;
pub mod artifact;
pub mod attempt;
pub mod bot;
pub mod memory;
pub mod run;
pub mod schedule;

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::error::{DomainError, DomainResult};
use crate::ids::BotId;

pub use approval::*;
pub use artifact::*;
pub use attempt::*;
pub use bot::*;
pub use memory::*;
pub use run::*;
pub use schedule::*;

/// Tamanho máximo de uma chave de idempotência.
pub const MAX_IDEMPOTENCY_KEY_LEN: usize = 128;
/// Tamanho máximo de uma identidade humana opaca.
pub const MAX_HUMAN_ID_LEN: usize = 256;
/// Tamanho máximo de um código de motivo.
pub const MAX_REASON_CODE_LEN: usize = 96;

/// Chave não vazia e limitada, sem espaços ou marcadores de segredo.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct IdempotencyKey(String);

impl IdempotencyKey {
    /// Valida e cria uma chave de idempotência.
    pub fn new(raw: impl Into<String>) -> DomainResult<Self> {
        let raw = raw.into();
        validate_short_token("idempotency_key", &raw, MAX_IDEMPOTENCY_KEY_LEN)?;
        if contains_secret_marker(&raw) {
            return Err(DomainError::invalid_value("idempotency_key"));
        }
        Ok(Self(raw))
    }

    /// Retorna a chave como texto.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for IdempotencyKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Identidade opaca fornecida pela camada de autenticação.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct HumanId(String);

impl HumanId {
    /// Valida e cria uma identidade humana opaca.
    pub fn new(raw: impl Into<String>) -> DomainResult<Self> {
        let raw = raw.into();
        validate_short_token("human_id", &raw, MAX_HUMAN_ID_LEN)?;
        if contains_secret_marker(&raw) {
            return Err(DomainError::invalid_value("human_id"));
        }
        Ok(Self(raw))
    }

    /// Retorna o identificador opaco.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for HumanId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Ator de uma decisão ou comando.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "id")]
pub enum ActorId {
    /// Pessoa autenticada.
    Human(HumanId),
    /// Bot do sistema.
    Bot(BotId),
}

/// Código curto de motivo, adequado para eventos e logs.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ReasonCode(String);

impl ReasonCode {
    /// Valida e cria um código de motivo.
    pub fn new(raw: impl Into<String>) -> DomainResult<Self> {
        let raw = raw.into();
        validate_short_token("reason_code", &raw, MAX_REASON_CODE_LEN)?;
        if !raw
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
        {
            return Err(DomainError::invalid_value("reason_code"));
        }
        Ok(Self(raw))
    }

    /// Retorna o código.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ReasonCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Confiança explícita de uma memória, entre 0 e 100.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Confidence(u8);

impl Confidence {
    /// Cria uma confiança no intervalo permitido.
    pub const fn new(value: u8) -> DomainResult<Self> {
        if value > 100 {
            return Err(DomainError::invalid_value("confidence"));
        }
        Ok(Self(value))
    }

    /// Retorna o valor de 0 a 100.
    pub const fn as_u8(self) -> u8 {
        self.0
    }
}

/// Chave única de uma ocorrência de schedule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct OccurrenceKey {
    /// Schedule dono da ocorrência.
    pub schedule_id: crate::ids::ScheduleId,
    /// Instante calculado pelo scheduler externo.
    pub scheduled_for: crate::time::Timestamp,
}

pub(crate) fn validate_nonempty(
    field: &'static str,
    value: &str,
    max_len: usize,
) -> DomainResult<()> {
    if value.trim().is_empty() || value.len() > max_len {
        return Err(DomainError::invalid_value(field));
    }
    if value
        .chars()
        .any(|character| character.is_control() && !matches!(character, '\n' | '\r' | '\t'))
    {
        return Err(DomainError::invalid_value(field));
    }
    Ok(())
}

pub(crate) fn validate_short_token(
    field: &'static str,
    value: &str,
    max_len: usize,
) -> DomainResult<()> {
    if value.is_empty()
        || value.len() > max_len
        || value.chars().any(|character| {
            character.is_whitespace() || character.is_control() || !character.is_ascii()
        })
    {
        return Err(DomainError::invalid_value(field));
    }
    Ok(())
}

pub(crate) fn contains_secret_marker(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    [
        "secret://",
        "sk-",
        "ghp_",
        "github_pat_",
        "xoxb-",
        "xoxp-",
        "akia",
        "-----begin",
        "bearer ",
        "password=",
        "api_key=",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chaves_e_identidades_tem_limites() {
        assert!(IdempotencyKey::new("run-1").is_ok());
        assert!(IdempotencyKey::new("").is_err());
        assert!(IdempotencyKey::new("a".repeat(129)).is_err());
        assert!(IdempotencyKey::new("secret://value").is_err());
        assert!(HumanId::new("user:42").is_ok());
        assert!(HumanId::new("user 42").is_err());
    }

    #[test]
    fn motivo_e_confianca_sao_validados() {
        assert_eq!(
            ReasonCode::new("checks_failed").unwrap().as_str(),
            "checks_failed"
        );
        assert!(ReasonCode::new("motivo com espaço").is_err());
        assert_eq!(Confidence::new(100).unwrap().as_u8(), 100);
        assert!(Confidence::new(101).is_err());
    }

    #[test]
    fn ator_nao_confunde_humano_e_bot() {
        let human = ActorId::Human(HumanId::new("user-1").unwrap());
        let bot = ActorId::Bot(BotId::from_ulid(ulid::Ulid::from_parts(1, 1)));
        assert_ne!(human, bot);
        assert_eq!(
            serde_json::from_str::<ActorId>(&serde_json::to_string(&human).unwrap()).unwrap(),
            human
        );
    }
}
