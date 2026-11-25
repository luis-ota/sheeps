//! Gates: a decisão humana sobre uma ação com efeito externo.
//!
//! O gate protege ações *estruturadas e mediadas*; não é sandbox. `enter`
//! sozinho nunca decide: a decisão exige a tecla de escopo, depois de o
//! comando exato estar visível.

use serde::{Deserialize, Serialize};

use crate::chat::ids::{ChatApprovalId, GrantId, SessionId, TurnId};
use crate::error::{DomainError, DomainResult};
use crate::hash::ContentHash;
use crate::time::Timestamp;

/// Família da ação pedida.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionKind {
    /// `git push` e equivalentes.
    Push,
    /// Execução de comando fora da allowlist.
    Exec,
    /// Publicação de pacote ou release.
    Publish,
    /// Deploy em ambiente.
    Deploy,
    /// Remoção destrutiva.
    Delete,
    /// Mudança de permissões.
    Grant,
    /// Outra ação declarada pelo adaptador.
    Other,
}

impl ActionKind {
    /// Texto canônico usado em policy, hash e auditoria.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Push => "push",
            Self::Exec => "exec",
            Self::Publish => "publish",
            Self::Deploy => "deploy",
            Self::Delete => "delete",
            Self::Grant => "grant",
            Self::Other => "other",
        }
    }

    /// Ações destrutivas nunca ganham regra reutilizável.
    pub const fn is_always_gated(self) -> bool {
        matches!(
            self,
            Self::Push | Self::Publish | Self::Deploy | Self::Delete | Self::Grant
        )
    }
}

/// Classe de risco avaliada pela política.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskClass {
    /// Leitura dentro do pasto.
    Read,
    /// Escrita dentro do escopo declarado.
    Write,
    /// Rede.
    Network,
    /// Execução de comando não allowlisted.
    Execute,
    /// Destrutivo, sem reuso.
    Destructive,
}

impl RiskClass {
    /// Palavra exibida no gate.
    pub const fn word(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::Network => "network",
            Self::Execute => "execute",
            Self::Destructive => "destructive",
        }
    }
}

/// Comando canônico: qualquer mudança invalida um grant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionCommand {
    /// Família declarada.
    pub kind: ActionKind,
    /// argv exato, sem shell string.
    pub argv: Vec<String>,
    /// Diretório de trabalho.
    pub cwd: String,
    /// Caminhos afetados.
    pub paths: Vec<String>,
    /// Referências a ambiente, nunca valores.
    pub env_refs: Vec<String>,
}

impl ActionCommand {
    /// Valida e cria. `argv` nunca vazio, sem NUL.
    pub fn new(
        kind: ActionKind,
        argv: Vec<String>,
        cwd: impl Into<String>,
        paths: Vec<String>,
    ) -> DomainResult<Self> {
        let cwd = cwd.into();
        if argv.is_empty() || argv.iter().any(|arg| arg.is_empty() || arg.contains('\0')) {
            return Err(DomainError::invalid_value("argv"));
        }
        if cwd.is_empty() || cwd.contains('\0') {
            return Err(DomainError::invalid_value("cwd"));
        }
        if paths
            .iter()
            .any(|path| path.is_empty() || path.contains('\0'))
        {
            return Err(DomainError::invalid_value("paths"));
        }
        Ok(Self {
            kind,
            argv,
            cwd,
            paths,
            env_refs: Vec::new(),
        })
    }

    /// Display exact argument boundaries as JSON, with `cwd` shown separately.
    pub fn display(&self) -> String {
        serde_json::to_string(&self.argv).expect("string arguments serialize as JSON")
    }

    /// Hash canônico do comando, cwd e caminhos.
    pub fn hash(&self) -> DomainResult<ContentHash> {
        ContentHash::compute_json(self)
    }
}

/// Escopo de uma decisão.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionScope {
    /// Esta ação exata, esta tentativa.
    Once,
    /// Esta família pelo turno atual.
    Turn,
    /// Esta família pelo flock, no máximo uma hora.
    Flock,
}

impl DecisionScope {
    /// Validade máxima do grant emitido.
    pub const fn max_validity_ms(self) -> u64 {
        match self {
            Self::Once => 10 * 60 * 1000,
            Self::Turn => 60 * 60 * 1000,
            Self::Flock => 60 * 60 * 1000,
        }
    }

    /// Palavra da decisão.
    pub const fn word(self) -> &'static str {
        match self {
            Self::Once => "once",
            Self::Turn => "turn",
            Self::Flock => "flock",
        }
    }
}

