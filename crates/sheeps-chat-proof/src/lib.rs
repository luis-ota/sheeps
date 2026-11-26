//! Trusted boundary between the in-process TUI render and decision evidence.
//!
//! `CommandEvidence` cannot be constructed by callers. The real boundary is the
//! `sheeps` binary's TUI: its `draw` path renders the gate and, only when the
//! full command fits, produces a `RenderCapability` carrying the nonce of the
//! gate the coordinator issued. Consuming that capability is the sole path to
//! evidence. This is an in-process boundary, not a security isolation between
//! code in the same process — see `docs/architecture/gate-evidence.md`.
//! The evidence types have no UI dependency; rendering lives in its own
//! feature-gated module, which is reachable only through `render_gate`.

mod gate;
mod policy;
#[cfg(feature = "render")]
mod render;

pub use gate::{CommandEvidence, GateView, RenderCapability, gate_command_lines, gate_height};
pub use policy::{PolicyEvidence, PolicyRenderCapability, PolicyReview, policy_review_lines};
#[cfg(feature = "render")]
pub use render::{render_gate, render_policy_review};
pub use sheeps_core::chat::{ActionCommand, ActionKind, ChatApprovalId};
