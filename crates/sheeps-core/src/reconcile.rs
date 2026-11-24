//! Reconciliação desejado ↔ observado (placeholder puro, sem Herdr).
//!
//! Regras da fase de runtime (docs/engineering/foundation.md §6): assinar
//! eventos antes de ler snapshot, reconhecer `core_id`, reconstruir estado
//! em `missed` e nunca repetir ação após timeout sem inspecionar o terminal.

use crate::model::RunState;

/// Placeholder do Reconciler do coordenador.
#[derive(Debug, Default, Clone, Copy)]
pub struct Reconciler;

impl Reconciler {
    /// Indica divergência entre o estado desejado e o observado.
    ///
    /// A reconstrução real (eventos, snapshot autoritativo, `missed`)
    /// chega na fase de runtime; aqui é só comparação pura.
    pub fn diverged(&self, desired: RunState, observed: RunState) -> bool {
        tracing::debug!(?desired, ?observed, "reconciliação placeholder");
        desired != observed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estados_iguais_nao_divergem() {
        assert!(!Reconciler.diverged(RunState::Queued, RunState::Queued));
    }

    #[test]
    fn estados_diferentes_divergem() {
        assert!(Reconciler.diverged(RunState::Queued, RunState::Running));
    }
}
