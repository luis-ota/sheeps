//! Event subscription, heartbeat and reconciliation.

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
use crate::model::{ForegroundProcess, ProgramStatus, TerminalRecord, TerminalRef, TerminalState};

/// Reason for an authoritative snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SnapshotCause {
    /// First subscription.
    Initial,
    /// Reconnection; old cursor was discarded.
    Reconnect,
    /// `missed` notification with a new snapshot.
    Missed,
}

/// Update delivered to the consumer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum EventUpdate {
    /// Atomic snapshot of terminals.
    Snapshot {
        /// Subscription epoch, incremented on each reconnection.
        epoch: u64,
        /// Initial sequence of the snapshot.
        seq: u64,
        /// Snapshot reason.
        cause: SnapshotCause,
        /// Observed terminals.
        terminals: Vec<TerminalRecord>,
    },
    /// Sequenced event.
    Event {
        /// Subscription epoch.
        epoch: u64,
        /// Enveloped event.
        event: EventEnvelope,
    },
    /// Heartbeat do Core.
    Heartbeat {
        /// Subscription epoch.
        epoch: u64,
        /// Current sequence.
        seq: u64,
    },
    /// The consumer fell behind and the local queue filled up.
    Lagged {
        /// Undelivered events, at minimum.
        skipped: u64,
    },
    /// Gap, invalid event or late heartbeat.
    ReconcileRequired {
        /// Stable reason.
        reason: String,
    },
    /// Event connection dropped; the subscriber will try to reconnect.
    Disconnected {
        /// Description without terminal content.
        error: String,
    },
}

/// Typed event applied to the observed cache.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum HerdrEvent {
    /// Full record created.
    Created(TerminalRecord),
    /// Program lost; terminal kept alive when `keep`.
    Lost(TerminalLoss),
    /// Full record replaced after recovery.
    Restarted(TerminalRecord),
    /// `keep` changed.
    Keep {
        /// New value.
        keep: bool,
    },
    /// Program finished.
    Finished(TerminalFinish),
    /// Terminal removed from the view.
    Removed,
    /// Status and OSC 7501 records replaced.
    Status {
        /// Root status; `None` when cleared.
        status: Option<ProgramStatus>,
        /// All records by ID.
        records: BTreeMap<String, ProgramStatus>,
        /// Whether it has ever reported.
        reported: bool,
    },
    /// Turn counter updated.
    Turn {
        /// New turn.
        turn: u64,
        /// Word in which the turn ended.
        state: String,
    },
    /// Title updated.
    Title {
        /// New title.
        title: String,
    },
    /// Full label map replaced.
    Labels {
        /// All current labels.
        labels: BTreeMap<String, String>,
        /// Full record when it started matching the filter.
        record: Option<TerminalRecord>,
    },
    /// Dimensions updated.
    Size {
        /// Columns.
        cols: u16,
        /// Rows.
        rows: u16,
    },
    /// Foreground replaced or cleared.
    Foreground {
        /// Observed process.
        foreground: Option<ForegroundProcess>,
    },
    /// Document event; ignored by terminal-only subscribers.
    Doc,
    /// Unknown event, preserved in a forward-compatible way.
    Unknown {
        /// Event name.
        event_type: String,
    },
}

/// Sequenced envelope of an event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventEnvelope {
    /// Sequence within the Core process.
    pub seq: u64,
    /// Affected terminal; absent in document events.
    pub terminal: Option<TerminalRef>,
    /// Typed event.
    pub event: HerdrEvent,
}

/// End or loss of the program.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalLoss {
    /// Core reason.
    pub reason: String,
    /// Exit code.
    pub exit_code: Option<i32>,
    /// Unix signal.
    pub signal: Option<i32>,
    /// End time, when available.
    pub finished_ms: Option<u64>,
}

/// Finalization of a program.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalFinish {
    /// Core reason.
    pub reason: String,
    /// Exit code.
    pub exit_code: Option<i32>,
    /// Unix signal.
    pub signal: Option<i32>,
    /// End time in ms since the epoch.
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

/// Event channel with limited capacity.
#[derive(Debug)]
pub struct EventSubscription {
    pub(crate) events: tokio::sync::mpsc::Receiver<EventUpdate>,
    pub(crate) signals: tokio::sync::mpsc::UnboundedReceiver<StreamSignal>,
    shutdown: tokio::sync::watch::Sender<bool>,
}

impl EventSubscription {
    /// Receives the next update. Reconnection is automatic; every new snapshot
    /// comes with a greater epoch.
    pub async fn next(&mut self) -> Result<EventUpdate, HerdrError> {
        tokio::select! {
            biased;
            event = self.events.recv() => {
                event.ok_or_else(|| HerdrError::Transport("subscriber ended".into()))
            }
            signal = self.signals.recv() => {
                match signal {
                    Some(StreamSignal::Lagged { skipped }) => Ok(EventUpdate::Lagged { skipped }),
                    Some(StreamSignal::ReconcileRequired { reason }) => {
                        Ok(EventUpdate::ReconcileRequired { reason })
                    }
                    Some(StreamSignal::Disconnected { error }) => {
                        Ok(EventUpdate::Disconnected { error })
                    }
                    None => Err(HerdrError::Transport("subscriber ended".into())),
                }
            }
        }
    }

    /// Non-blocking receive of the next queued update or stream signal.
    pub fn try_recv(&mut self) -> Result<EventUpdate, tokio::sync::mpsc::error::TryRecvError> {
        if let Ok(event) = self.events.try_recv() {
            return Ok(event);
        }
        match self.signals.try_recv() {
            Ok(StreamSignal::Lagged { skipped }) => Ok(EventUpdate::Lagged { skipped }),
            Ok(StreamSignal::ReconcileRequired { reason }) => {
                Ok(EventUpdate::ReconcileRequired { reason })
            }
            Ok(StreamSignal::Disconnected { error }) => Ok(EventUpdate::Disconnected { error }),
            Err(err) => Err(err),
        }
    }

    /// Creates a subscription backed by in-memory channels for testing.
    pub fn in_memory(capacity: usize) -> (tokio::sync::mpsc::Sender<EventUpdate>, Self) {
        let (events_tx, events) = tokio::sync::mpsc::channel(capacity.max(1));
        let (_signals_tx, signals) = tokio::sync::mpsc::unbounded_channel();
        let (shutdown_tx, _shutdown_rx) = tokio::sync::watch::channel(false);
        (
            events_tx,
            Self {
                events,
                signals,
                shutdown: shutdown_tx,
            },
        )
    }

    /// Stops the subscriber and closes only the `hc connect` connections.
    pub fn close(&self) {
        let _ = self.shutdown.send(true);
    }
}

#[derive(Debug)]
pub(crate) enum StreamSignal {
    Lagged { skipped: u64 },
    ReconcileRequired { reason: String },
    Disconnected { error: String },
}

/// Updates a record without inventing a status from the exit.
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
