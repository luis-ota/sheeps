//! sheeps-herdr: adaptador do `herdr-core` (`hc`).
//!
//! Scaffold: a porta de domínio e os tipos existem, mas **não** há JSON-RPC,
//! chamadas ao CLI `hc`, subscrição de eventos ou reconciliação real.
//! A porta esconde JSON-RPC, sockets, nomes de máquinas e diferenças de
//! versão (docs/engineering/foundation.md §4).

pub mod capabilities;
pub mod error;

use error::HerdrError;

/// Referência a um terminal vivo no core. O id **sempre** vem do core;
/// nunca é inferido por nome ou label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalRef {
    pub id: String,
}

/// Status semântico reportado pelo programa via OSC 7501 — o core não
/// adivinha estado lendo a tela (docs/engineering/foundation.md §2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TerminalStatus {
    #[default]
    Unknown,
    Idle,
    Working,
    Blocked,
    Done,
    Error,
}

/// Porta de domínio sobre o herdr-core: `spawn`, `send`, `read`, `wait`,
/// `stop` (a subscrição de eventos entra quando o runtime existir).
pub trait HerdrPort {
    /// Cria um terminal no core com `argv` estruturado (nunca `sh -c`).
    fn spawn(&self, argv: &[String]) -> Result<TerminalRef, HerdrError>;

    /// Envia input ao terminal.
    fn send(&self, terminal: &TerminalRef, input: &str) -> Result<(), HerdrError>;

    /// Lê a saída acumulada do terminal.
    fn read(&self, terminal: &TerminalRef) -> Result<String, HerdrError>;

    /// Consulta o status semântico do terminal.
    fn wait(&self, terminal: &TerminalRef) -> Result<TerminalStatus, HerdrError>;

    /// Interrompe o terminal com kill escalonado.
    fn stop(&self, terminal: &TerminalRef) -> Result<(), HerdrError>;
}

/// Implementação nula usada no scaffold — toda operação falha de forma
/// explícita, sem tocar no `hc`.
#[derive(Debug, Default, Clone, Copy)]
pub struct StubHerdr;

impl HerdrPort for StubHerdr {
    fn spawn(&self, _argv: &[String]) -> Result<TerminalRef, HerdrError> {
        Err(HerdrError::Unavailable(
            "spawn exige o runtime do herdr-core (fase seguinte)",
        ))
    }

    fn send(&self, _terminal: &TerminalRef, _input: &str) -> Result<(), HerdrError> {
        Err(HerdrError::Unavailable(
            "send exige o runtime do herdr-core (fase seguinte)",
        ))
    }

    fn read(&self, _terminal: &TerminalRef) -> Result<String, HerdrError> {
        Err(HerdrError::Unavailable(
            "read exige o runtime do herdr-core (fase seguinte)",
        ))
    }

    fn wait(&self, _terminal: &TerminalRef) -> Result<TerminalStatus, HerdrError> {
        Err(HerdrError::Unavailable(
            "wait exige o runtime do herdr-core (fase seguinte)",
        ))
    }

    fn stop(&self, _terminal: &TerminalRef) -> Result<(), HerdrError> {
        Err(HerdrError::Unavailable(
            "stop exige o runtime do herdr-core (fase seguinte)",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stub_falha_explicitamente_no_spawn() {
        let herdr = StubHerdr;
        let err = herdr
            .spawn(&["hc".to_owned()])
            .expect_err("stub nunca conecta");
        assert!(matches!(err, HerdrError::Unavailable(_)));
    }

    #[test]
    fn status_default_e_unknown() {
        assert_eq!(TerminalStatus::default(), TerminalStatus::Unknown);
    }
}
