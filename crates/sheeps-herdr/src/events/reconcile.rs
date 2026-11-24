//! Conversão de snapshots e notificações de wire para fatos observáveis.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;

use crate::capabilities::{
    CoreIdentity, HerdrCapabilities, SUPPORTED_CORE_VERSION, ValidationMode,
};
use crate::error::HerdrError;
use crate::events::{EventEnvelope, HerdrEvent, TerminalFinish, TerminalLoss};
use crate::model::{
    BlockedKind, ForegroundProcess, MachineView, ProgramStatus, TerminalRecord, TerminalRef,
    TerminalSnapshot, TerminalState, TerminalStatus,
};
use crate::rpc::wire;

/// Converte `hello` e valida a matriz de capacidades.
pub(crate) fn hello_to_capabilities(
    hello: wire::HelloResult,
    mode: ValidationMode,
) -> Result<HerdrCapabilities, HerdrError> {
    let mut warnings = Vec::new();
    let mut capabilities = HerdrCapabilities {
        core: CoreIdentity {
            id: hello.core.id,
            name: hello.core.name,
        },
        core_version: hello.version,
        protocol_generation: hello.generation,
        methods: hello.methods.into_iter().collect(),
        features: hello.features.into_iter().collect(),
        framed: hello.framed,
        keeps_running_after_logout: hello.keeps_running_after_logout,
        logout_linger_user: hello.logout_linger_user,
        warnings: std::mem::take(&mut warnings),
    };
    capabilities.validate(mode)?;
    if capabilities.core_version != SUPPORTED_CORE_VERSION {
        warnings.push(format!(
            "core {} não está na matriz testada {}; executando em modo compatível",
            capabilities.core_version, SUPPORTED_CORE_VERSION
        ));
        capabilities.warnings = warnings;
    }
    Ok(capabilities)
}

/// Converte uma máquina de wire.
pub(crate) fn machine_from_wire(machine: wire::MachineWire) -> MachineView {
    MachineView {
        id: machine.id,
        name: machine.name,
        host: machine.host,
        version: machine.version,
        state: machine.state,
        target: machine.target,
        session: machine.session,
        temporary: machine.temporary,
        via: machine.via,
        why: machine.why,
        since_ms: machine.since_ms,
        keeps_running_after_logout: machine.keeps_running_after_logout,
        logout_linger_user: machine.logout_linger_user,
    }
}

/// Converte um terminal, resolvendo o alias atual para o ID permanente.
pub(crate) fn terminal_from_wire(
    terminal: wire::TerminalWire,
    core_id: &str,
    aliases: &BTreeMap<String, String>,
) -> Result<TerminalRecord, HerdrError> {
    let terminal_ref = ref_from_address(core_id, &terminal.address, aliases)?;
    let parent = terminal
        .parent
        .as_deref()
        .map(|address| ref_from_address(core_id, address, aliases))
        .transpose()?;
    let status = terminal.status.map(status_from_wire);
    let records = terminal
        .records
        .into_iter()
        .map(|(id, status)| (id, status_from_wire(status)))
        .collect();
    let foreground = terminal.foreground.map(|foreground| ForegroundProcess {
        pid: foreground.pid,
        name: foreground.name,
        argv: foreground.argv,
        cwd: foreground.cwd,
    });
    let state = match terminal.state.as_str() {
        "live" => TerminalState::Live,
        "finished" => TerminalState::Finished,
        _ => TerminalState::Unknown,
    };
    Ok(TerminalRecord {
        terminal: terminal_ref,
        state,
        state_word: terminal.state,
        status,
        records,
        reported: terminal.reported,
        turn: terminal.turn,
        parent,
        labels: terminal.labels,
        name: terminal.name,
        title: terminal.title,
        reason: terminal.reason,
        exit_code: terminal.exit_code,
        signal: terminal.signal,
        pid: terminal.pid,
        foreground,
        keep: terminal.keep,
        cols: terminal.cols,
        rows: terminal.rows,
        created_ms: terminal.created_ms,
        finished_ms: terminal.finished_ms,
        status_ms: terminal.status_ms,
        screen: terminal.screen,
        argv: terminal.argv,
        cwd: terminal.cwd,
    })
}

/// Converte um snapshot de listagem.
pub(crate) fn snapshot_from_wire(
    snapshot: wire::ListResult,
    core_id: &str,
    aliases: &BTreeMap<String, String>,
) -> Result<TerminalSnapshot, HerdrError> {
    let terminals = snapshot
        .terminals
        .into_iter()
        .map(|terminal| terminal_from_wire(terminal, core_id, aliases))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(TerminalSnapshot {
        terminals,
        hidden_finished: snapshot.hidden_finished,
        machines: snapshot
            .machines
            .into_iter()
            .map(machine_from_wire)
            .collect(),
    })
}

