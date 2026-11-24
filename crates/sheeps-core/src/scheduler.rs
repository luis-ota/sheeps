//! Scheduler placeholder — cron, fila durável e rotinas sem sobreposição
//! chegam junto com o store (docs/architecture/target.md §7).

/// Limites de concorrência do coordenador.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SchedulerLimits {
    /// Máximo de bots concorrentes (default do doc de fundação: 8).
    pub max_concurrent_bots: usize,
}

impl Default for SchedulerLimits {
    fn default() -> Self {
        Self {
            max_concurrent_bots: 8,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limite_default_e_oito_bots() {
        assert_eq!(SchedulerLimits::default().max_concurrent_bots, 8);
    }
}