/// Estado do gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateState {
    /// Esperando decisão.
    Pending,
    /// Aprovado com escopo e grant.
    Approved,
    /// Negado com motivo opcional.
    Denied,
    /// Expirou sem decisão.
    Expired,
    /// Uma mudança de política invalidou o pedido.
    Superseded,
    /// O turno terminou antes da decisão.
    Cancelled,
}

impl GateState {
    /// Palavra exibida.
    pub const fn word(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::Denied => "denied",
            Self::Expired => "expired",
            Self::Superseded => "superseded",
            Self::Cancelled => "cancelled",
        }
    }
}

/// Pedido de decisão. Um gate por sessão é visível; os outros esperam.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatApproval {
    /// Identidade.
    pub id: ChatApprovalId,
    /// Sessão que pediu.
    pub session_id: SessionId,
    /// Turno que pediu.
    pub turn_id: Option<TurnId>,
    /// Comando exato.
    pub command: ActionCommand,
    /// Hash do comando.
    pub command_hash: ContentHash,
    /// Risco avaliado.
    pub risk_class: RiskClass,
    /// Motivo declarado pelo sheep.
    pub reason: Option<String>,
    /// Versão da política congelada no pedido.
    pub policy_version: String,
    /// Estado.
    pub state: GateState,
    /// Escopo decidido.
    pub scope: Option<DecisionScope>,
    /// Pedido em.
    pub requested_at: Timestamp,
    /// Expira em.
    pub expires_at: Timestamp,
    /// Decidido em.
    pub decided_at: Option<Timestamp>,
    /// Quem decidiu (humano).
    pub decided_by: Option<String>,
    /// Nota da decisão, obrigatória em deny.
    pub decision_note: Option<String>,
}

impl ChatApproval {
    /// Cria um pedido validado. O hash é sempre recalculado do comando.
    #[allow(clippy::too_many_arguments)]
    pub fn request(
        id: ChatApprovalId,
        session_id: SessionId,
        turn_id: Option<TurnId>,
        command: ActionCommand,
        risk_class: RiskClass,
        reason: Option<String>,
        policy_version: impl Into<String>,
        requested_at: Timestamp,
        ttl_ms: u64,
    ) -> DomainResult<Self> {
        let policy_version = policy_version.into();
        if policy_version.is_empty() {
            return Err(DomainError::invalid_value("policy_version"));
        }
        let expires_at = requested_at
            .checked_add(ttl_ms)
            .ok_or_else(|| DomainError::invalid_value("expires_at"))?;
        Ok(Self {
            id,
            session_id,
            turn_id,
            command_hash: command.hash()?,
            command,
            risk_class,
            reason,
            policy_version,
            state: GateState::Pending,
            scope: None,
            requested_at,
            expires_at,
            decided_at: None,
            decided_by: None,
            decision_note: None,
        })
    }

    /// Se ainda pode receber decisão.
    pub fn is_decidable(&self, now: Timestamp) -> bool {
        self.state == GateState::Pending && now < self.expires_at
    }

    /// Decide com escopo. Requer humano, comando visível e pedido pendente.
    pub fn approve(
        &mut self,
        grant_id: GrantId,
        scope: DecisionScope,
        actor: &HumanActor,
        command_visible: bool,
        now: Timestamp,
    ) -> Result<Grant, GateError> {
        self.require_decidable(command_visible, actor, now)?;
        if scope != DecisionScope::Once
            && (self.risk_class == RiskClass::Destructive || self.command.kind.is_always_gated())
        {
            return Err(GateError::ReusableScopeForbidden);
        }
        let expires_at =
            Timestamp::from_millis(now.as_millis().saturating_add(scope.max_validity_ms()));
        self.state = GateState::Approved;
        self.scope = Some(scope);
        self.decided_at = Some(now);
        self.decided_by = Some(actor.id.clone());
        Ok(Grant {
            id: grant_id,
            approval_id: self.id,
            session_id: self.session_id,
            scope,
            command_hash: self.command_hash,
            paths: self.command.paths.clone(),
            issued_by: actor.id.clone(),
            issued_at: now,
            expires_at: expires_at.min(self.expires_at),
            revoked_at: None,
        })
    }

    /// Nega com motivo; nunca deixa a ação executável.
    pub fn deny(
        &mut self,
        actor: &HumanActor,
        reason: Option<String>,
        command_visible: bool,
        now: Timestamp,
    ) -> Result<(), GateError> {
        self.require_decidable(command_visible, actor, now)?;
        self.state = GateState::Denied;
        self.decided_at = Some(now);
        self.decided_by = Some(actor.id.clone());
        self.decision_note = reason;
        Ok(())
    }

