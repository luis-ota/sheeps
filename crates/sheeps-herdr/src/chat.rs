//! Adaptador de chat sobre a porta `HerdrPort` real.
//!
//! Um terminal por sessão, labels de ownership, entrega por `terminal.send` e
//! observação por `terminal.get`. `started: None` nunca vira entrega
//! confirmada; `idle` e exit zero nunca viram sucesso. Este adaptador declara
//! `turn_end = status` e não expõe ações estruturadas (o CLI é opaco).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use sheeps_core::chat::{
    AckEvidence, AckKind, AdapterError, AdapterErrorClass, AdapterHealth, ChatAdapter,
    DeliveryEnvelope, DeliveryReceipt, EnsureTerminalRequest, InterruptMode, Manifest, StreamMode,
    TerminalBinding, TurnEndMode, TurnObservation,
};
use sheeps_core::time::Timestamp;

use crate::HerdrPort;
use crate::error::HerdrError;
use crate::model::{
    ProgramStatus, ReadRequest, SendRequest, SpawnRequest, TerminalFilter, TerminalRecord,
    TerminalRef, TerminalSize, TerminalState, TerminalStatus,
};

/// Configuração do adaptador de chat.
#[derive(Debug, Clone)]
pub struct ChatAdapterConfig {
    /// Id do rebanho; vira label de ownership.
    pub herd_id: String,
    /// Manifesto validado do adaptador.
    pub manifest: Manifest,
    /// Prazo padrão de ack, quando o manifesto não declara outro.
    pub ack_timeout: Duration,
    /// Tamanho do terminal criado para o sheep.
    pub terminal_size: TerminalSize,
}

impl ChatAdapterConfig {
    /// Configuração honesta para um CLI opaco: sem streaming, sem tokens,
    /// sem steering e com detecção de fim por status declarado.
    pub fn opaque(herd_id: impl Into<String>, adapter_id: impl Into<String>) -> Self {
        let mut manifest = Manifest::minimal(adapter_id);
        manifest.capabilities.stream = StreamMode::None;
        manifest.capabilities.turn_end = TurnEndMode::Status;
        manifest.capabilities.interrupt = InterruptMode::Signal;
        manifest.capabilities.approvals = sheeps_core::chat::ApprovalMode::Sheeps;
        manifest.capabilities.artifacts = vec!["log".into()];
        Self {
            herd_id: herd_id.into(),
            manifest,
            ack_timeout: Duration::from_secs(90),
            terminal_size: TerminalSize::DEFAULT,
        }
    }
}

/// Adaptador que fala com o `herdr-core` pelo cliente real.
pub struct HerdrChatAdapter {
    port: Arc<dyn HerdrPort>,
    runtime: tokio::runtime::Runtime,
    config: ChatAdapterConfig,
}

impl std::fmt::Debug for HerdrChatAdapter {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("HerdrChatAdapter")
            .field("herd_id", &self.config.herd_id)
            .field("adapter", &self.config.manifest.adapter_id)
            .finish_non_exhaustive()
    }
}

impl HerdrChatAdapter {
    /// Cria o adaptador com um runtime próprio; ele é usado em thread de TUI,
    /// nunca dentro de um worker async.
    pub fn new(port: Arc<dyn HerdrPort>, config: ChatAdapterConfig) -> Result<Self, AdapterError> {
        config
            .manifest
            .validate()
            .map_err(|error| AdapterError::new(AdapterErrorClass::Invalid, error.to_string()))?;
        if config.herd_id.trim().is_empty() {
            return Err(AdapterError::new(
                AdapterErrorClass::Invalid,
                "herd_id is empty",
            ));
        }
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| AdapterError::new(AdapterErrorClass::Adapter, error.to_string()))?;
        Ok(Self {
            port,
            runtime,
            config,
        })
    }

    /// Labels canônicas de uma sessão. Nome não é identidade.
    fn labels(&self, request: &EnsureTerminalRequest) -> BTreeMap<String, String> {
        BTreeMap::from([
            ("sheeps".to_owned(), "true".to_owned()),
            ("sheeps.herd".to_owned(), self.config.herd_id.clone()),
            ("sheeps.bot".to_owned(), request.bot_id.clone()),
            ("sheeps.session".to_owned(), request.session_id.to_string()),
        ])
    }

    fn binding(
        &self,
        terminal: &TerminalRef,
        generation: u32,
    ) -> Result<TerminalBinding, AdapterError> {
        TerminalBinding::new(
            terminal.core_id.clone(),
            terminal.machine_id.clone(),
            terminal.terminal_id.clone(),
            generation,
        )
    }
}

fn classify(error: &HerdrError) -> AdapterErrorClass {
    match error {
        HerdrError::UnknownTerminal(_) => AdapterErrorClass::TerminalLost,
        HerdrError::UnsupportedProtocolGeneration { .. }
        | HerdrError::UnsupportedCoreVersion { .. }
        | HerdrError::UntestedCoreVersion { .. } => AdapterErrorClass::Incompatible,
        HerdrError::MissingCapability(_) => AdapterErrorClass::CapabilityMissing,
        HerdrError::Transport(_)
        | HerdrError::Unavailable(_)
        | HerdrError::Timeout { .. }
        | HerdrError::AmbiguousOperation { .. }
        | HerdrError::ReconcileRequired(_) => AdapterErrorClass::Transport,
        HerdrError::InvalidParams(_) => AdapterErrorClass::Invalid,
        _ => AdapterErrorClass::Adapter,
    }
}

fn adapter_error(error: HerdrError) -> AdapterError {
    AdapterError::new(classify(&error), error.to_string())
}

