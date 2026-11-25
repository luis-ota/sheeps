//! Porta do adaptador de chat.
//!
//! O adaptador transporta bytes e devolve observações tipadas com evidência.
//! Ele não decide sucesso, não lê a tela como transcrição e não inventa
//! conclusão: silêncio vira `unknown` no prazo, nunca `done`.

use serde::{Deserialize, Serialize};

use crate::chat::gate::{ActionCommand, ActionKind, RiskClass};
use crate::chat::ids::{QueueItemId, SessionId, TurnId};
use crate::chat::queue::AckEvidence;

/// Como o texto chega ao sheep.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StreamMode {
    /// Sem streaming; mensagens chegam inteiras.
    None,
    /// Chunks declarados.
    Chunked,
    /// Protocolo próprio do adaptador.
    Protocol,
}

/// Como o adaptador reconhece o fim de um turno.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnEndMode {
    /// Mensagens `turn_started`/`turn_finished` com nonce.
    Protocol,
    /// Transição observada de working para done/idle.
    Status,
    /// Saída do processo.
    Exit,
    /// Nada observável; prazo vira `unknown`.
    Timeout,
}

/// Mecanismo de interrupção disponível.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InterruptMode {
    /// Sinal de interrupção.
    Signal,
    /// Encerramento da árvore.
    Kill,
    /// Protocolo do adaptador.
    Protocol,
}

/// Quem hospeda os gates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalMode {
    /// Ações mediadas passam pela política do Sheeps.
    Sheeps,
    /// O CLI pergunta no próprio terminal; o chat só mostra.
    Bot,
    /// Nenhum gate é possível; a sessão é `ungated`.
    None,
}

/// Manifesto de capacidades, validado antes do primeiro dispatch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    /// Versão do schema (somente 1).
    pub schema_version: u32,
    /// Adaptador.
    pub adapter_id: String,
    /// Versão do pacote.
    pub adapter_version: String,
    /// Geração do protocolo do core.
    pub core_generation: u32,
    /// Capacidades.
    pub capabilities: Capabilities,
}

/// Capacidades declaradas; ausentes nunca habilitam comportamento.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capabilities {
    /// Streaming.
    pub stream: StreamMode,
    /// Detecção de fim de turno.
    pub turn_end: TurnEndMode,
    /// Steering é opt-in e exige protocolo documentado.
    pub steer: bool,
    /// Protocolo de steering, obrigatório quando `steer`.
    pub steer_protocol: String,
    /// Interrupção.
    pub interrupt: InterruptMode,
    /// Tokens reportados?
    pub tokens: bool,
    /// Custo reportado?
    pub cost: bool,
    /// Contexto reportado?
    pub context: bool,
    /// Gates.
    pub approvals: ApprovalMode,
    /// Artefatos disponíveis.
    pub artifacts: Vec<String>,
    /// Ações estruturadas que podem gerar gate.
    pub actions: Vec<ActionKind>,
}

impl Manifest {
    /// Perfil mínimo para adaptador sem manifesto.
    pub fn minimal(adapter_id: impl Into<String>) -> Self {
        Self {
            schema_version: 1,
            adapter_id: adapter_id.into(),
            adapter_version: "0.0.0".into(),
            core_generation: 1,
            capabilities: Capabilities {
                stream: StreamMode::None,
                turn_end: TurnEndMode::Timeout,
                steer: false,
                steer_protocol: String::new(),
                interrupt: InterruptMode::Signal,
                tokens: false,
                cost: false,
                context: false,
                approvals: ApprovalMode::None,
                artifacts: vec!["log".into()],
                actions: Vec::new(),
            },
        }
    }

    /// O adaptador declara ações mediadas?
    pub fn mediates_actions(&self) -> bool {
        self.capabilities.approvals == ApprovalMode::Sheeps && !self.capabilities.actions.is_empty()
    }

