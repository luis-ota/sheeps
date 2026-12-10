//! sheeps-herdr: adapter for `herdr-core` (`hc`).
//!
//! This crate is the only place in Sheeps that knows about JSON-RPC, `hc connect`,
//! sockets, machine addresses and the volatile details of Herdr. It exposes
//! runtime facts and typed operations; it does not decide success, approval,
//! queueing or run policy.

// Events carry the full record returned by the Core (`TerminalRecord`);
// the cache is rebuildable and the enum size is not on the critical path.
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
pub mod runtime_port;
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
pub use runtime_port::HerdrCoreRuntimePort;
pub use transport::stdio::StdioTransport;

use std::time::Duration;

use async_trait::async_trait;

/// Domain port over `herdr-core`.
///
/// The port hides volatile addresses, JSON-RPC and versions. Timeout is not
/// completion, and `idle`, `done` or exit zero are not success.
#[async_trait]
pub trait HerdrPort: Send + Sync {
    /// Performs `hello` and validates the capability matrix.
    async fn connect(&self) -> Result<HerdrCapabilities, HerdrError>;

    /// Creates a terminal with explicit `argv` and labels atomically.
    async fn spawn(&self, request: SpawnRequest) -> Result<TerminalRef, HerdrError>;

    /// Reads the complete, authoritative terminal record.
    async fn get(&self, terminal: &TerminalRef) -> Result<TerminalRecord, HerdrError>;

    /// Lists terminals with a label filter.
    async fn list(&self, filter: TerminalFilter) -> Result<TerminalSnapshot, HerdrError>;

    /// Sends input. `started: None` does not mean success.
    async fn send(&self, request: SendRequest) -> Result<SendOutcome, HerdrError>;

    /// Sends raw bytes (e.g., mouse or control sequences) without line-ending mangling.
    async fn send_raw(&self, _terminal: &TerminalRef, _bytes: &[u8]) -> Result<(), HerdrError> {
        Err(HerdrError::MissingCapability("terminal.send".into()))
    }

    /// Resizes a live terminal.
    async fn resize(
        &self,
        _terminal: &TerminalRef,
        _rows: u16,
        _cols: u16,
    ) -> Result<(), HerdrError> {
        Err(HerdrError::MissingCapability("terminal.resize".into()))
    }

    /// Reads output, marking incomplete reads.
    async fn read(&self, request: ReadRequest) -> Result<TerminalRead, HerdrError>;

    /// Waits for one turn; a timeout is a check-in.
    async fn wait(&self, request: WaitRequest) -> Result<WaitOutcome, HerdrError>;

    /// Applies a label patch while preserving ownership.
    async fn set_labels(
        &self,
        terminal: &TerminalRef,
        labels: LabelPatch,
    ) -> Result<TerminalRecord, HerdrError>;

    /// Enables/disables recovery with a new shell.
    async fn set_keep(
        &self,
        terminal: &TerminalRef,
        keep: bool,
    ) -> Result<TerminalRecord, HerdrError>;

    /// Presses the stop key; never escalates to kill.
    async fn interrupt(
        &self,
        terminal: &TerminalRef,
        timeout: Duration,
    ) -> Result<InterruptOutcome, HerdrError>;

    /// Ends the program with hangup → terminate → kill.
    async fn kill(&self, terminal: &TerminalRef) -> Result<TerminalRecord, HerdrError>;

    /// Cancels the tree and the run's nodes, validating ownership.
    async fn cancel_tree(
        &self,
        root: &TerminalRef,
        policy: CancelPolicy,
    ) -> Result<CancelOutcome, HerdrError>;

    /// Subscribes to events on a dedicated connection with snapshot and reconnection.
    async fn subscribe(&self, filter: EventFilter) -> Result<EventSubscription, HerdrError>;

    /// Returns the plan for the CLI to run `hc attach` with inherited stdio.
    fn attach_plan(
        &self,
        terminal: &TerminalRef,
        mode: AttachMode,
    ) -> Result<AttachPlan, HerdrError>;
}
