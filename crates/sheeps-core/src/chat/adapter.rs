//! Chat adapter port.
//!
//! The adapter carries bytes and returns typed observations with evidence. It
//! does not decide success, does not read the screen as a transcript and does
//! not invent a conclusion: silence becomes `unknown` at the deadline, never
//! `done`.

use serde::{Deserialize, Serialize};

use crate::chat::gate::{ActionCommand, ActionKind, RiskClass};
use crate::chat::ids::{QueueItemId, SessionId, TurnId};
use crate::chat::queue::AckEvidence;
use crate::chat::turn::TurnState;
use crate::ids::BotId;

/// How text reaches the sheep.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StreamMode {
    /// No streaming; messages arrive whole.
    None,
    /// Declared chunks.
    Chunked,
    /// Adapter-specific protocol.
    Protocol,
}

/// How the adapter recognizes the end of a turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnEndMode {
    /// `turn_started`/`turn_finished` messages with a nonce.
    Protocol,
    /// Observed transition from working to done/idle.
    Status,
    /// Process exit.
    Exit,
    /// Nothing observable; the deadline becomes `unknown`.
    Timeout,
}

/// Available interrupt mechanism.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InterruptMode {
    /// Interrupt signal.
    Signal,
    /// Tree termination.
    Kill,
    /// Adapter protocol.
    Protocol,
}

/// Who hosts the gates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalMode {
    /// Mediated actions go through Sheeps policy.
    Sheeps,
    /// The CLI asks in its own terminal; chat only displays it.
    Bot,
    /// No gate is possible; the session is `ungated`.
    None,
}

/// Capability manifest, validated before the first dispatch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    /// Schema version (only 1).
    pub schema_version: u32,
    /// Adapter.
    pub adapter_id: String,
    /// Package version.
    pub adapter_version: String,
    /// Core protocol generation.
    pub core_generation: u32,
    /// Capabilities.
    pub capabilities: Capabilities,
}

/// Declared capabilities; an absent one never enables behavior.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capabilities {
    /// Streaming.
    pub stream: StreamMode,
    /// End-of-turn detection.
    pub turn_end: TurnEndMode,
    /// Steering is opt-in and requires a documented protocol.
    pub steer: bool,
    /// Steering protocol, required when `steer` is set.
    pub steer_protocol: String,
    /// Interrupt.
    pub interrupt: InterruptMode,
    /// Are tokens reported?
    pub tokens: bool,
    /// Is cost reported?
    pub cost: bool,
    /// Is context reported?
    pub context: bool,
    /// Gates.
    pub approvals: ApprovalMode,
    /// Available artifacts.
    pub artifacts: Vec<String>,
    /// Structured actions that may create a gate.
    pub actions: Vec<ActionKind>,
}

impl Manifest {
    /// Minimal profile for an adapter without a manifest.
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

    /// The adapter declares mediated actions?
    pub fn mediates_actions(&self) -> bool {
        self.capabilities.approvals == ApprovalMode::Sheeps && !self.capabilities.actions.is_empty()
    }

    /// Whether the manifest declares support for one action family.
    pub fn declares(&self, kind: ActionKind) -> bool {
        self.mediates_actions() && self.capabilities.actions.contains(&kind)
    }

    /// Validates schema, steering and artifact names.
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

    /// Manifest hash, stable for audit.
    pub fn hash(&self) -> Option<crate::hash::ContentHash> {
        crate::hash::ContentHash::compute_json(self).ok()
    }
}

/// Manifest validation errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManifestError {
    /// Unsupported schema version.
    Schema,
    /// Empty identity.
    Identity,
    /// Invalid generation.
    Generation,
    /// Steering without a protocol.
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

/// Binding between a session and a core terminal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalBinding {
    /// Stable id of the core instance.
    pub core_id: String,
    /// Machine, when remote.
    pub machine_id: Option<String>,
    /// Terminal in the core.
    pub terminal_id: String,
    /// Increments on every recreation.
    pub generation: u32,
}

impl TerminalBinding {
    /// Creates and validates the binding.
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

/// Request to obtain or recreate the session terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnsureTerminalRequest {
    /// Owning session.
    pub session_id: SessionId,
    /// Owning bot name (display only, never an identity).
    pub bot_id: String,
    /// Registered identity of the sheep, when the session has one pinned. The
    /// adapter may label the terminal with it so the canvas can show a tile.
    /// A chat terminal carries no run ownership, so this never makes it a run.
    pub sheep_bot_id: Option<BotId>,
    /// Flock.
    pub flock_id: String,
    /// Expected generation; the adapter returns the effective one.
    pub generation: u32,
    /// Program and arguments.
    pub argv: Vec<String>,
    /// Working directory.
    pub cwd: String,
}