    /// Valida schema, steering e nomes de artefato.
    pub fn validate(&self) -> Result<(), ManifestError> {
        if self.schema_version != 1 {
            return Err(ManifestError::Schema);
        }
        if self.adapter_id.trim().is_empty() || self.adapter_version.trim().is_empty() {
            return Err(ManifestError::Identity);
        }
        if self.core_generation == 0 {
            return Err(ManifestError::Generation);
        }
        if self.capabilities.steer && self.capabilities.steer_protocol.trim().is_empty() {
            return Err(ManifestError::Steering);
        }
        Ok(())
    }

    /// Hash do manifesto, estável para auditoria.
    pub fn hash(&self) -> Option<crate::hash::ContentHash> {
        crate::hash::ContentHash::compute_json(self).ok()
    }
}

/// Erros de validação de manifesto.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManifestError {
    /// Versão de schema não suportada.
    Schema,
    /// Identidade vazia.
    Identity,
    /// Geração inválida.
    Generation,
    /// Steering sem protocolo.
    Steering,
}

impl std::fmt::Display for ManifestError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Schema => "unsupported manifest schema",
            Self::Identity => "manifest needs adapter id and version",
            Self::Generation => "manifest needs a protocol generation",
            Self::Steering => "steering requires steer_protocol",
        })
    }
}

impl std::error::Error for ManifestError {}

/// Vínculo de uma sessão com um terminal do core.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalBinding {
    /// Id estável da instância do core.
    pub core_id: String,
    /// Máquina, quando remota.
    pub machine_id: Option<String>,
    /// Terminal no core.
    pub terminal_id: String,
    /// Incrementa a cada recriação.
    pub generation: u32,
}

impl TerminalBinding {
    /// Cria e valida o vínculo.
    pub fn new(
        core_id: impl Into<String>,
        machine_id: Option<String>,
        terminal_id: impl Into<String>,
        generation: u32,
    ) -> Result<Self, AdapterError> {
        let core_id = core_id.into();
        let terminal_id = terminal_id.into();
        if core_id.trim().is_empty() || terminal_id.trim().is_empty() || generation == 0 {
            return Err(AdapterError::invalid("binding"));
        }
        Ok(Self {
            core_id,
            machine_id,
            terminal_id,
            generation,
        })
    }
}

/// Pedido para obter ou recriar o terminal da sessão.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnsureTerminalRequest {
    /// Sessão dona.
    pub session_id: SessionId,
    /// Bot dono.
    pub bot_id: String,
    /// Flock.
    pub flock_id: String,
    /// Geração esperada; o adaptador devolve a efetiva.
    pub generation: u32,
    /// Programa e argumentos.
    pub argv: Vec<String>,
    /// Diretório de trabalho.
    pub cwd: String,
}

/// Envelope interno de uma entrega. Nunca é digitado pelo humano.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryEnvelope {
    /// Item da fila.
    pub queue_item_id: QueueItemId,
    /// Nonce correlacionado.
    pub nonce: String,
    /// Texto humano.
    pub text: String,
    /// Turno aberto.
    pub turn_id: TurnId,
    /// Sessão.
    pub session_id: SessionId,
}

/// Resultado de uma tentativa de escrita.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeliveryReceipt {
    /// O adaptador confirmou o início com evidência.
    Accepted {
        /// Evidência gravável.
        evidence: AckEvidence,
    },
    /// A escrita pode ter acontecido; o resultado não é conhecível.
    Ambiguous {
        /// Classe sanitizada.
        class: AdapterErrorClass,
    },
    /// Falha definitiva antes de qualquer aceitação.
    Rejected {
        /// Classe sanitizada.
        class: AdapterErrorClass,
    },
}

/// Observação de um turno.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnObservation {
    /// Ainda trabalhando.
    Running,
    /// O adaptador declarou sucesso.
    Succeeded,
    /// O adaptador declarou falha.
    Failed,
    /// Cancelado com evidência.
    Cancelled,
    /// O processo saiu; a conclusão continua não provada.
    Exited {
        /// Código, quando reportado.
        code: Option<i32>,
    },
    /// O sheep espera um humano no próprio terminal.
    WaitingHuman,
    /// Terminal ou adaptador perdido.
    Lost,
    /// Não observável.
    Unknown,
}

