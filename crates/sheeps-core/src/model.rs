//! Identidades e estados de domínio — esqueleto mínimo e testável.
//!
//! Fonte: docs/architecture/target.md §3 (modelo de domínio e máquina de
//! estados do run) e docs/engineering/foundation.md §6 (`run_id` ULID).

use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ulid::Ulid;

/// Identidade persistente de uma ovelha (bot).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BotId(Ulid);

impl BotId {
    /// Gera um identificador novo.
    pub fn generate() -> Self {
        Self(Ulid::new())
    }

    /// Interpreta um ULID canônico (26 caracteres Crockford base32).
    pub fn parse(raw: &str) -> Result<Self, ulid::DecodeError> {
        Ulid::from_string(raw).map(Self)
    }
}

impl fmt::Display for BotId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Identidade de um run (uma tarefa com início, fim e critérios de aceite).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RunId(Ulid);

impl RunId {
    /// Gera um identificador novo.
    pub fn generate() -> Self {
        Self(Ulid::new())
    }

    /// Interpreta um ULID canônico (26 caracteres Crockford base32).
    pub fn parse(raw: &str) -> Result<Self, ulid::DecodeError> {
        Ulid::from_string(raw).map(Self)
    }
}

impl fmt::Display for RunId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Estados do run, conforme docs/architecture/target.md §3.
///
/// Regras que o domínio já fixa aqui: `idle`/`done` do Core **não** são
/// sucesso; ausência de status vira [`RunState::Unknown`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    Queued,
    Provisioning,
    Starting,
    Running,
    WaitingApproval,
    BlockedHuman,
    NeedsReview,
    Succeeded,
    Failed,
    Cancelled,
    Unknown,
}

impl RunState {
    /// Estados finais da máquina de estados do run.
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Succeeded | Self::Failed | Self::Cancelled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_de_ovelha_tem_roundtrip_canonico() {
        let id = BotId::generate();
        let parsed = BotId::parse(&id.to_string()).expect("ULID gerado deve ser parseável");
        assert_eq!(parsed, id);
    }

    #[test]
    fn id_de_run_tem_roundtrip_canonico() {
        let id = RunId::generate();
        let parsed = RunId::parse(&id.to_string()).expect("ULID gerado deve ser parseável");
        assert_eq!(parsed, id);
    }

    #[test]
    fn id_invalido_e_rejeitado() {
        assert!(BotId::parse("nao-e-um-ulid").is_err());
    }

    #[test]
    fn estados_finais_sao_terminais() {
        assert!(RunState::Succeeded.is_terminal());
        assert!(RunState::Failed.is_terminal());
        assert!(RunState::Cancelled.is_terminal());
        assert!(!RunState::Running.is_terminal());
        assert!(!RunState::Unknown.is_terminal());
    }
}
