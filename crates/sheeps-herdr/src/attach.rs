//! Plano para delegar attach interativo ao `hc attach`.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::PathBuf;

use crate::error::HerdrError;
use crate::model::TerminalRef;

/// Modo de attach.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachMode {
    /// Assume o input e o tamanho do terminal.
    Active,
    /// Somente leitura; não envia input nem redimensiona.
    Observe,
}

/// Comando que a CLI deve executar herdando stdio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachPlan {
    /// Programa, normalmente `hc`.
    pub program: PathBuf,
    /// Argumentos do subprocesso.
    pub args: Vec<OsString>,
    /// Overrides de ambiente; o restante é herdado.
    pub environment: BTreeMap<String, String>,
    /// Sempre verdadeiro: não capturar stdout pelo protocolo JSON.
    pub inherit_stdio: bool,
    /// A CLI precisa verificar TTY antes de executar.
    pub requires_tty: bool,
}

impl AttachPlan {
    /// Monta o plano usando o endereço resolvido pelo Core.
    pub fn build(
        program: impl Into<PathBuf>,
        session: Option<&str>,
        terminal: &TerminalRef,
        machine_alias: Option<&str>,
        mode: AttachMode,
        history_lines: u64,
    ) -> Result<Self, HerdrError> {
        terminal.validate()?;
        if terminal.machine_id.is_some() && machine_alias.is_none() {
            return Err(HerdrError::MachineUnknown(
                terminal.machine_id.clone().unwrap_or_default(),
            ));
        }
        let address = terminal.address(machine_alias);
        let mut args = vec![OsString::from("attach"), OsString::from(address)];
        if mode == AttachMode::Observe {
            args.push(OsString::from("--observe"));
        }
        if history_lines > 0 {
            args.push(OsString::from("--history"));
            args.push(OsString::from(history_lines.to_string()));
        }
        let mut environment = BTreeMap::new();
        if let Some(session) = session {
            environment.insert("HC_SESSION".into(), session.into());
        }
        Ok(Self {
            program: program.into(),
            args,
            environment,
            inherit_stdio: true,
            requires_tty: true,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attach_ativo_usa_endereco_e_sessao() {
        let terminal = TerminalRef::remote("core", "machine-id", "t7");
        let plan = AttachPlan::build(
            "hc",
            Some("run-session"),
            &terminal,
            Some("vps"),
            AttachMode::Active,
            0,
        )
        .unwrap();
        assert_eq!(plan.args[0], OsString::from("attach"));
        assert_eq!(plan.args[1], OsString::from("vps/t7"));
        assert_eq!(plan.environment["HC_SESSION"], "run-session");
        assert!(plan.inherit_stdio);
        assert!(plan.requires_tty);
    }

    #[test]
    fn observe_adiciona_flags_sem_adivinhar_alias() {
        let terminal = TerminalRef::local("core", "t7");
        let plan = AttachPlan::build("hc", None, &terminal, None, AttachMode::Observe, 50).unwrap();
        assert_eq!(
            plan.args,
            vec![
                OsString::from("attach"),
                OsString::from("t7"),
                OsString::from("--observe"),
                OsString::from("--history"),
                OsString::from("50"),
            ]
        );
        assert!(matches!(
            AttachPlan::build(
                "hc",
                None,
                &TerminalRef::remote("core", "machine-id", "t7"),
                None,
                AttachMode::Observe,
                0,
            ),
            Err(HerdrError::MachineUnknown(_))
        ));
    }
}
