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
pub use transport::fake::FakeTransport;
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

/// Implementação nula que falha explicitamente, para testes e scaffolds.
#[derive(Debug, Default, Clone, Copy)]
pub struct StubHerdr;

#[async_trait]
impl HerdrPort for StubHerdr {
    async fn connect(&self) -> Result<HerdrCapabilities, HerdrError> {
        Err(HerdrError::Unavailable(
            "connect exige o runtime do herdr-core (StubHerdr)".into(),
        ))
    }

    async fn spawn(&self, _request: SpawnRequest) -> Result<TerminalRef, HerdrError> {
        Err(HerdrError::Unavailable(
            "spawn exige o runtime do herdr-core (StubHerdr)".into(),
        ))
    }

    async fn get(&self, terminal: &TerminalRef) -> Result<TerminalRecord, HerdrError> {
        Err(HerdrError::Unavailable(format!(
            "get de {terminal} exige o runtime do herdr-core (StubHerdr)"
        )))
    }

    async fn list(&self, _filter: TerminalFilter) -> Result<TerminalSnapshot, HerdrError> {
        Err(HerdrError::Unavailable(
            "list exige o runtime do herdr-core (StubHerdr)".into(),
        ))
    }

    async fn send(&self, _request: SendRequest) -> Result<SendOutcome, HerdrError> {
        Err(HerdrError::Unavailable(
            "send exige o runtime do herdr-core (StubHerdr)".into(),
        ))
    }

    async fn read(&self, _request: ReadRequest) -> Result<TerminalRead, HerdrError> {
        Err(HerdrError::Unavailable(
            "read exige o runtime do herdr-core (StubHerdr)".into(),
        ))
    }

    async fn wait(&self, _request: WaitRequest) -> Result<WaitOutcome, HerdrError> {
        Err(HerdrError::Unavailable(
            "wait exige o runtime do herdr-core (StubHerdr)".into(),
        ))
    }

    async fn set_labels(
        &self,
        _terminal: &TerminalRef,
        _labels: LabelPatch,
    ) -> Result<TerminalRecord, HerdrError> {
        Err(HerdrError::Unavailable(
            "set_labels exige o runtime do herdr-core (StubHerdr)".into(),
        ))
    }

    async fn set_keep(
        &self,
        _terminal: &TerminalRef,
        _keep: bool,
    ) -> Result<TerminalRecord, HerdrError> {
        Err(HerdrError::Unavailable(
            "set_keep exige o runtime do herdr-core (StubHerdr)".into(),
        ))
    }

    async fn interrupt(
        &self,
        _terminal: &TerminalRef,
        _timeout: Duration,
    ) -> Result<InterruptOutcome, HerdrError> {
        Err(HerdrError::Unavailable(
            "interrupt exige o runtime do herdr-core (StubHerdr)".into(),
        ))
    }

    async fn kill(&self, _terminal: &TerminalRef) -> Result<TerminalRecord, HerdrError> {
        Err(HerdrError::Unavailable(
            "kill exige o runtime do herdr-core (StubHerdr)".into(),
        ))
    }

    async fn cancel_tree(
        &self,
        _root: &TerminalRef,
        _policy: CancelPolicy,
    ) -> Result<CancelOutcome, HerdrError> {
        Err(HerdrError::Unavailable(
            "cancel_tree exige o runtime do herdr-core (StubHerdr)".into(),
        ))
    }

    async fn subscribe(&self, _filter: EventFilter) -> Result<EventSubscription, HerdrError> {
        Err(HerdrError::Unavailable(
            "subscribe exige o runtime do herdr-core (StubHerdr)".into(),
        ))
    }

    fn attach_plan(
        &self,
        _terminal: &TerminalRef,
        _mode: AttachMode,
    ) -> Result<AttachPlan, HerdrError> {
        Err(HerdrError::Unavailable(
            "attach_plan exige o cliente real do herdr-core (StubHerdr)".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[tokio::test]
    async fn stub_falha_explicitamente_em_todas_as_portas() {
        let stub = StubHerdr;
        assert!(matches!(
            stub.connect().await,
            Err(HerdrError::Unavailable(_))
        ));
        assert!(matches!(
            stub.spawn(SpawnRequest::root(vec!["agent".into()], BTreeMap::new()))
                .await,
            Err(HerdrError::Unavailable(_))
        ));
        let terminal = TerminalRef::local("core", "t1");
        assert!(matches!(
            stub.attach_plan(&terminal, AttachMode::Observe),
            Err(HerdrError::Unavailable(_))
        ));
    }

    #[test]
    fn status_default_e_unknown() {
        assert_eq!(TerminalStatus::default(), TerminalStatus::Unknown);
    }
}
