//! Bot: configuração persistente e snapshot imutável para cada run.

use std::fmt;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::error::{DomainError, DomainResult};
use crate::events::{DomainEvent, EventMeta, EventPayload};
use crate::ids::BotId;
use crate::model::{HumanId, validate_nonempty, validate_short_token};
use crate::policy::PolicySnapshot;
use crate::time::Timestamp;

/// Limites opcionais de execução; quando presentes são positivos.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunLimits {
    /// Timeout total em milissegundos.
    pub timeout_ms: Option<u64>,
    /// Custo máximo em milionésimos de moeda.
    pub max_cost_micros: Option<u64>,
    /// Máximo de tokens.
    pub max_tokens: Option<u64>,
}

impl Default for RunLimits {
    fn default() -> Self {
        Self {
            timeout_ms: None,
            max_cost_micros: None,
            max_tokens: None,
        }
    }
}

impl RunLimits {
    /// Valida limites positivos.
    pub fn validate(&self) -> DomainResult<()> {
        for (field, value) in [
            ("timeout_ms", self.timeout_ms),
            ("max_cost_micros", self.max_cost_micros),
            ("max_tokens", self.max_tokens),
        ] {
            if value.is_some_and(|value| value == 0) {
                return Err(DomainError::invalid_value(field));
            }
        }
        Ok(())
    }
}

/// Configuração do provider; nunca contém segredos.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderConfig {
    /// ID do adapter de provider.
    pub adapter_id: String,
    /// Comando e argumentos de início.
    pub argv: Vec<String>,
    /// Modelo solicitado.
    pub model: String,
}

impl ProviderConfig {
    /// Valida e cria a configuração do provider.
    pub fn new(adapter_id: String, argv: Vec<String>, model: String) -> DomainResult<Self> {
        validate_short_token("adapter_id", &adapter_id, 128)?;
        validate_nonempty("model", &model, 256)?;
        if argv.is_empty() || argv.first().is_some_and(String::is_empty) {
            return Err(DomainError::invalid_value("argv"));
        }
        if argv
            .iter()
            .any(|arg| arg.contains('\0') || crate::model::contains_secret_marker(arg))
        {
            return Err(DomainError::invalid_value("argv"));
        }
        Ok(Self {
            adapter_id,
            argv,
            model,
        })
    }

    /// Valida um registro reidratado.
    pub fn validate(&self) -> DomainResult<()> {
        Self::new(
            self.adapter_id.clone(),
            self.argv.clone(),
            self.model.clone(),
        )
        .map(|_| ())
    }
}

impl fmt::Debug for ProviderConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProviderConfig")
            .field("adapter_id", &self.adapter_id)
            .field("argv", &"[REDACTED]")
            .field("model", &self.model)
            .finish()
    }
}

/// Configuração do bot congelada na criação do run.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BotSnapshot {
    /// Nome do bot no momento do run.
    pub name: String,
    /// Instruções congeladas.
    pub instructions: String,
    /// Provider congelado.
    pub provider: ProviderConfig,
    /// Workspace congelado.
    pub workspace: PathBuf,
    /// Política congelada.
    pub policy: PolicySnapshot,
    /// Limites congelados.
    pub limits: RunLimits,
}

impl BotSnapshot {
    /// Valida o snapshot.
    pub fn validate(&self) -> DomainResult<()> {
        validate_nonempty("name", &self.name, 128)?;
        validate_nonempty("instructions", &self.instructions, 65_536)?;
        self.provider.validate()?;
        validate_workspace(&self.workspace)?;
        self.policy.validate()?;
        self.limits.validate()
    }
}

impl fmt::Debug for BotSnapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BotSnapshot")
            .field("name", &self.name)
            .field("instructions", &"[REDACTED]")
            .field("provider", &self.provider)
            .field("workspace", &"[REDACTED]")
            .field("policy", &self.policy)
            .field("limits", &self.limits)
            .finish()
    }
}