fn status_of(record: &TerminalRecord) -> Option<TerminalStatus> {
    record
        .status
        .as_ref()
        .map(|status: &ProgramStatus| status.state)
}

impl ChatAdapter for HerdrChatAdapter {
    fn manifest(&self) -> &Manifest {
        &self.config.manifest
    }

    fn health(&mut self) -> AdapterHealth {
        match self.runtime.block_on(self.port.connect()) {
            Ok(capabilities) => AdapterHealth::Ready {
                core_id: capabilities.core_id().to_owned(),
            },
            Err(error) => AdapterHealth::Unavailable {
                class: classify(&error),
                message: error.to_string(),
            },
        }
    }

    fn ensure_terminal(
        &mut self,
        request: EnsureTerminalRequest,
    ) -> Result<TerminalBinding, AdapterError> {
        let labels = self.labels(&request);
        let filter = TerminalFilter {
            labels: labels.clone(),
            include_finished: false,
        };
        let snapshot = self
            .runtime
            .block_on(self.port.list(filter))
            .map_err(adapter_error)?;
        if let Some(record) = snapshot
            .terminals
            .iter()
            .find(|record| record.is_live() && record.matches_labels(&labels))
        {
            return self.binding(record.terminal_ref(), request.generation.max(1));
        }
        let mut spawn = SpawnRequest::root(request.argv, labels);
        spawn.cwd = Some(std::path::PathBuf::from(request.cwd));
        spawn.size = self.config.terminal_size;
        spawn.keep = false;
        let terminal = self
            .runtime
            .block_on(self.port.spawn(spawn))
            .map_err(adapter_error)?;
        self.binding(&terminal, request.generation.max(1))
    }

    fn send(&mut self, binding: &TerminalBinding, envelope: &DeliveryEnvelope) -> DeliveryReceipt {
        let terminal = TerminalRef {
            core_id: binding.core_id.clone(),
            machine_id: binding.machine_id.clone(),
            terminal_id: binding.terminal_id.clone(),
        };
        let request = SendRequest {
            terminal: terminal.clone(),
            text: envelope.text.clone(),
            caller: Some(envelope.nonce.clone()),
            if_status: None,
        };
        match self.runtime.block_on(self.port.send(request)) {
            Ok(outcome) if outcome.started == Some(true) => DeliveryReceipt::Accepted {
                evidence: AckEvidence {
                    kind: AckKind::TurnStarted,
                    source: "hc.terminal.send".into(),
                    observed: "started=true".into(),
                    nonce: Some(envelope.nonce.clone()),
                    observed_at: Timestamp::from_millis(
                        std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|duration| duration.as_millis() as u64)
                            .unwrap_or(0),
                    ),
                },
            },
            // A write without confirmation is ambiguous, never delivered.
            Ok(_outcome) => DeliveryReceipt::Ambiguous {
                class: AdapterErrorClass::Adapter,
            },
            Err(error) => {
                let class = classify(&error);
                if matches!(
                    class,
                    AdapterErrorClass::Invalid | AdapterErrorClass::TerminalLost
                ) {
                    DeliveryReceipt::Rejected { class }
                } else {
                    DeliveryReceipt::Ambiguous { class }
                }
            }
        }
    }

    fn observe(&mut self, binding: &TerminalBinding, _nonce: &str) -> TurnObservation {
        let terminal = TerminalRef {
            core_id: binding.core_id.clone(),
            machine_id: binding.machine_id.clone(),
            terminal_id: binding.terminal_id.clone(),
        };
        let record = match self.runtime.block_on(self.port.get(&terminal)) {
            Ok(record) => record,
            Err(HerdrError::UnknownTerminal(_)) => return TurnObservation::Lost,
            Err(_) => return TurnObservation::Unknown,
        };
        if record.state == TerminalState::Finished {
            return match record.exit_code {
                Some(code) => TurnObservation::Exited { code: Some(code) },
                None => TurnObservation::Exited { code: None },
            };
        }
        if record.state != TerminalState::Live {
            return TurnObservation::Lost;
        }
        match status_of(&record) {
            Some(TerminalStatus::Working) => TurnObservation::Running,
            // `done` é declaração explícita do provider; `idle` não é.
            Some(TerminalStatus::Done) => TurnObservation::Succeeded,
            Some(TerminalStatus::Blocked) => TurnObservation::WaitingHuman,
            Some(TerminalStatus::Error) => TurnObservation::Failed,
            Some(TerminalStatus::Idle) | Some(TerminalStatus::Unknown) | None => {
                TurnObservation::Unknown
            }
        }
    }

    fn read_tail(&mut self, binding: &TerminalBinding, lines: u64) -> Result<String, AdapterError> {
        let request = ReadRequest {
            terminal: TerminalRef {
                core_id: binding.core_id.clone(),
                machine_id: binding.machine_id.clone(),
                terminal_id: binding.terminal_id.clone(),
            },
            lines,
            caller: None,
        };
        self.runtime
            .block_on(self.port.read(request))
            .map(|read| read.text)
            .map_err(adapter_error)
    }

    fn interrupt(&mut self, binding: &TerminalBinding) -> Result<(), AdapterError> {
        let terminal = TerminalRef {
            core_id: binding.core_id.clone(),
            machine_id: binding.machine_id.clone(),
            terminal_id: binding.terminal_id.clone(),
        };
        self.runtime
            .block_on(self.port.interrupt(&terminal, Duration::from_secs(5)))
            .map(|_| ())
            .map_err(adapter_error)
    }
}
