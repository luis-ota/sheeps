//! Dedicated subscription loop, with heartbeat, lag and reconnection.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use serde_json::json;
use tokio::sync::{mpsc, watch};
use tokio::time::sleep;
use tracing::warn;

use super::EventSubscription;
use crate::capabilities::PROTOCOL_GENERATION;
use crate::client::HerdrConfig;
use crate::error::HerdrError;
use crate::events::{
    EventUpdate, SnapshotCause, StreamSignal, event_from_wire, hello_to_capabilities,
    terminal_from_wire,
};
use crate::model::EventFilter;
use crate::rpc::wire;
use crate::rpc::{EVENTS_SUBSCRIBE, HELLO, InboundMessage, MACHINE_LIST, RpcConnection};
use crate::transport::{Transport, stdio::StdioTransport};
/// Starts the dedicated subscriber.
pub(crate) fn spawn(
    config: HerdrConfig,
    filter: EventFilter,
    capacity: usize,
) -> EventSubscription {
    let (events_tx, events) = mpsc::channel(capacity.max(1));
    let (signals_tx, signals) = mpsc::unbounded_channel();
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    tokio::spawn(run(config, filter, events_tx, signals_tx, shutdown_rx));
    EventSubscription {
        events,
        signals,
        shutdown: shutdown_tx,
    }
}

async fn run(
    config: HerdrConfig,
    filter: EventFilter,
    events: mpsc::Sender<EventUpdate>,
    signals: mpsc::UnboundedSender<StreamSignal>,
    mut shutdown: watch::Receiver<bool>,
) {
    let mut epoch = 0_u64;
    let mut backoff = config.reconnect_backoff;
    loop {
        if *shutdown.borrow() {
            break;
        }
        epoch += 1;
        match stream_once(&config, &filter, epoch, &events, &signals, &mut shutdown).await {
            Ok(()) => {
                backoff = config.reconnect_backoff;
                if *shutdown.borrow() {
                    break;
                }
            }
            Err(err) => {
                if *shutdown.borrow() {
                    break;
                }
                warn!(kind = err.kind(), "Herdr subscriber will be reconnected");
                let signal = match &err {
                    HerdrError::ReconcileRequired(reason) => StreamSignal::ReconcileRequired {
                        reason: reason.clone(),
                    },
                    _ => StreamSignal::Disconnected {
                        error: format!("{err}"),
                    },
                };
                let _ = signals.send(signal);
            }
        }
        tokio::select! {
            _ = shutdown.changed() => break,
            _ = sleep(with_jitter(backoff)) => {}
        }
        backoff = (backoff.saturating_mul(2)).min(Duration::from_secs(30));
    }
}

