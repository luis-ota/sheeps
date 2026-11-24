//! Subscrição de eventos, heartbeat e reconciliação.

mod reconcile;
mod reducer;

pub use reconcile::event_from_wire;
pub(crate) use reconcile::{
    hello_to_capabilities, snapshot_from_wire, terminal_from_wire, terminal_ref_from_address,
};
pub use reducer::{ApplyOutcome, ObservedCache};
pub type EventReducer = ObservedCache;
pub(crate) mod subscriber;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::error::HerdrError;
use crate::model::{
    ForegroundProcess, ProgramStatus, TerminalRecord, TerminalRef, TerminalState,
};

/// Motivo de um snapshot autoritativo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SnapshotCause {
    /// Primeira subscrição.
    Initial,
    /// Reconexão; cursor antigo foi descartado.
    Reconnect,
    /// Notificação `missed` com snapshot novo.
    Missed,
}

/// Atualização entregue ao consumidor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum EventUpdate {
    /// Snapshot atômico de terminais.
    Snapshot {
        /// Época da subscrição, incrementada a cada reconexão.
        epoch: u64,
        /// Sequência inicial do snapshot.
        seq: u64,
        /// Motivo do snapshot.
        cause: SnapshotCause,
        /// Terminais observados.
        terminals: Vec<TerminalRecord>,
    },
    /// Evento sequenciado.
    Event {
        /// Época da subscrição.
        epoch: u64,
        /// Evento envelopado.
        event: EventEnvelope,
    },
    /// Heartbeat do Core.
    Heartbeat {
        /// Época da subscrição.
        epoch: u64,
        /// Sequência atual.
        seq: u64,
    },
    /// O consumidor atrasou e a fila local encheu.
    Lagged {
        /// Eventos não entregues, no mínimo.
        skipped: u64,
    },
    /// Gap, evento inválido ou heartbeat atrasado.
    ReconcileRequired {
        /// Motivo estável.
        reason: String,
    },
    /// Conexão de eventos caiu; o subscriber tentará reconectar.
    Disconnected {
        /// Descrição sem conteúdo de terminal.
        error: String,
    },
}

/// Evento tipado aplicado ao cache observado.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum HerdrEvent {
    /// Registro completo criado.
    Created(TerminalRecord),
    /// Programa perdido; terminal mantido vivo quando `keep`.
    Lost(TerminalLoss),
    /// Registro completo substituído após recuperação.
    Restarted(TerminalRecord),
    /// `keep` alterado.
    Keep {
        /// Novo valor.
        keep: bool,
    },
    /// Programa finalizado.
    Finished(TerminalFinish),
    /// Terminal removido da vista.
    Removed,
    /// Status e registros OSC 7501 substituídos.
    Status {
        /// Status raiz; `None` quando limpo.
        status: Option<ProgramStatus>,
        /// Todos os registros por ID.
        records: BTreeMap<String, ProgramStatus>,
        /// Se já reportou alguma vez.
        reported: bool,
    },
    /// Contador de turnos atualizado.
    Turn {
        /// Novo turno.
        turn: u64,
        /// Palavra em que o turno terminou.
        state: String,
    },
    /// Título atualizado.
    Title {
        /// Novo título.
        title: String,
    },
    /// Mapa completo de labels substituído.
    Labels {
        /// Todos os labels atuais.
        labels: BTreeMap<String, String>,
        /// Registro completo quando passou a casar com o filtro.
        record: Option<TerminalRecord>,
    },
    /// Dimensões atualizadas.
    Size {
        /// Colunas.
        cols: u16,
        /// Linhas.
        rows: u16,
    },
    /// Foreground substituído ou limpo.
    Foreground {
        /// Processo observado.
        foreground: Option<ForegroundProcess>,
    },
    /// Evento de documento; ignorado por subscribers só de terminais.
    Doc,
    /// Evento desconhecido, preservado de forma forward-compatible.
    Unknown {
        /// Nome do evento.
        event_type: String,
    },
}

/// Envelope sequenciado de um evento.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventEnvelope {
    /// Sequência dentro do processo do Core.
    pub seq: u64,
    /// Terminal afetado; ausente em eventos de documento.
    pub terminal: Option<TerminalRef>,
    /// Evento tipado.
    pub event: HerdrEvent,
}

/// Fim ou perda do programa.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalLoss {
    /// Motivo do Core.
    pub reason: String,
    /// Código de saída.
    pub exit_code: Option<i32>,
    /// Sinal Unix.
    pub signal: Option<i32>,
    /// Tempo de fim, quando disponível.
    pub finished_ms: Option<u64>,
}

/// Finalização de um programa.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalFinish {
    /// Motivo do Core.
    pub reason: String,
    /// Código de saída.
    pub exit_code: Option<i32>,
    /// Sinal Unix.
    pub signal: Option<i32>,
    /// Tempo de fim em ms desde a época.
    pub finished_ms: u64,
}

impl From<TerminalFinish> for TerminalLoss {
    fn from(value: TerminalFinish) -> Self {
        Self {
            reason: value.reason,
            exit_code: value.exit_code,
            signal: value.signal,
            finished_ms: Some(value.finished_ms),
        }
    }
}

/// Canal de eventos com capacidade limitada.
#[derive(Debug)]
pub struct EventSubscription {
    pub(crate) events: tokio::sync::mpsc::Receiver<EventUpdate>,
    pub(crate) signals: tokio::sync::mpsc::UnboundedReceiver<StreamSignal>,
    shutdown: tokio::sync::watch::Sender<bool>,
}

impl EventSubscription {
    /// Recebe a próxima atualização. Reconexão é automática; todo snapshot
    /// novo vem com uma época maior.
    pub async fn next(&mut self) -> Result<EventUpdate, HerdrError> {
        loop {
            tokio::select! {
                biased;
                event = self.events.recv() => {
                    return event.ok_or_else(|| HerdrError::Transport("subscriber encerrou".into()));
                }
                signal = self.signals.recv() => {
                    match signal {
                        Some(StreamSignal::Lagged { skipped }) => {
                            return Ok(EventUpdate::Lagged { skipped });
                        }
                        Some(StreamSignal::ReconcileRequired { reason }) => {
                            return Ok(EventUpdate::ReconcileRequired { reason });
                        }
                        Some(StreamSignal::Disconnected { error }) => {
                            return Ok(EventUpdate::Disconnected { error });
                        }
                        None => return Err(HerdrError::Transport("subscriber encerrou".into())),
                    }
                }
            }
        }
    }

    /// Interrompe o subscriber e fecha somente as conexões `hc connect`.
    pub fn close(&self) {
        let _ = self.shutdown.send(true);
    }
}

#[derive(Debug)]
pub(crate) enum StreamSignal {
    Lagged {
        skipped: u64,
    },
    ReconcileRequired {
        reason: String,
    },
    Disconnected {
        error: String,
    },
}

/// Atualiza um registro sem inventar status a partir do exit.
pub(crate) fn apply_loss(record: &mut TerminalRecord, loss: TerminalLoss, finished: bool) {
    record.reason = Some(loss.reason);
    record.exit_code = loss.exit_code;
    record.signal = loss.signal;
    record.finished_ms = loss.finished_ms;
    record.pid = None;
    record.foreground = None;
    if finished {
        record.state = TerminalState::Finished;
        record.state_word = "finished".into();
    }
}