/// Internal delivery envelope. Never typed by the human.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryEnvelope {
    /// Queue item.
    pub queue_item_id: QueueItemId,
    /// Correlated nonce.
    pub nonce: String,
    /// Human text.
    pub text: String,
    /// Open turn.
    pub turn_id: TurnId,
    /// Session.
    pub session_id: SessionId,
}

/// Result of one write attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeliveryReceipt {
    /// The adapter confirmed the start with evidence.
    Accepted {
        /// Persistable evidence.
        evidence: AckEvidence,
    },
    /// The write may have happened; the result is not knowable.
    Ambiguous {
        /// Sanitized class.
        class: AdapterErrorClass,
    },
    /// Definitive failure before any acceptance.
    Rejected {
        /// Sanitized class.
        class: AdapterErrorClass,
    },
}

/// Adapter health.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdapterHealth {
    /// Ready, with the core id.
    Ready {
        /// Stable core id.
        core_id: String,
    },
    /// Unavailable; the session becomes `disconnected`.
    Unavailable {
        /// Stable class.
        class: AdapterErrorClass,
        /// Sanitized message.
        message: String,
    },
}

/// Adapter error class.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdapterErrorClass {
    /// Closed socket/pipe.
    Transport,
    /// Adapter crashed or protocol diverged.
    Adapter,
    /// Incompatible protocol generation.
    Incompatible,
    /// Missing method.
    CapabilityMissing,
    /// Terminal disappeared.
    TerminalLost,
    /// Lost event.
    EventGap,
    /// Invalid input.
    Invalid,
}

/// Sanitized adapter error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterError {
    /// Stable class.
    pub class: AdapterErrorClass,
    /// Description without terminal content.
    pub message: String,
}

impl AdapterError {
    /// Short error.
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

/// What the adapter could prove about the open turn.
///
/// The observation is typed so the coordinator never maps an exit code to a
/// verdict: `Exited` is evidence that the process ended, not that it
/// succeeded, and `Lost` is an observation gap that closes the turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdapterObservation {
    /// The adapter can still see the turn in this state.
    State(TurnState),
    /// The terminal process ended with this code (known or unknown).
    Exited {
        /// Exit code reported by the core, when it reports one.
        code: Option<i32>,
    },
    /// The adapter lost the terminal or the observation channel.
    Lost,
}

/// Structured action requested by the adapter; policy runs before it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestedAction {
    /// Authenticated session in which the adapter observed the proposal.
    pub session_id: SessionId,
    /// Authenticated turn that produced the proposal; delayed actions keep the
    /// original turn instead of being attributed to whichever turn is current.
    pub turn_id: TurnId,
    /// Exact command.
    pub command: ActionCommand,
    /// Declared risk.
    pub risk: RiskClass,
    /// Sheep's reason.
    pub reason: Option<String>,
}

/// Chat adapter port used by the coordinator.
pub trait ChatAdapter: Send {
    /// Validated manifest.
    fn manifest(&self) -> &Manifest;

    /// Current health; never invents state.
    fn health(&mut self) -> AdapterHealth;

    /// Obtains or creates the session terminal.
    fn ensure_terminal(
        &mut self,
        request: EnsureTerminalRequest,
    ) -> Result<TerminalBinding, AdapterError>;

    /// Writes the delivery and returns a receipt with evidence.
    fn send(&mut self, binding: &TerminalBinding, envelope: &DeliveryEnvelope) -> DeliveryReceipt;

    /// Observes the turn without interpreting the screen. A state is the single
    /// turn vocabulary; an exit code is never mapped to success.
    fn observe(&mut self, binding: &TerminalBinding, nonce: &str) -> AdapterObservation;

    /// Reads the tail for the turn log; not an authoritative transcript.
    fn read_tail(&mut self, binding: &TerminalBinding, lines: u64) -> Result<String, AdapterError>;

    /// Interrupts the current turn.
    fn interrupt(&mut self, binding: &TerminalBinding) -> Result<(), AdapterError>;

    /// Mediated actions accumulated since the last call.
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
