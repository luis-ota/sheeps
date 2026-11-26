//! Trusted boundary between rendered gate pixels and decision evidence.
//!
//! `CommandEvidence` cannot be constructed by callers. It is created only by
//! consuming a [`RenderCapability`], which the trusted render boundary produces
//! after the complete command was drawn and fit-checked. The evidence types
//! have no UI dependency; rendering lives in its own feature-gated module.

mod gate;
#[cfg(feature = "render")]
mod render;

pub use gate::{CommandEvidence, GateView, RenderCapability, gate_command_lines, gate_height};
#[cfg(feature = "render")]
pub use render::draw_gate;
pub use sheeps_core::chat::{ActionCommand, ActionKind, ChatApprovalId};