/// Bot persistente. Estado de runtime é derivado dos runs, não duplicado aqui.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bot {
    /// Identidade do bot.
    pub id: BotId,
    /// Nome único do bot.
    pub name: String,
    /// Dono humano.
    pub owner: HumanId,
    /// Instruções do provider.
    pub instructions: String,
    /// Configuração do provider.
    pub provider: ProviderConfig,
    /// Workspace padrão.
    pub workspace: PathBuf,
    /// Política vigente.
    pub policy: PolicySnapshot,
    /// Limites de execução.
    pub limits: RunLimits,
    /// Instante de criação.
    pub created_at: Timestamp,
    /// Instante de arquivamento, quando aplicável.
    pub archived_at: Option<Timestamp>,
}

impl Bot {
    /// Cria um bot validado.
    pub fn new(
        id: BotId,
        name: String,
        owner: HumanId,
        instructions: String,
        provider: ProviderConfig,
        workspace: PathBuf,
        policy: PolicySnapshot,
        limits: RunLimits,
        created_at: Timestamp,
    ) -> DomainResult<Self> {
        let bot = Self {
            id,
            name,
            owner,
            instructions,
            provider,
            workspace,
            policy,
            limits,
            created_at,
            archived_at: None,
        };
        bot.validate()?;
        Ok(bot)
    }

    /// Valida todas as invariantes do bot.
    pub fn validate(&self) -> DomainResult<()> {
        validate_nonempty("name", &self.name, 128)?;
        validate_nonempty("instructions", &self.instructions, 65_536)?;
        self.provider.validate()?;
        validate_workspace(&self.workspace)?;
        self.policy.validate()?;
        self.limits.validate()?;
        if self
            .archived_at
            .is_some_and(|archived_at| archived_at < self.created_at)
        {
            return Err(DomainError::invalid_value("archived_at"));
        }
        Ok(())
    }

    /// Retorna se o bot está arquivado.
    pub const fn is_archived(&self) -> bool {
        self.archived_at.is_some()
    }

    /// Congela a configuração para um novo run.
    pub fn snapshot(&self) -> BotSnapshot {
        BotSnapshot {
            name: self.name.clone(),
            instructions: self.instructions.clone(),
            provider: self.provider.clone(),
            workspace: self.workspace.clone(),
            policy: self.policy.clone(),
            limits: self.limits,
        }
    }

    /// Atualiza a configuração sem alterar runs históricos.
    pub fn update(
        &mut self,
        name: String,
        instructions: String,
        provider: ProviderConfig,
        workspace: PathBuf,
        policy: PolicySnapshot,
        limits: RunLimits,
        meta: EventMeta,
    ) -> DomainResult<DomainEvent> {
        if self.is_archived() {
            return Err(DomainError::invalid_transition(
                "bot", "archived", "updated",
            ));
        }
        let candidate = Self {
            id: self.id,
            name,
            owner: self.owner.clone(),
            instructions,
            provider,
            workspace,
            policy,
            limits,
            created_at: self.created_at,
            archived_at: None,
        };
        candidate.validate()?;
        let policy_version = candidate.policy.version;
        self.name = candidate.name;
        self.instructions = candidate.instructions;
        self.provider = candidate.provider;
        self.workspace = candidate.workspace;
        self.policy = candidate.policy;
        self.limits = candidate.limits;
        Ok(DomainEvent::new(
            EventPayload::BotUpdated {
                bot_id: self.id,
                policy_version,
            },
            self.id,
            meta,
        )
        .with_policy(policy_version))
    }

    /// Arquiva o bot de forma idempotente.
    pub fn archive(
        &mut self,
        now: Timestamp,
        meta: EventMeta,
    ) -> DomainResult<Option<DomainEvent>> {
        if self.is_archived() {
            return Ok(None);
        }
        if now < self.created_at {
            return Err(DomainError::invalid_value("archived_at"));
        }
        self.archived_at = Some(now);
        Ok(Some(DomainEvent::new(
            EventPayload::BotArchived { bot_id: self.id },
            self.id,
            meta,
        )))
    }
}