/// Converte uma notificação `event`, `heartbeat` ou `missed`.
///
/// O chamador entrega `event`; `heartbeat` e `missed` são tratados no
/// subscriber antes desta função.
pub fn event_from_wire(
    value: Value,
    core_id: &str,
    aliases: &BTreeMap<String, String>,
) -> Result<EventEnvelope, HerdrError> {
    let notification: EventNotification = serde_json::from_value(value)
        .map_err(|err| HerdrError::ReconcileRequired(format!("evento inválido: {err}")))?;
    let terminal = notification
        .terminal
        .as_deref()
        .map(|address| ref_from_address(core_id, address, aliases))
        .transpose()?;

    let event_type = notification.event_type.clone();
    let event = match event_type.as_str() {
        "created" | "restarted" => {
            let record: wire::TerminalWire = serde_json::from_value(notification.data)
                .map_err(|err| HerdrError::ReconcileRequired(format!("{event_type}: {err}")))?;
            let record = terminal_from_wire(record, core_id, aliases)?;
            if notification.event_type == "created" {
                HerdrEvent::Created(record)
            } else {
                HerdrEvent::Restarted(record)
            }
        }
        "lost" => {
            let data: LossData = serde_json::from_value(notification.data)
                .map_err(|err| HerdrError::ReconcileRequired(format!("lost: {err}")))?;
            HerdrEvent::Lost(TerminalLoss {
                reason: data.reason,
                exit_code: data.exit_code,
                signal: data.signal,
                finished_ms: data.finished_ms,
            })
        }
        "finished" => {
            let data: FinishData = serde_json::from_value(notification.data)
                .map_err(|err| HerdrError::ReconcileRequired(format!("finished: {err}")))?;
            HerdrEvent::Finished(TerminalFinish {
                reason: data.reason,
                exit_code: data.exit_code,
                signal: data.signal,
                finished_ms: data.finished_ms,
            })
        }
        "keep" => {
            let data: KeepData = serde_json::from_value(notification.data)
                .map_err(|err| HerdrError::ReconcileRequired(format!("keep: {err}")))?;
            HerdrEvent::Keep { keep: data.keep }
        }
        "removed" => HerdrEvent::Removed,
        "status" => {
            let data: StatusData = serde_json::from_value(notification.data)
                .map_err(|err| HerdrError::ReconcileRequired(format!("status: {err}")))?;
            HerdrEvent::Status {
                status: data.status.map(status_from_wire),
                records: data
                    .records
                    .into_iter()
                    .map(|(id, status)| (id, status_from_wire(status)))
                    .collect(),
                reported: data.reported,
            }
        }
        "turn" => {
            let data: TurnData = serde_json::from_value(notification.data)
                .map_err(|err| HerdrError::ReconcileRequired(format!("turn: {err}")))?;
            HerdrEvent::Turn {
                turn: data.turn,
                state: data.state,
            }
        }
        "title" => {
            let data: TitleData = serde_json::from_value(notification.data)
                .map_err(|err| HerdrError::ReconcileRequired(format!("title: {err}")))?;
            HerdrEvent::Title { title: data.title }
        }
        "labels" => {
            let data: LabelsData = serde_json::from_value(notification.data)
                .map_err(|err| HerdrError::ReconcileRequired(format!("labels: {err}")))?;
            let record = data
                .record
                .map(|record| terminal_from_wire(record, core_id, aliases))
                .transpose()?;
            HerdrEvent::Labels {
                labels: data.labels,
                record,
            }
        }
        "size" => {
            let data: SizeData = serde_json::from_value(notification.data)
                .map_err(|err| HerdrError::ReconcileRequired(format!("size: {err}")))?;
            HerdrEvent::Size {
                cols: data.cols,
                rows: data.rows,
            }
        }
        "foreground" => {
            let foreground: Option<wire::ForegroundWire> =
                serde_json::from_value(notification.data)
                    .map_err(|err| HerdrError::ReconcileRequired(format!("foreground: {err}")))?;
            HerdrEvent::Foreground {
                foreground: foreground.map(|foreground| ForegroundProcess {
                    pid: foreground.pid,
                    name: foreground.name,
                    argv: foreground.argv,
                    cwd: foreground.cwd,
                }),
            }
        }
        "doc" => HerdrEvent::Doc,
        other => HerdrEvent::Unknown {
            event_type: other.to_owned(),
        },
    };

    Ok(EventEnvelope {
        seq: notification.seq,
        terminal,
        event,
    })
}

