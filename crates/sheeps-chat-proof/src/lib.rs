//! Trusted boundary between rendered gate pixels and decision evidence.
//!
//! `CommandEvidence` cannot be constructed by callers. It is created only by
//! [`draw_gate`], after the complete command has been rendered and fit-checked.

mod gate;

pub use gate::{CommandEvidence, GateView, gate_height};
pub use sheeps_core::chat::{ActionCommand, ActionKind, ChatApprovalId};

#[cfg(feature = "render")]
pub use gate::draw_gate;