impl fmt::Debug for Bot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Bot")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("owner", &self.owner)
            .field("instructions", &"[REDACTED]")
            .field("provider", &self.provider)
            .field("workspace", &"[REDACTED]")
            .field("policy", &self.policy)
            .field("limits", &self.limits)
            .field("created_at", &self.created_at)
            .field("archived_at", &self.archived_at)
            .finish()
    }
}

fn validate_workspace(workspace: &std::path::Path) -> DomainResult<()> {
    if workspace.as_os_str().is_empty() {
        return Err(DomainError::invalid_value("workspace"));
    }
    if workspace.to_string_lossy().contains('\0') {
        return Err(DomainError::invalid_value("workspace"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::{CorrelationId, EventId};
    use crate::policy::{Fence, PolicyVersion};
    use std::collections::BTreeSet;
    use ulid::Ulid;

    fn bot() -> Bot {
        Bot::new(
            BotId::from(Ulid::from_parts(1, 1)),
            "helper".into(),
            HumanId::new("user-1").unwrap(),
            "Revise o código".into(),
            ProviderConfig::new("generic".into(), vec!["provider".into()], "small".into()).unwrap(),
            PathBuf::from("/workspace/helper"),
            PolicySnapshot::new(PolicyVersion::new(1), Fence::Act, BTreeSet::new()),
            RunLimits::default(),
            Timestamp::from_millis(10),
        )
        .unwrap()
    }

    fn meta() -> EventMeta {
        EventMeta {
            event_id: EventId::from(Ulid::from_parts(1, 10)),
            occurred_at: Timestamp::from_millis(20),
            correlation_id: CorrelationId::from(Ulid::from_parts(1, 11)),
        }
    }

    #[test]
    fn bot_rejeita_campos_vazios_e_limites_zero() {
        let valid = bot();
        assert!(
            Bot::new(
                valid.id,
                " ".into(),
                valid.owner.clone(),
                valid.instructions.clone(),
                valid.provider.clone(),
                valid.workspace.clone(),
                valid.policy.clone(),
                valid.limits,
                valid.created_at,
            )
            .is_err()
        );
        assert!(ProviderConfig::new("".into(), vec!["provider".into()], "small".into()).is_err());
        assert!(ProviderConfig::new("generic".into(), vec![], "small".into()).is_err());
        assert!(
            RunLimits {
                timeout_ms: Some(0),
                ..RunLimits::default()
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn debug_redige_instrucoes_e_workspace() {
        let rendered = format!("{:?}", bot());
        assert!(rendered.contains("REDACTED"));
        assert!(!rendered.contains("Revise o código"));
        assert!(!rendered.contains("/workspace/helper"));
    }

    #[test]
    fn arquivamento_e_idempotente_e_nao_altera_snapshot() {
        let mut value = bot();
        let before = value.snapshot();
        let event = value
            .archive(Timestamp::from_millis(30), meta())
            .unwrap()
            .unwrap();
        assert_eq!(event.kind(), crate::events::EventKind::BotArchived);
        assert_eq!(value.snapshot(), before);
        assert!(
            value
                .archive(Timestamp::from_millis(30), meta())
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn atualizacao_emite_evento_sem_instrucoes() {
        let mut value = bot();
        let event = value
            .update(
                "helper-2".into(),
                "Novas instruções".into(),
                value.provider.clone(),
                value.workspace.clone(),
                value.policy.clone(),
                value.limits,
                meta(),
            )
            .unwrap();
        let encoded = serde_json::to_string(&event).unwrap();
        assert!(!encoded.contains("Novas instruções"));
        assert_eq!(event.kind(), crate::events::EventKind::BotUpdated);
    }
}