/// Saúde do adaptador.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdapterHealth {
    /// Pronto, com id do core.
    Ready {
        /// Id estável do core.
        core_id: String,
    },
    /// Indisponível; a sessão fica `disconnected`.
    Unavailable {
        /// Classe estável.
        class: AdapterErrorClass,
        /// Mensagem sanitizada.
        message: String,
    },
}

/// Classe de erro do adaptador.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdapterErrorClass {
    /// Socket/pipe fechado.
    Transport,
    /// Adaptador quebrou ou protocolo divergiu.
    Adapter,
    /// Geração de protocolo incompatível.
    Incompatible,
    /// Método ausente.
    CapabilityMissing,
    /// Terminal sumiu.
    TerminalLost,
    /// Evento perdido.
    EventGap,
    /// Entrada inválida.
    Invalid,
}

/// Erro sanitizado do adaptador.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterError {
    /// Classe estável.
    pub class: AdapterErrorClass,
    /// Descrição sem conteúdo de terminal.
    pub message: String,
}

impl AdapterError {
    /// Erro curto.
    pub fn new(class: AdapterErrorClass, message: impl Into<String>) -> Self {
        Self {
            class,
            message: message.into(),
        }
    }

    fn invalid(field: &'static str) -> Self {
        Self::new(AdapterErrorClass::Invalid, field)
    }
}

impl std::fmt::Display for AdapterError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{:?}: {}", self.class, self.message)
    }
}

impl std::error::Error for AdapterError {}

/// Ação estruturada pedida pelo adaptador; passa pela política antes de rodar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestedAction {
    /// Comando exato.
    pub command: ActionCommand,
    /// Risco declarado.
    pub risk: RiskClass,
    /// Motivo do sheep.
    pub reason: Option<String>,
}

/// Porta do adaptador de chat usada pelo coordenador.
pub trait ChatAdapter: Send {
    /// Manifesto validado.
    fn manifest(&self) -> &Manifest;

    /// Saúde atual; não inventa estado.
    fn health(&mut self) -> AdapterHealth;

    /// Obtém ou cria o terminal da sessão.
    fn ensure_terminal(
        &mut self,
        request: EnsureTerminalRequest,
    ) -> Result<TerminalBinding, AdapterError>;

    /// Escreve a entrega e devolve recibo com evidência.
    fn send(&mut self, binding: &TerminalBinding, envelope: &DeliveryEnvelope) -> DeliveryReceipt;

    /// Observa o turno sem interpretar tela.
    fn observe(&mut self, binding: &TerminalBinding, nonce: &str) -> TurnObservation;

    /// Lê a cauda para o log do turno; não é transcrição autoritativa.
    fn read_tail(&mut self, binding: &TerminalBinding, lines: u64) -> Result<String, AdapterError>;

    /// Interrompe o turno atual.
    fn interrupt(&mut self, binding: &TerminalBinding) -> Result<(), AdapterError>;

    /// Ações mediadas acumuladas desde a última chamada.
    fn take_requested_actions(&mut self) -> Vec<RequestedAction> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minimal_manifest_is_limited_adapter() {
        let manifest = Manifest::minimal("stub");
        manifest.validate().unwrap();
        assert_eq!(manifest.capabilities.turn_end, TurnEndMode::Timeout);
        assert_eq!(manifest.capabilities.approvals, ApprovalMode::None);
        assert!(!manifest.capabilities.steer);
        assert!(!manifest.mediates_actions());
    }

    #[test]
    fn steering_without_protocol_invalidates_manifest() {
        let mut manifest = Manifest::minimal("stub");
        manifest.capabilities.steer = true;
        assert_eq!(manifest.validate(), Err(ManifestError::Steering));
        manifest.capabilities.steer_protocol = "documented".into();
        manifest.validate().unwrap();
    }

    #[test]
    fn binding_requires_positive_generation() {
        assert!(TerminalBinding::new("core", None, "term", 1).is_ok());
        assert!(TerminalBinding::new("core", None, "term", 0).is_err());
        assert!(TerminalBinding::new("", None, "term", 1).is_err());
    }
}