pub(crate) fn terminal_ref_from_address(
    core_id: &str,
    address: &str,
    aliases: &BTreeMap<String, String>,
) -> Result<TerminalRef, HerdrError> {
    ref_from_address(core_id, address, aliases)
}

fn ref_from_address(
    core_id: &str,
    address: &str,
    aliases: &BTreeMap<String, String>,
) -> Result<TerminalRef, HerdrError> {
    if let Some((alias, terminal_id)) = address.split_once('/') {
        let machine_id = aliases
            .iter()
            .find_map(|(id, current)| (current == alias).then_some(id.clone()))
            .ok_or_else(|| HerdrError::MachineUnknown(alias.to_owned()))?;
        Ok(TerminalRef::remote(core_id, machine_id, terminal_id))
    } else {
        Ok(TerminalRef::local(core_id, address))
    }
}

fn status_from_wire(status: wire::StatusWire) -> ProgramStatus {
    ProgramStatus {
        state: TerminalStatus::from_word(&status.state),
        word: status.state,
        kind: status
            .kind
            .as_deref()
            .map(|kind| BlockedKind::from_word(Some(kind))),
        msg: status.msg,
        app: status.app,
        progress: status.progress,
        title: status.title,
    }
}

#[derive(Debug, Deserialize)]
struct EventNotification {
    seq: u64,
    #[serde(rename = "type")]
    event_type: String,
    #[serde(default)]
    terminal: Option<String>,
    #[serde(default)]
    data: Value,
}

#[derive(Debug, Deserialize)]
struct LossData {
    reason: String,
    #[serde(default)]
    exit_code: Option<i32>,
    #[serde(default)]
    signal: Option<i32>,
    #[serde(default)]
    finished_ms: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct FinishData {
    reason: String,
    #[serde(default)]
    exit_code: Option<i32>,
    #[serde(default)]
    signal: Option<i32>,
    finished_ms: u64,
}

#[derive(Debug, Deserialize)]
struct KeepData {
    keep: bool,
}

#[derive(Debug, Deserialize)]
struct StatusData {
    #[serde(default)]
    status: Option<wire::StatusWire>,
    #[serde(default)]
    records: BTreeMap<String, wire::StatusWire>,
    #[serde(default)]
    reported: bool,
}

#[derive(Debug, Deserialize)]
struct TurnData {
    turn: u64,
    #[serde(default)]
    state: String,
}

#[derive(Debug, Deserialize)]
struct TitleData {
    title: String,
}

#[derive(Debug, Deserialize)]
struct LabelsData {
    labels: BTreeMap<String, String>,
    #[serde(default)]
    record: Option<wire::TerminalWire>,
}

#[derive(Debug, Deserialize)]
struct SizeData {
    cols: u16,
    rows: u16,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn terminal_remoto_usa_id_permanente_da_maquina() {
        let aliases = BTreeMap::from([("machine-id".into(), "vps".into())]);
        let wire = serde_json::from_value(json!({
            "address":"vps/t7",
            "parent":"t3",
            "labels":{},
            "argv":["agent"],
            "cwd":"/tmp",
            "state":"live",
            "created_ms":1,
            "screen":"exact",
            "cols":120,
            "rows":40
        }))
        .unwrap();
        let record = terminal_from_wire(wire, "core", &aliases).unwrap();
        assert_eq!(
            record.terminal,
            TerminalRef::remote("core", "machine-id", "t7")
        );
        assert_eq!(record.parent, Some(TerminalRef::local("core", "t3")));
    }

    #[test]
    fn alias_desconhecido_falha_fechado() {
        let wire = serde_json::from_value(json!({
            "address":"gone/t7","labels":{},"argv":[],"cwd":"/tmp",
            "state":"live","created_ms":1,"screen":"exact","cols":1,"rows":1
        }))
        .unwrap();
        assert!(matches!(
            terminal_from_wire(wire, "core", &BTreeMap::new()),
            Err(HerdrError::MachineUnknown(_))
        ));
    }

    #[test]
    fn evento_status_desconhecido_nao_inventa_estado() {
        let event = event_from_wire(
            json!({
                "seq":11,
                "type":"status",
                "terminal":"t7",
                "data":{"status":{"state":"future"},"records":{},"reported":true}
            }),
            "core",
            &BTreeMap::new(),
        )
        .unwrap();
        match event.event {
            HerdrEvent::Status { status, .. } => {
                assert_eq!(status.unwrap().state, TerminalStatus::Unknown);
            }
            other => panic!("evento inesperado: {other:?}"),
        }
    }
}