    /// Expira se o prazo venceu. Idempotente.
    pub fn expire(&mut self, now: Timestamp) -> bool {
        if self.state == GateState::Pending && now >= self.expires_at {
            self.state = GateState::Expired;
            self.decided_at = Some(self.expires_at);
            self.decision_note = Some("denied by expiry".into());
            return true;
        }
        false
    }

    /// Supersede por mudança de política.
    pub fn supersede(&mut self, now: Timestamp) -> bool {
        if self.state == GateState::Pending {
            self.state = GateState::Superseded;
            self.decided_at = Some(now);
            return true;
        }
        false
    }

    fn require_decidable(
        &self,
        command_visible: bool,
        actor: &HumanActor,
        now: Timestamp,
    ) -> Result<(), GateError> {
        if !command_visible {
            return Err(GateError::CommandNotVisible);
        }
        if actor.id.trim().is_empty() {
            return Err(GateError::NotHuman);
        }
        if self.state != GateState::Pending {
            return Err(GateError::AlreadyDecided);
        }
        if now >= self.expires_at {
            return Err(GateError::Expired);
        }
        Ok(())
    }
}

/// Ator humano autenticado pelo cliente local, não por um nome digitado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HumanActor {
    /// Identidade do usuário do SO/cliente.
    pub id: String,
}

impl HumanActor {
    /// Cria um ator humano; vazio é rejeitado na decisão.
    pub fn new(id: impl Into<String>) -> Self {
        Self { id: id.into() }
    }
}

/// Grant emitido por uma decisão.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    /// Identidade.
    pub id: GrantId,
    /// Aprovação que originou.
    pub approval_id: ChatApprovalId,
    /// Sessão do pedido.
    pub session_id: SessionId,
    /// Escopo.
    pub scope: DecisionScope,
    /// Hash exato do comando aprovado.
    pub command_hash: ContentHash,
    /// Caminhos aprovados.
    pub paths: Vec<String>,
    /// Humano que emitiu.
    pub issued_by: String,
    /// Emissão.
    pub issued_at: Timestamp,
    /// Expiração.
    pub expires_at: Timestamp,
    /// Revogação.
    pub revoked_at: Option<Timestamp>,
}

impl Grant {
    /// Um grant só vale para o mesmo hash e antes de expirar.
    pub fn matches(&self, command: &ActionCommand, now: Timestamp) -> bool {
        if self.revoked_at.is_some() || now >= self.expires_at {
            return false;
        }
        command.hash().is_ok_and(|hash| hash == self.command_hash)
    }

    /// Revogação imediata para ações futuras.
    pub fn revoke(&mut self, now: Timestamp) -> bool {
        if self.revoked_at.is_some() {
            return false;
        }
        self.revoked_at = Some(now);
        true
    }
}

/// Erros de decisão de gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateError {
    /// O comando exato ainda não foi mostrado.
    CommandNotVisible,
    /// Um sheep não decide.
    NotHuman,
    /// Já existe decisão.
    AlreadyDecided,
    /// O prazo venceu.
    Expired,
    /// This action can only be approved for one attempt.
    ReusableScopeForbidden,
}

impl std::fmt::Display for GateError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::CommandNotVisible => "the exact command is not visible",
            Self::NotHuman => "only a human can decide",
            Self::AlreadyDecided => "the gate already has a decision",
            Self::Expired => "the gate expired",
            Self::ReusableScopeForbidden => "this action can only be approved once",
        })
    }
}

impl std::error::Error for GateError {}

/// Teclas que decidem um gate. `enter` deliberadamente não está aqui.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecisionKey {
    /// Aprovar uma vez.
    ApproveOnce,
    /// Aprovar pelo turno.
    ApproveTurn,
    /// Aprovar pelo flock.
    ApproveFlock,
    /// Negar.
    Deny,
}

/// Mapeia apenas `a`, `t`, `f` e `d`; nada mais decide.
pub const fn decision_key(character: char) -> Option<DecisionKey> {
    match character {
        'a' => Some(DecisionKey::ApproveOnce),
        't' => Some(DecisionKey::ApproveTurn),
        'f' => Some(DecisionKey::ApproveFlock),
        'd' => Some(DecisionKey::Deny),
        _ => None,
    }
}

