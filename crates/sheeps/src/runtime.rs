//! Port de runtime e adaptador da porta síncrona atual do `sheeps-herdr`.

use std::collections::VecDeque;
use std::sync::Mutex;

use sheeps_herdr::{
    HerdrPort, TerminalRef, TerminalStatus,
    capabilities::{HerdrCapabilities, PROTOCOL_GENERATION},
};

use crate::{
    error::{AppError, ErrorCode},
    model::{ApprovalDraft, Run, TerminalBinding},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuntimeRequest {
    Spawn {
        argv: Vec<String>,
        bot_id: String,
        run_id: String,
        machine_id: String,
    },
    Send {
        terminal: TerminalBinding,
        input: String,
        idempotency_key: String,
    },
    SendContext {
        terminal: TerminalBinding,
        input: String,
    },
    Stop {
        terminal: TerminalBinding,
    },
    Verify {
        run: Box<Run>,
    },
    ExecuteApprovedAction {
        terminal: TerminalBinding,
        action: String,
        arguments: Vec<String>,
        idempotency_key: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuntimeOutcome {
    Completed {
        receipt: serde_json::Value,
    },
    Retryable {
        message: String,
    },
    Ambiguous {
        message: String,
    },
    Failed {
        message: String,
    },
}

impl RuntimeOutcome {
    pub fn retryable(&self) -> bool {
        matches!(self, Self::Retryable { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observation {
    pub runtime_status: String,
    pub exit_code: Option<i32>,
    pub blocked: Option<ApprovalDraft>,
    pub verified: bool,
    pub lost: bool,
    pub evidence: Option<String>,
}

pub trait RuntimePort: Send + Sync {
    fn capabilities(&self) -> Result<HerdrCapabilities, AppError>;
    fn execute(&self, request: RuntimeRequest) -> RuntimeOutcome;
    fn observe(&self, run: &Run) -> Result<Observation, AppError>;
    fn read(&self, terminal: &TerminalBinding) -> Result<String, AppError>;
}

/// Adaptador mínimo. Ele não inventa labels, máquinas ou idempotência que a
/// porta atual não suporta; esses pontos estão explicitamente pendentes.
pub struct HerdrRuntimeAdapter<P>
where
    P: HerdrPort + Send + Sync,
{
    inner: P,
    capabilities: HerdrCapabilities,
}

impl<P> HerdrRuntimeAdapter<P>
where
    P: HerdrPort + Send + Sync,
{
    pub fn new(inner: P, capabilities: HerdrCapabilities) -> Self {
        Self { inner, capabilities }
    }

    fn terminal_ref(binding: &TerminalBinding) -> TerminalRef {
        TerminalRef {
            id: binding.terminal_id.clone(),
        }
    }
}

impl<P> RuntimePort for HerdrRuntimeAdapter<P>
where
    P: HerdrPort + Send + Sync,
{
    fn capabilities(&self) -> Result<HerdrCapabilities, AppError> {
        validate_capabilities(&self.capabilities)?;
        Ok(self.capabilities.clone())
    }

    fn execute(&self, request: RuntimeRequest) -> RuntimeOutcome {
        match request {
            RuntimeRequest::Spawn {
                argv,
                machine_id,
                run_id,
                ..
            } => {
                if machine_id != "local" {
                    return RuntimeOutcome::Failed {
                        message: "adaptador de máquina SSH ainda não está conectado".to_owned(),
                    };
                }
                match self.inner.spawn(&argv) {
                    Ok(terminal) => RuntimeOutcome::Completed {
                        receipt: serde_json::json!({
                            "core_id": "local",
                            "machine_id": "local",
                            "terminal_id": terminal.id,
                            "run_id": run_id,
                        }),
                    },
                    // A porta atual não expõe o tipo de erro publicamente.
                    // Spawn não teve efeito confirmado; retry é seguro.
                    Err(error) => RuntimeOutcome::Retryable {
                        message: format!("spawn não confirmado: {error}"),
                    },
                }
            }
            RuntimeRequest::Send {
                terminal,
                input,
                ..
            }
            | RuntimeRequest::SendContext { terminal, input } => {
                match self.inner.send(&Self::terminal_ref(&terminal), &input) {
                    Ok(()) => RuntimeOutcome::Completed {
                        receipt: serde_json::json!({"terminal_id": terminal.terminal_id}),
                    },
                    // A porta atual não distingue "antes do envio" de
                    // "timeout depois do envio". Repetir seria inseguro.
                    Err(_) => RuntimeOutcome::Ambiguous {
                        message: "envio não confirmado; inspecione o terminal".to_owned(),
                    },
                }
            }
            RuntimeRequest::Stop { terminal } => {
                match self.inner.stop(&Self::terminal_ref(&terminal)) {
                    Ok(()) => RuntimeOutcome::Completed {
                        receipt: serde_json::json!({"terminal_id": terminal.terminal_id}),
                    },
                    // Stop é idempotente e não autoriza retry cego de outra
                    // ação; tentar novamente é seguro.
                    Err(error) => RuntimeOutcome::Retryable {
                        message: format!("stop não confirmado: {error}"),
                    },
                }
            }
            RuntimeRequest::Verify { .. } => RuntimeOutcome::Completed {
                receipt: serde_json::json!({"verified": false}),
            },
            RuntimeRequest::ExecuteApprovedAction { .. } => RuntimeOutcome::Failed {
                message: "dispatcher de ações externas ainda não está conectado".to_owned(),
            },
        }
    }

    fn observe(&self, run: &Run) -> Result<Observation, AppError> {
        let Some(terminal) = &run.terminal else {
            return Ok(Observation {
                runtime_status: "unknown".to_owned(),
                exit_code: None,
                blocked: None,
                verified: false,
                lost: false,
                evidence: Some("run não possui terminal binding".to_owned()),
            });
        };
        match self.inner.wait(&Self::terminal_ref(terminal)) {
            Ok(TerminalStatus::Working) => Ok(Observation {
                runtime_status: "working".to_owned(),
                exit_code: None,
                blocked: None,
                verified: false,
                lost: false,
                evidence: None,
            }),
            Ok(TerminalStatus::Idle) => Ok(Observation {
                runtime_status: "idle".to_owned(),
                exit_code: None,
                blocked: None,
                verified: false,
                lost: false,
                evidence: None,
            }),
            Ok(TerminalStatus::Done) => Ok(Observation {
                runtime_status: "done".to_owned(),
                exit_code: None,
                blocked: None,
                verified: false,
                lost: false,
                evidence: Some("turno concluído; verificação ainda necessária".to_owned()),
            }),
            Ok(TerminalStatus::Blocked) => Ok(Observation {
                runtime_status: "blocked".to_owned(),
                exit_code: None,
                blocked: None,
                verified: false,
                lost: false,
                evidence: Some("bloqueio não classificado".to_owned()),
            }),
            Ok(TerminalStatus::Error) => Ok(Observation {
                runtime_status: "error".to_owned(),
                exit_code: None,
                blocked: None,
                verified: false,
                lost: false,
                evidence: Some("erro semântico reportado pelo runtime".to_owned()),
            }),
            Ok(TerminalStatus::Unknown) | Err(_) => Ok(Observation {
                runtime_status: "unknown".to_owned(),
                exit_code: None,
                blocked: None,
                verified: false,
                lost: false,
                evidence: Some("status indisponível; sem inferência de sucesso".to_owned()),
            }),
        }
    }

    fn read(&self, terminal: &TerminalBinding) -> Result<String, AppError> {
        self.inner
            .read(&Self::terminal_ref(terminal))
            .map_err(|_| {
                AppError::new(
                    crate::error::ErrorCode::DependencyUnavailable,
                    "saída do terminal indisponível",
                )
            })
    }
}

pub fn validate_capabilities(capabilities: &HerdrCapabilities) -> Result<(), AppError> {
    if capabilities.protocol_generation != PROTOCOL_GENERATION {
        return Err(AppError::new(
            ErrorCode::ProtocolIncompatible,
            format!(
                "geração de protocolo {} não é suportada (esperada {})",
                capabilities.protocol_generation, PROTOCOL_GENERATION
            ),
        ));
    }
    if version_at_least(&capabilities.core_version, "0.1.22").is_none() {
        return Err(AppError::new(
            ErrorCode::ProtocolIncompatible,
            "versão do herdr-core não pode ser validada",
        ));
    }
    Ok(())
}

fn version_at_least(actual: &str, minimum: &str) -> Option<bool> {
    let parse = |value: &str| {
        let mut parts = value.split('.');
        let major = parts.next()?.parse::<u64>().ok()?;
        let minor = parts.next()?.parse::<u64>().ok()?;
        let patch = parts
            .next()?
            .split(['-', '+'])
            .next()?
            .parse::<u64>()
            .ok()?;
        Some((major, minor, patch))
    };
    Some(parse(actual)? >= parse(minimum)?)
}

/// Runtime determinístico para testes do actor/outbox.
#[derive(Debug, Default)]
pub struct FakeRuntime {
    inner: Mutex<FakeRuntimeState>,
}

#[derive(Debug, Default)]
struct FakeRuntimeState {
    outcomes: VecDeque<RuntimeOutcome>,
    observations: VecDeque<Observation>,
    spawned: usize,
    sent: Vec<String>,
    stopped: Vec<String>,
    verified: Vec<String>,
}

impl FakeRuntime {
    pub fn push_outcome(&self, outcome: RuntimeOutcome) {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .outcomes
            .push_back(outcome);
    }

    pub fn push_observation(&self, observation: Observation) {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .observations
            .push_back(observation);
    }

    pub fn counts(&self) -> (usize, usize, usize) {
        let guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        (guard.spawned, guard.sent.len(), guard.stopped.len())
    }
}

impl RuntimePort for FakeRuntime {
    fn capabilities(&self) -> Result<HerdrCapabilities, AppError> {
        Ok(HerdrCapabilities::default())
    }

    fn execute(&self, request: RuntimeRequest) -> RuntimeOutcome {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match request {
            RuntimeRequest::Spawn { run_id, .. } => {
                guard.spawned += 1;
                RuntimeOutcome::Completed {
                    receipt: serde_json::json!({
                        "core_id": "fake-core",
                        "machine_id": "local",
                        "terminal_id": format!("term-{run_id}"),
                    }),
                }
            }
            RuntimeRequest::Send { input, .. } | RuntimeRequest::SendContext { input, .. } => {
                guard.sent.push(input);
                RuntimeOutcome::Completed {
                    receipt: serde_json::json!({"sent": true}),
                }
            }
            RuntimeRequest::Stop { terminal } => {
                guard.stopped.push(terminal.terminal_id);
                RuntimeOutcome::Completed {
                    receipt: serde_json::json!({"stopped": true}),
                }
            }
            RuntimeRequest::Verify { run } => {
                guard.verified.push(run.id.clone());
                RuntimeOutcome::Completed {
                    receipt: serde_json::json!({"verified": true}),
                }
            }
            RuntimeRequest::ExecuteApprovedAction { .. } => RuntimeOutcome::Completed {
                receipt: serde_json::json!({"executed": true}),
            },
        }
        .tap_scripted(&mut guard.outcomes)
    }

    fn observe(&self, _run: &Run) -> Result<Observation, AppError> {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Ok(guard.observations.pop_front().unwrap_or(Observation {
            runtime_status: "working".to_owned(),
            exit_code: None,
            blocked: None,
            verified: false,
            lost: false,
            evidence: None,
        }))
    }

    fn read(&self, terminal: &TerminalBinding) -> Result<String, AppError> {
        Ok(format!("log do terminal {}", terminal.terminal_id))
    }
}

trait TapScripted {
    fn tap_scripted(self, outcomes: &mut VecDeque<RuntimeOutcome>) -> Self;
}

impl TapScripted for RuntimeOutcome {
    fn tap_scripted(self, outcomes: &mut VecDeque<RuntimeOutcome>) -> Self {
        outcomes.pop_front().unwrap_or(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capacidades_incompativeis_bloqueiam_execucao() {
        let caps = HerdrCapabilities {
            core_version: "0.1.22".to_owned(),
            protocol_generation: 2,
        };
        assert_eq!(
            validate_capabilities(&caps).unwrap_err().code,
            ErrorCode::ProtocolIncompatible
        );
    }

    #[test]
    fn comparacao_de_versao_ignora_pre_release() {
        assert_eq!(version_at_least("0.1.22", "0.1.22"), Some(true));
        assert_eq!(version_at_least("0.1.21", "0.1.22"), Some(false));
        assert_eq!(version_at_least("0.2.0-rc.1", "0.1.22"), Some(true));
        assert_eq!(version_at_least("invalid", "0.1.22"), None);
    }

    #[test]
    fn fake_runtime_pode_forcar_ambiguidade() {
        let runtime = FakeRuntime::default();
        runtime.push_outcome(RuntimeOutcome::Ambiguous {
            message: "timeout".to_owned(),
        });
        let outcome = runtime.execute(RuntimeRequest::Spawn {
            argv: vec!["opencode".to_owned()],
            bot_id: "b".to_owned(),
            run_id: "r".to_owned(),
            machine_id: "local".to_owned(),
        });
        assert!(matches!(outcome, RuntimeOutcome::Ambiguous { .. }));
    }
}
