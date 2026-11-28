//! Desired ↔ observed reconciliation (pure placeholder, no Herdr).
//!
//! Rules of the runtime phase (docs/engineering/foundation.md §6): sign
//! events before reading the snapshot, recognizing `core_id`, rebuilding state
//! into `missed` and never repeat an action after a timeout without inspecting the terminal.

use crate::model::RunState;

/// Placeholder of the coordinator's Reconciler.
#[derive(Debug, Default, Clone, Copy)]
pub struct Reconciler;

impl Reconciler {
    /// Indicates divergence between the desired and observed state.
    ///
    /// Real reconstruction (events, authoritative snapshot, `missed`)
    /// arrives in the runtime phase; here it is a pure comparison.
    pub fn diverged(&self, desired: RunState, observed: RunState) -> bool {
        tracing::debug!(?desired, ?observed, "placeholder reconciliation");
        desired != observed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equal_states_do_not_diverge() {
        assert!(!Reconciler.diverged(RunState::Queued, RunState::Queued));
    }

    #[test]
    fn estados_diferentes_divergem() {
        assert!(Reconciler.diverged(RunState::Queued, RunState::Running));
    }
}
