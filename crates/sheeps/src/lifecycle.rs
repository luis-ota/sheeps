//! Máquina de estados do run e ponte com o enum provisório do core.

use sheeps_core::model::RunState;

use crate::{
    error::{AppError, ErrorCode},
    model::RunStatus,
};

pub fn transition(from: RunStatus, to: RunStatus) -> Result<(), AppError> {
    let allowed = match from {
        RunStatus::Queued => matches!(
            to,
            RunStatus::Provisioning
                | RunStatus::Failed
                | RunStatus::Cancelled
                | RunStatus::TimedOut
                | RunStatus::Unknown
        ),
        RunStatus::Provisioning => matches!(
            to,
            RunStatus::Starting
                | RunStatus::Running
                | RunStatus::Failed
                | RunStatus::Cancelled
                | RunStatus::TimedOut
                | RunStatus::Unknown
        ),
        RunStatus::Starting => matches!(
            to,
            RunStatus::Running
                | RunStatus::Failed
                | RunStatus::Cancelled
                | RunStatus::TimedOut
                | RunStatus::Unknown
        ),
        RunStatus::Running => matches!(
            to,
            RunStatus::WaitingApproval
                | RunStatus::WaitingInput
                | RunStatus::NeedsReview
                | RunStatus::Verifying
                | RunStatus::Failed
                | RunStatus::Cancelled
                | RunStatus::TimedOut
                | RunStatus::Unknown
        ),
        RunStatus::WaitingApproval | RunStatus::WaitingInput => matches!(
            to,
            RunStatus::Running
                | RunStatus::NeedsReview
                | RunStatus::Failed
                | RunStatus::Cancelled
                | RunStatus::TimedOut
                | RunStatus::Unknown
        ),
        RunStatus::NeedsReview => matches!(
            to,
            RunStatus::Verifying
                | RunStatus::Running
                | RunStatus::Failed
                | RunStatus::Cancelled
                | RunStatus::TimedOut
                | RunStatus::Unknown
        ),
        RunStatus::Verifying => matches!(
            to,
            RunStatus::Ready
                | RunStatus::Running
                | RunStatus::Failed
                | RunStatus::Cancelled
                | RunStatus::TimedOut
                | RunStatus::Unknown
        ),
        RunStatus::Ready => matches!(to, RunStatus::Accepted),
        RunStatus::Unknown => matches!(
            to,
            RunStatus::Provisioning
                | RunStatus::Starting
                | RunStatus::Running
                | RunStatus::NeedsReview
                | RunStatus::Failed
                | RunStatus::Cancelled
        ),
        RunStatus::Accepted
        | RunStatus::Failed
        | RunStatus::Cancelled
        | RunStatus::TimedOut => false,
    };

    if allowed || from == to {
        Ok(())
    } else {
        Err(AppError::new(
            ErrorCode::Conflict,
            format!("transição inválida de run: {} → {}", from.as_str(), to.as_str()),
        ))
    }
}

/// Tradução conservadora do scaffold atual. `Succeeded` não é aceite: indica
/// somente que o resultado precisa ser revisado/verificado.
pub fn from_core(state: RunState) -> RunStatus {
    match state {
        RunState::Queued => RunStatus::Queued,
        RunState::Provisioning => RunStatus::Provisioning,
        RunState::Starting => RunStatus::Starting,
        RunState::Running => RunStatus::Running,
        RunState::WaitingApproval => RunStatus::WaitingApproval,
        RunState::BlockedHuman => RunStatus::WaitingInput,
        RunState::NeedsReview => RunStatus::NeedsReview,
        RunState::Succeeded => RunStatus::NeedsReview,
        RunState::Failed => RunStatus::Failed,
        RunState::Cancelled => RunStatus::Cancelled,
        RunState::Unknown => RunStatus::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caminho_feliz_chega_a_ready_sem_pular_accept() {
        let mut state = RunStatus::Queued;
        for next in [
            RunStatus::Provisioning,
            RunStatus::Starting,
            RunStatus::Running,
            RunStatus::NeedsReview,
            RunStatus::Verifying,
            RunStatus::Ready,
            RunStatus::Accepted,
        ] {
            transition(state, next).expect("transição válida");
            state = next;
        }
        assert!(state.is_terminal());
    }

    #[test]
    fn running_nao_vira_ready_direto() {
        assert!(transition(RunStatus::Running, RunStatus::Ready).is_err());
        assert!(transition(RunStatus::Verifying, RunStatus::Accepted).is_err());
    }

    #[test]
    fn unknown_e_reconciliavel_mas_nao_terminal() {
        assert!(!RunStatus::Unknown.is_terminal());
        assert!(transition(RunStatus::Unknown, RunStatus::Running).is_ok());
        assert!(transition(RunStatus::Unknown, RunStatus::Ready).is_err());
    }

    #[test]
    fn estado_terminal_nao_muda() {
        assert!(transition(RunStatus::Accepted, RunStatus::Running).is_err());
        assert!(transition(RunStatus::Failed, RunStatus::Queued).is_err());
    }

    #[test]
    fn succeeded_do_core_nao_e_aceito() {
        assert_eq!(from_core(RunState::Succeeded), RunStatus::NeedsReview);
        assert_eq!(from_core(RunState::BlockedHuman), RunStatus::WaitingInput);
    }
}
