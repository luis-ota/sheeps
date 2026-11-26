//! Fence policy in fixed order. The order is the contract, not a detail.
//!
//! Executable identity, command semantics, filesystem fencing and evaluation
//! live in separate modules so each fail-closed boundary can be audited alone.

mod evaluation;
mod fence;
mod semantics;

pub use evaluation::{
    AdapterSupport, AllowReason, CommandRule, Evaluation, FencePolicy, PolicyOutcome, evaluate,
};
pub use fence::{Fence, FenceVerdict};
pub use semantics::{ResolvedProgram, TrustedExecutables, derive_action_kind, derive_risk};