async fn stream_once(
    config: &HerdrConfig,
    filter: &EventFilter,
    epoch: u64,
    events: &mpsc::Sender<EventUpdate>,
    signals: &mpsc::UnboundedSender<StreamSignal>,
    shutdown: &mut watch::Receiver<bool>,
) -> Result<(), HerdrError> {
    let transport = StdioTransport::spawn(
        &config.hc_program,
        &config.connect_args(),
        &config.connect_environment(),
        config.max_line_bytes,
    )?;
    let transport: Arc<dyn Transport> = Arc::new(transport);
    let connection = RpcConnection::new(transport, config.event_capacity);
    let mut notifications = connection
        .take_notifications()
        .ok_or_else(|| HerdrError::Internal("notification channel unavailable".into()))?;

    let result = async {
        let hello: wire::HelloResult = serde_json::from_value(
            connection
                .request(
                    HELLO,
                    json!({"generation": PROTOCOL_GENERATION, "framed": false}),
                    config.request_timeout,
                )
                .await?,
        )
        .map_err(|err| HerdrError::Internal(format!("invalid hello: {err}")))?;
        let capabilities = hello_to_capabilities(hello, config.validation_mode)?;
        capabilities.require_method(EVENTS_SUBSCRIBE)?;

        let mut aliases = BTreeMap::new();
        if capabilities.supports_method(MACHINE_LIST) {
            let machines: wire::MachineListResult = serde_json::from_value(
                connection
                    .request(MACHINE_LIST, json!({}), config.request_timeout)
                    .await?,
            )
            .map_err(|err| HerdrError::Internal(format!("invalid machine.list: {err}")))?;
            aliases = machines
                .machines
                .into_iter()
                .map(|machine| (machine.id, machine.name))
                .collect();
        }

        let mut params = json!({"labels": filter.labels});
        if let Some(terminal) = &filter.terminal {
            if terminal.core_id != capabilities.core_id() {
                return Err(HerdrError::Conflict(
                    "terminal filter belongs to another core".into(),
                ));
            }
            let alias = terminal
                .machine_id
                .as_ref()
                .and_then(|id| aliases.get(id))
                .map(String::as_str);
            if terminal.machine_id.is_some() && alias.is_none() {
                return Err(HerdrError::MachineUnknown(
                    terminal.machine_id.clone().unwrap_or_default(),
                ));
            }
            params["terminal"] = json!(terminal.address(alias));
        }
        if let Some(parent) = &filter.children_of {
            if parent.core_id != capabilities.core_id() {
                return Err(HerdrError::Conflict(
                    "children_of belongs to another core".into(),
                ));
            }
            let alias = parent
                .machine_id
                .as_ref()
                .and_then(|id| aliases.get(id))
                .map(String::as_str);
            params["children_of"] = json!(parent.address(alias));
        }

        let snapshot: wire::SubscribeResult = serde_json::from_value(
            connection
                .request(EVENTS_SUBSCRIBE, params, config.request_timeout)
                .await?,
        )
        .map_err(|err| HerdrError::Internal(format!("invalid events.subscribe: {err}")))?;
        if snapshot.channel.is_some() {
            return Err(HerdrError::NeedsFramed(
                "Core answered framed despite plain hello".into(),
            ));
        }
        let terminals = snapshot
            .terminals
            .into_iter()
            .map(|terminal| terminal_from_wire(terminal, capabilities.core_id(), &aliases))
            .collect::<Result<Vec<_>, _>>()?;
        if events
            .try_send(EventUpdate::Snapshot {
                epoch,
                seq: snapshot.seq,
                cause: if epoch == 1 {
                    SnapshotCause::Initial
                } else {
                    SnapshotCause::Reconnect
                },
                terminals,
            })
            .is_err()
        {
            let _ = signals.send(StreamSignal::Lagged { skipped: 1 });
            return Err(HerdrError::ReconcileRequired(
                "initial snapshot did not fit in the consumer queue".into(),
            ));
        }
        let mut current_seq = snapshot.seq;

        loop {
            let params = tokio::select! {
                biased;
                _ = shutdown.changed() => return Ok(()),
                params = tokio::time::timeout(config.heartbeat_timeout, notifications.recv()) => {
                    params.map_err(|_| HerdrError::ReconcileRequired("heartbeat delayed".into()))?
                        .ok_or_else(|| HerdrError::Transport("notifications ended".into()))?
                }
            };
            let message = InboundMessage::from_value(params)?;
            match message {
                InboundMessage::Notification { method, params } => match method.as_str() {
                    "event" => {
                        let event = event_from_wire(params, capabilities.core_id(), &aliases)?;
                        require_contiguous_seq(current_seq, event.seq, "event")?;
                        if events
                            .try_send(EventUpdate::Event { epoch, event })
                            .is_err()
                        {
                            let _ = signals.send(StreamSignal::Lagged { skipped: 1 });
                            return Err(HerdrError::ReconcileRequired(
                                "event queue full; a new snapshot is required".into(),
                            ));
                        }
                        current_seq += 1;
                    }
                    "heartbeat" => {
                        let heartbeat: Heartbeat =
                            serde_json::from_value(params).map_err(|err| {
                                HerdrError::ReconcileRequired(format!("invalid heartbeat: {err}"))
                            })?;
                        require_forward_seq(current_seq, heartbeat.seq, "heartbeat")?;
                        if events
                            .try_send(EventUpdate::Heartbeat {
                                epoch,
                                seq: heartbeat.seq,
                            })
                            .is_err()
                        {
                            let _ = signals.send(StreamSignal::Lagged { skipped: 1 });
                            return Err(HerdrError::ReconcileRequired(
                                "heartbeat queue full".into(),
                            ));
                        }
                        current_seq = heartbeat.seq;
                    }
                    "missed" => {
                        let missed: Missed = serde_json::from_value(params).map_err(|err| {
                            HerdrError::ReconcileRequired(format!("invalid missed: {err}"))
                        })?;
                        if missed.seq < current_seq {
                            return Err(HerdrError::ReconcileRequired(
                                "missed with a regressing sequence".into(),
                            ));
                        }
                        let terminals = missed
                            .terminals
                            .into_iter()
                            .map(|terminal| {
                                terminal_from_wire(terminal, capabilities.core_id(), &aliases)
                            })
                            .collect::<Result<Vec<_>, _>>()?;
                        if events
                            .try_send(EventUpdate::Snapshot {
                                epoch,
                                seq: missed.seq,
                                cause: SnapshotCause::Missed,
                                terminals,
                            })
                            .is_err()
                        {
                            let _ = signals.send(StreamSignal::Lagged { skipped: 1 });
                            return Err(HerdrError::ReconcileRequired(
                                "missed snapshot did not fit in the queue".into(),
                            ));
                        }
                        current_seq = missed.seq;
                    }
                    other => {
                        warn!(method = other, "unknown notification ignored");
                    }
                },
                InboundMessage::Response { .. } => {
                    return Err(HerdrError::ReconcileRequired(
                        "unexpected response on the dedicated event connection".into(),
                    ));
                }
            }
        }
    }
    .await;

    connection.close().await;
    result
}

fn require_contiguous_seq(current: u64, next: u64, source: &str) -> Result<(), HerdrError> {
    if next == current + 1 {
        return Ok(());
    }
    if next <= current {
        return Err(HerdrError::ReconcileRequired(format!(
            "{source} duplicate or regressing: {next} <= {current}"
        )));
    }
    Err(HerdrError::ReconcileRequired(format!(
        "{source} with gap: expected {}, received {next}",
        current + 1
    )))
}

fn require_forward_seq(current: u64, next: u64, source: &str) -> Result<(), HerdrError> {
    if next < current {
        return Err(HerdrError::ReconcileRequired(format!(
            "{source} with a regressing sequence: {next} < {current}"
        )));
    }
    Ok(())
}

fn with_jitter(backoff: Duration) -> Duration {
    let fraction = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos()
        % 250;
    backoff.saturating_add(backoff / 4 * fraction / 100)
}

#[derive(Debug, Deserialize)]
struct Heartbeat {
    seq: u64,
}

#[derive(Debug, Deserialize)]
struct Missed {
    seq: u64,
    #[serde(default)]
    terminals: Vec<wire::TerminalWire>,
}
