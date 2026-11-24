//! Política explícita: permissão antes de autonomia e negação por padrão.
//!
//! No MVP todas as ações externas representadas são de alto risco. O core
//! normaliza o snapshot para sempre exibir aprovação humana, independentemente
//! de memória, template ou configuração comum.

use std::collections::BTreeSet;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::error::{DomainError, DomainResult};

/// Ações sensíveis representadas pelo MVP.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    /// Envio por um conector externo.
    Send,
    /// Merge de branches.
    Merge,
    /// Deploy ou rollback.
    Deploy,
    /// Publicação de pacote.
    Publish,
    /// Deleção de arquivo/diretório.
    Delete,
    /// Push para um remoto.
    Push,
}

impl Action {
    /// Ações conhecidas pelo MVP.
    pub const ALL: [Self; 6] = [
        Self::Send,
        Self::Merge,
        Self::Deploy,
        Self::Publish,
        Self::Delete,
        Self::Push,
    ];

    /// Nome estável para eventos, erros e telemetria.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Send => "send",
            Self::Merge => "merge",
            Self::Deploy => "deploy",
            Self::Publish => "publish",
            Self::Delete => "delete",
            Self::Push => "push",
        }
    }

    /// Ações externas do MVP nunca são liberadas por configuração comum.
    pub const fn always_requires_approval(self) -> bool {
        true
    }
}

impl std::fmt::Display for Action {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Cerca máxima de um bot. Não existe modo irrestrito no MVP.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Fence {
    /// Somente leitura.
    Read,
    /// Escrita no workspace, sem ações externas.
    Write,
    /// Ações externas continuam sujeitas a aprovação humana.
    Act,
}

impl Fence {
    /// Nome estável da cerca.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::Act => "act",
        }
    }
}

/// Versão imutável de uma política.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct PolicyVersion(u64);

impl PolicyVersion {
    /// Cria uma versão positiva.
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    /// Retorna o número da versão.
    pub const fn as_u64(self) -> u64 {
        self.0
    }
}

impl std::fmt::Display for PolicyVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Snapshot congelado no run; memória nunca participa desta estrutura.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PolicySnapshot {
    /// Versão da política.
    pub version: PolicyVersion,
    /// Cerca do workspace e das capacidades.
    pub fence: Fence,
    /// Ações que sempre exigem aprovação; o MVP normaliza para todas.
    pub always_approve: BTreeSet<Action>,
}

impl PolicySnapshot {
    /// Cria um snapshot seguro, completando as aprovações obrigatórias.
    pub fn new(version: PolicyVersion, fence: Fence, mut always_approve: BTreeSet<Action>) -> Self {
        always_approve.extend(Action::ALL);
        Self {
            version,
            fence,
            always_approve,
        }
    }

    /// Snapshot padrão conservador.
    pub fn conservative() -> Self {
        Self::new(PolicyVersion::new(1), Fence::Act, BTreeSet::new())
    }

    /// Valida um snapshot vindo da persistência.
    pub fn validate(&self) -> DomainResult<()> {
        if self.version.as_u64() == 0 {
            return Err(DomainError::invalid_value("policy_version"));
        }
        if Action::ALL
            .iter()
            .any(|action| !self.always_approve.contains(action))
        {
            return Err(DomainError::invariant(
                "política não pode remover aprovações obrigatórias",
            ));
        }
        Ok(())
    }

    /// Decide uma ação conhecida. Ações de alto risco sempre exigem humano.
    pub fn decision(&self, action: Action) -> Decision {
        if action.always_requires_approval() || self.always_approve.contains(&action) {
            Decision::NeedsApproval
        } else {
            Decision::Deny
        }
    }
}

/// Decisão de política sobre uma ação.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    /// Ação permitida pela cerca.
    Allow,
    /// Ação negada.
    Deny,
    /// Ação exige aprovação humana.
    NeedsApproval,
}

/// Compatibilidade com o helper inicial: toda ação sensível exige aprovação.
pub fn decide(action: Action) -> Decision {
    PolicySnapshot::conservative().decision(action)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toda_acao_sensivel_exige_aprovacao() {
        for action in Action::ALL {
            assert_eq!(decide(action), Decision::NeedsApproval);
            assert!(action.always_requires_approval());
        }
    }

    #[test]
    fn snapshot_completa_aprovacoes_obrigatorias() {
        let policy = PolicySnapshot::new(PolicyVersion::new(2), Fence::Read, BTreeSet::new());
        assert_eq!(policy.always_approve.len(), Action::ALL.len());
        assert_eq!(policy.decision(Action::Push), Decision::NeedsApproval);
    }

    #[test]
    fn persistencia_nao_pode_enfraquecer_politica() {
        let mut policy = PolicySnapshot::conservative();
        policy.always_approve.remove(&Action::Deploy);
        assert!(policy.validate().is_err());
    }
}