impl DecisionKey {
    /// Escopo correspondente, quando a tecla aprova.
    pub const fn scope(self) -> Option<DecisionScope> {
        match self {
            Self::ApproveOnce => Some(DecisionScope::Once),
            Self::ApproveTurn => Some(DecisionScope::Turn),
            Self::ApproveFlock => Some(DecisionScope::Flock),
            Self::Deny => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ulid::Ulid;

    fn command() -> ActionCommand {
        ActionCommand::new(
            ActionKind::Push,
            vec![
                "git".into(),
                "push".into(),
                "origin".into(),
                "fix/retry".into(),
            ],
            "/dev/sheeps",
            vec!["branch:fix/retry".into()],
        )
        .unwrap()
    }

    fn approval() -> ChatApproval {
        ChatApproval::request(
            ChatApprovalId::from_ulid(Ulid::new()),
            SessionId::from_ulid(Ulid::new()),
            None,
            command(),
            RiskClass::Network,
            Some("tests passed".into()),
            "policy-1",
            Timestamp::from_millis(1_000),
            10 * 60 * 1000,
        )
        .unwrap()
    }

    #[test]
    fn enter_never_decides() {
        assert_eq!(decision_key('\n'), None);
        assert_eq!(decision_key('\r'), None);
        assert_eq!(decision_key(' '), None);
        assert_eq!(decision_key('a'), Some(DecisionKey::ApproveOnce));
        assert_eq!(decision_key('t'), Some(DecisionKey::ApproveTurn));
        assert_eq!(decision_key('f'), Some(DecisionKey::ApproveFlock));
        assert_eq!(decision_key('d').and_then(|key| key.scope()), None);
    }

    #[test]
    fn decision_requires_visible_command_and_human() {
        let human = HumanActor::new("luis");
        let mut gate = approval();
        assert_eq!(
            gate.approve(
                GrantId::from_ulid(Ulid::new()),
                DecisionScope::Once,
                &human,
                false,
                Timestamp::from_millis(2_000)
            ),
            Err(GateError::CommandNotVisible)
        );
        let mut gate = approval();
        assert_eq!(
            gate.approve(
                GrantId::from_ulid(Ulid::new()),
                DecisionScope::Once,
                &HumanActor::new(""),
                true,
                Timestamp::from_millis(2_000)
            ),
            Err(GateError::NotHuman)
        );
    }

    #[test]
    fn always_gated_actions_cannot_receive_reusable_scopes() {
        let mut gate = approval();
        assert_eq!(
            gate.approve(
                GrantId::from_ulid(Ulid::new()),
                DecisionScope::Flock,
                &HumanActor::new("tester"),
                true,
                Timestamp::from_millis(2_000),
            ),
            Err(GateError::ReusableScopeForbidden)
        );
        assert_eq!(gate.state, GateState::Pending);
    }

    #[test]
    fn grant_only_matches_same_command() {
        let human = HumanActor::new("luis");
        let mut gate = approval();
        let grant = gate
            .approve(
                GrantId::from_ulid(Ulid::new()),
                DecisionScope::Once,
                &human,
                true,
                Timestamp::from_millis(2_000),
            )
            .unwrap();
        let now = Timestamp::from_millis(3_000);
        assert!(grant.matches(&command(), now));

        let mut changed = command();
        changed.paths.push("branch:main".into());
        assert!(!grant.matches(&changed, now));
        assert!(!grant.matches(&command(), Timestamp::from_millis(1_000 + 10 * 60 * 1000)));
    }

    #[test]
    fn deny_records_reason_and_is_not_cancel() {
        let human = HumanActor::new("luis");
        let mut gate = approval();
        gate.deny(
            &human,
            Some("not this branch".into()),
            true,
            Timestamp::from_millis(2_000),
        )
        .unwrap();
        assert_eq!(gate.state, GateState::Denied);
        assert_eq!(gate.state.word(), "denied");
        assert_eq!(gate.decision_note.as_deref(), Some("not this branch"));
        assert_eq!(
            gate.deny(&human, None, true, Timestamp::from_millis(3_000)),
            Err(GateError::AlreadyDecided)
        );
    }

    #[test]
    fn expiry_denies_and_is_idempotent() {
        let mut gate = approval();
        assert!(!gate.expire(Timestamp::from_millis(2_000)));
        assert!(gate.expire(Timestamp::from_millis(1_000 + 10 * 60 * 1000)));
        assert_eq!(gate.state, GateState::Expired);
        assert_eq!(gate.decision_note.as_deref(), Some("denied by expiry"));
        assert!(!gate.expire(Timestamp::from_millis(999_999)));
    }
}
