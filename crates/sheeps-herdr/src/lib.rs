//! sheeps-herdr: adaptador do `herdr-core` (`hc`).
//!
//! Este crate é o único lugar do Sheeps que conhece JSON-RPC, `hc connect`,
//! sockets, endereços de máquina e detalhes voláteis do Herdr. Ele expõe
//! fatos do runtime e operações tipadas; não decide sucesso, aprovação,
//! fila nem política do run.

// Eventos carregam o registro completo devolvido pelo Core (`TerminalRecord`);
// o cache é reconstruível e o tamanho do enum não está no caminho crítico.
#![allow(clippy::large_enum_variant)]

pub mod attach;
pub mod cancel;
pub mod capabilities;
pub mod chat;
pub mod client;
pub mod error;
pub mod events;
pub mod model;
pub mod rpc;
pub mod transport;
pub use attach::{AttachMode, AttachPlan};
pub use capabilities::{
    CoreIdentity, HerdrCapabilities, PROTOCOL_GENERATION, SUPPORTED_CORE_VERSION, ValidationMode,
};
pub use client::{HerdrClient, HerdrConfig};
pub use error::HerdrError;
pub use events::{
    ApplyOutcome, EventEnvelope, EventReducer, EventSubscription, EventUpdate, HerdrEvent,
    ObservedCache, SnapshotCause, event_from_wire,
};

pub use model::{
    ATTEMPT_LABEL, BOT_LABEL, BlockedKind, CancelOutcome, CancelPolicy, ChildrenMode, EventFilter,
    ForegroundProcess, HERD_LABEL, InterruptEffect, InterruptOutcome, LabelPatch, MachineView,
    ProgramStatus, RUN_LABEL, ReadRequest, RunOwnership, SHEEPS_MARKER, SPAWN_LABEL, SendOutcome,
    SendRequest, SpawnRequest, TerminalFilter, TerminalRead, TerminalRecord, TerminalRef,
    TerminalSize, TerminalSnapshot, TerminalState, TerminalStatus, WaitOutcome, WaitRequest,
};
pub use transport::stdio::StdioTransport;

use std::time::Duration;

use async_trait::async_trait;

/// Porta de domínio sobre o `herdr-core`.
///
/// A porta esconde endereços voláteis, JSON-RPC e versões. Timeout não é
/// conclusão e `idle`, `done` ou exit zero não são sucesso.
#[async_trait]
pub trait HerdrPort: Send + Sync {
    /// Faz `hello` e valida a matriz de capacidades.
    async fn connect(&self) -> Result<HerdrCapabilities, HerdrError>;

    /// Cria um terminal com `argv` explícito e labels atomicamente.
    async fn spawn(&self, request: SpawnRequest) -> Result<TerminalRef, HerdrError>;

    /// Lê o registro completo e autoritativo do terminal.
    async fn get(&self, terminal: &TerminalRef) -> Result<TerminalRecord, HerdrError>;

    /// Lista terminais com um filtro de labels.
    async fn list(&self, filter: TerminalFilter) -> Result<TerminalSnapshot, HerdrError>;

    /// Envia input. `started: None` não significa sucesso.
    async fn send(&self, request: SendRequest) -> Result<SendOutcome, HerdrError>;

    /// Lê saída, marcando leituras incompletas.
    async fn read(&self, request: ReadRequest) -> Result<TerminalRead, HerdrError>;

    /// Espera um turno; timeout é check-in.
    async fn wait(&self, request: WaitRequest) -> Result<WaitOutcome, HerdrError>;

    /// Aplica um patch de labels preservando ownership.
    async fn set_labels(
        &self,
        terminal: &TerminalRef,
        labels: LabelPatch,
    ) -> Result<TerminalRecord, HerdrError>;

    /// Liga/desliga recuperação com shell novo.
    async fn set_keep(
        &self,
        terminal: &TerminalRef,
        keep: bool,
    ) -> Result<TerminalRecord, HerdrError>;

    /// Pressiona a tecla de parada; nunca escala para kill.
    async fn interrupt(
        &self,
        terminal: &TerminalRef,
        timeout: Duration,
    ) -> Result<InterruptOutcome, HerdrError>;

    /// Encerra o programa com hangup → terminate → kill.
    async fn kill(&self, terminal: &TerminalRef) -> Result<TerminalRecord, HerdrError>;

    /// Cancela a árvore e os nós do run, validando ownership.
    async fn cancel_tree(
        &self,
        root: &TerminalRef,
        policy: CancelPolicy,
    ) -> Result<CancelOutcome, HerdrError>;

    /// Assina eventos em conexão dedicada com snapshot e reconexão.
    async fn subscribe(&self, filter: EventFilter) -> Result<EventSubscription, HerdrError>;

    /// Devolve o plano para a CLI executar `hc attach` com stdio herdado.
    fn attach_plan(
        &self,
        terminal: &TerminalRef,
        mode: AttachMode,
    ) -> Result<AttachPlan, HerdrError>;
}
