//! Árvore Clap. O parser não contém regra de negócio.

use std::time::Duration;

use clap::{Args, Parser, Subcommand, ValueEnum};
use clap_complete::Shell;

use crate::error::AppError;
use crate::model::FenceProfile as FenceProfileModel;

/// Um plano de controle terminal-first para rebanhos de agentes.
#[derive(Debug, Parser)]
#[command(name = "sheep", version, about, long_about = None)]
pub struct Cli {
    #[command(flatten)]
    pub global: GlobalArgs,

    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Debug, Clone, Args)]
pub struct GlobalArgs {
    /// Força JSON válido em stdout.
    #[arg(long, conflicts_with = "plain")]
    pub json: bool,

    /// Saída humana sem ANSI; respeita NO_COLOR.
    #[arg(long)]
    pub plain: bool,

    /// Seleciona o rebanho.
    #[arg(long, global = true)]
    pub herd: Option<String>,

    /// Arquivo de configuração explícito.
    #[arg(long, global = true)]
    pub config: Option<String>,

    /// Aumenta diagnóstico em stderr.
    #[arg(short, long, global = true, action = clap::ArgAction::Count)]
    pub verbose: u8,

    /// Suprime saída não essencial.
    #[arg(short, long, global = true, conflicts_with = "verbose")]
    pub quiet: bool,

    /// Confirma ação destrutiva em automação.
    #[arg(long, global = true)]
    pub yes: bool,

    /// Chave de idempotência explícita para retry seguro da mutação.
    #[arg(long, global = true)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Bootstrap: lock, diretórios e estado.
    Init,
    /// Diagnóstico read-only.
    Doctor,
    /// Inicia `serve` se necessário e espera readiness.
    Up {
        #[arg(long)]
        foreground: bool,
    },
    /// Serviço single-writer deste rebanho.
    Serve {
        #[arg(long, default_value_t = true)]
        foreground: bool,
    },
    /// Registra uma máquina SSH.
    Machine {
        #[command(subcommand)]
        action: MachineAction,
    },
    /// Registra um pasto.
    Pasture {
        #[command(subcommand)]
        action: PastureAction,
    },
    /// Visão compacta do rebanho.
    Ls(LsArgs),
    /// Cria uma ovelha e o primeiro run.
    New(NewArgs),
    /// Envia tarefa a uma ovelha.
    Send(SendArgs),
    /// Mostra detalhe completo.
    Show(ShowArgs),
    /// Resultado e artefatos.
    Result(ResultArgs),
    /// Aceita um resultado pronto.
    Accept(AcceptArgs),
    /// Arquiva uma ovelha preservando histórico.
    Archive(ArchiveArgs),
    /// Logs vivos do run.
    Logs(LogsArgs),
    /// Anexa ao terminal real via `hc attach`.
    Attach(AttachArgs),
    /// Aguarda um estado do run.
    Wait(WaitArgs),
    /// Cancela trabalho em andamento.
    Stop(StopArgs),
    /// Observa o rebanho continuamente.
    Watch(WatchArgs),
    /// Eventos do coordenador.
    Events(EventsArgs),
    /// Delega para outro template com escopo restrito.
    Handoff(HandoffArgs),
    /// Fila de portões humanos.
    Approvals(ApprovalsArgs),
    /// Aprova um portão exato.
    Approve(ApproveArgs),
    /// Nega um portão com motivo.
    Deny(DenyArgs),
    /// Cerca de política.
    Fence {
        #[command(subcommand)]
        action: FenceAction,
    },
    /// Grants de conectores.
    Grants {
        #[command(subcommand)]
        action: GrantsAction,
    },
    /// Catálogo de templates.
    Template {
        #[command(subcommand)]
        action: TemplateAction,
    },
    /// Rotinas recorrentes.
    Routine {
        #[command(subcommand)]
        action: RoutineAction,
    },
    /// Notificação do pastor.
    Bell {
        #[command(subcommand)]
        action: BellAction,
    },
    /// Configuração estrita.
    Config {
        #[command(subcommand)]
        action: ConfigAction,
    },
    /// Gera completion para um shell.
    Completion {
        #[arg(value_enum)]
        shell: Shell,
    },
    /// TUI sobre o mesmo client do coordenador.
    Tui,
    /// Esqueleto de atualização, sem runtime no MVP.
    Update {
        #[command(subcommand)]
        action: UpdateAction,
    },
}

#[derive(Debug, Subcommand)]
pub enum MachineAction {
    Add {
        name: String,
        host: String,
        #[arg(long)]
        user: Option<String>,
        #[arg(long, default_value_t = 22)]
        port: u16,
        #[arg(long)]
        identity_file: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
pub enum PastureAction {
    Add {
        path: String,
        #[arg(long)]
        name: Option<String>,
    },
}

#[derive(Debug, Args)]
pub struct LsArgs {
    #[arg(long, value_enum)]
    pub state: Option<RunStateArg>,
    #[arg(long)]
    pub machine: Option<String>,
}

impl Default for LsArgs {
    fn default() -> Self {
        Self {
            state: None,
            machine: None,
        }
    }
}

#[derive(Debug, Args)]
pub struct NewArgs {
    pub name: String,
    #[arg(long)]
    pub from: String,
    #[arg(long)]
    pub in_path: String,
    #[arg(long)]
    pub on: Option<String>,
    #[arg(long)]
    pub task: Option<String>,
    #[arg(long, value_enum)]
    pub fence: Option<FenceProfileArg>,
}

#[derive(Debug, Args)]
pub struct SendArgs {
    pub sheep: String,
    #[arg(conflicts_with = "file")]
    pub task: Option<String>,
    #[arg(long, conflicts_with = "task")]
    pub file: Option<String>,
    #[arg(long)]
    pub wait: bool,
}

#[derive(Debug, Args)]
pub struct ShowArgs {
    pub sheep: String,
    #[arg(long)]
    pub run: Option<String>,
}

#[derive(Debug, Args)]
pub struct ResultArgs {
    pub sheep: String,
    #[arg(long)]
    pub run: Option<String>,
    #[arg(long)]
    pub artifact: Option<String>,
}

#[derive(Debug, Args)]
pub struct AcceptArgs {
    pub run: String,
    #[arg(long)]
    pub note: Option<String>,
}

#[derive(Debug, Args)]
pub struct ArchiveArgs {
    pub sheep: String,
}

#[derive(Debug, Args)]
pub struct LogsArgs {
    pub sheep: String,
    #[arg(long)]
    pub run: Option<String>,
    #[arg(long)]
    pub follow: bool,
    #[arg(long, value_parser = positive_duration)]
    pub since: Option<Duration>,
}

#[derive(Debug, Args)]
pub struct AttachArgs {
    pub sheep: String,
    #[arg(long)]
    pub run: Option<String>,
    #[arg(long)]
    pub observe: bool,
}

#[derive(Debug, Args)]
pub struct WaitArgs {
    pub sheep: String,
    #[arg(long, value_enum)]
    pub state: RunStateArg,
    #[arg(long)]
    pub run: Option<String>,
    #[arg(long, value_parser = positive_duration, default_value = "30s")]
    pub timeout: Duration,
}

#[derive(Debug, Args)]
pub struct StopArgs {
    pub sheep: String,
    #[arg(long)]
    pub run: Option<String>,
}

#[derive(Debug, Args)]
pub struct WatchArgs {
    #[arg(long, value_parser = positive_duration, default_value = "2s")]
    pub interval: Duration,
}

#[derive(Debug, Args)]
pub struct EventsArgs {
    #[arg(long)]
    pub follow: bool,
    #[arg(long, value_parser = positive_duration)]
    pub since: Option<Duration>,
}

#[derive(Debug, Args)]
pub struct HandoffArgs {
    pub sheep: String,
    #[arg(long)]
    pub to: String,
    #[arg(long)]
    pub with: String,
    #[arg(long)]
    pub task: Option<String>,
}

#[derive(Debug, Args)]
pub struct ApprovalsArgs {
    #[arg(long)]
    pub all: bool,
    #[arg(long)]
    pub expired: bool,
}

#[derive(Debug, Args)]
pub struct ApproveArgs {
    pub gate_id: String,
    #[arg(long)]
    pub once: bool,
    #[arg(long)]
    pub run: bool,
}

#[derive(Debug, Args)]
pub struct DenyArgs {
    pub gate_id: String,
    #[arg(long, value_parser = nonempty)]
    pub reason: String,
}

#[derive(Debug, Subcommand)]
pub enum FenceAction {
    Show { sheep: String },
    Set { sheep: String, #[arg(long, value_enum)] profile: FenceProfileArg },
}

#[derive(Debug, Subcommand)]
pub enum GrantsAction {
    List {
        #[arg(long)]
        sheep: Option<String>,
    },
    Revoke {
        id: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum TemplateAction {
    Ls,
    Show { name: String },
    Add { source: String, #[arg(long)] version: Option<String> },
}

#[derive(Debug, Subcommand)]
pub enum RoutineAction {
    Add {
        name: String,
        #[arg(long)]
        from: String,
        #[arg(long)]
        cron: String,
        #[arg(long, default_value = "UTC")]
        timezone: String,
        #[arg(long)]
        task: Option<String>,
        #[arg(long)]
        pasture: Option<String>,
        #[arg(long)]
        machine: Option<String>,
    },
    Ls,
    Runs {
        routine: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum BellAction {
    On,
    Off,
    Status,
}

#[derive(Debug, Subcommand)]
pub enum ConfigAction {
    Validate,
    Show {
        #[arg(long)]
        origin: bool,
    },
    Schema,
}

#[derive(Debug, Subcommand)]
pub enum UpdateAction {
    Check,
    Apply,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
#[value(rename_all = "snake_case")]
pub enum RunStateArg {
    Queued,
    Provisioning,
    Starting,
    Running,
    WaitingGate,
    WaitingInput,
    NeedsReview,
    Verifying,
    Ready,
    Accepted,
    Failed,
    Cancelled,
    TimedOut,
    Unknown,
}

impl From<RunStateArg> for crate::model::RunStatus {
    fn from(value: RunStateArg) -> Self {
        match value {
            RunStateArg::Queued => Self::Queued,
            RunStateArg::Provisioning => Self::Provisioning,
            RunStateArg::Starting => Self::Starting,
            RunStateArg::Running => Self::Running,
            RunStateArg::WaitingGate => Self::WaitingApproval,
            RunStateArg::WaitingInput => Self::WaitingInput,
            RunStateArg::NeedsReview => Self::NeedsReview,
            RunStateArg::Verifying => Self::Verifying,
            RunStateArg::Ready => Self::Ready,
            RunStateArg::Accepted => Self::Accepted,
            RunStateArg::Failed => Self::Failed,
            RunStateArg::Cancelled => Self::Cancelled,
            RunStateArg::TimedOut => Self::TimedOut,
            RunStateArg::Unknown => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
#[value(rename_all = "snake_case")]
pub enum FenceProfileArg {
    Read,
    Write,
    Act,
}

impl From<FenceProfileArg> for FenceProfileModel {
    fn from(value: FenceProfileArg) -> Self {
        match value {
            FenceProfileArg::Read => Self::Read,
            FenceProfileArg::Write => Self::Write,
            FenceProfileArg::Act => Self::Act,
        }
    }
}

pub fn positive_duration(value: &str) -> Result<Duration, String> {
    humantime::parse_duration(value)
        .map_err(|error| error.to_string())
        .and_then(|duration| {
            if duration.is_zero() {
                Err("valor deve ser maior que zero".to_owned())
            } else {
                Ok(duration)
            }
        })
}

pub fn nonempty(value: &str) -> Result<String, String> {
    if value.trim().is_empty() {
        Err("valor não pode ser vazio".to_owned())
    } else {
        Ok(value.to_owned())
    }
}

pub fn validate_approval_choice(args: &ApproveArgs) -> Result<(), AppError> {
    if args.once == args.run {
        Err(AppError::usage(
            "use exatamente um de --once ou --run",
        ))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
        Cli::try_parse_from(args)
    }

    #[test]
    fn arvore_completa_faz_parse() {
        Cli::command().debug_assert();
        assert!(parse(&["sheep"]).is_ok());
        assert!(parse(&["sheep", "doctor", "--json"]).is_ok());
        assert!(parse(&["sheep", "--json", "ls", "--state", "running"]).is_ok());
        assert!(parse(&["sheep", "ls", "--json"]).is_ok());
        assert!(parse(&["sheep", "new", "fix", "--from", "fixer", "--in", "."]).is_ok());
        assert!(parse(&["sheep", "send", "fix", "--file", "-"]).is_ok());
        assert!(parse(&["sheep", "approve", "g", "--once"]).is_ok());
        assert!(parse(&["sheep", "completion", "zsh"]).is_ok());
    }

    #[test]
    fn json_e_plain_sao_mutuamente_exclusivos() {
        assert!(parse(&["sheep", "--json", "--plain", "ls"]).is_err());
    }

    #[test]
    fn approve_exige_um_escopo() {
        let parsed = parse(&["sheep", "approve", "gate"]).unwrap();
        let Command::Approve(args) = parsed.command.unwrap() else {
            panic!("comando errado");
        };
        assert!(validate_approval_choice(&args).is_err());
        let parsed = parse(&["sheep", "approve", "gate", "--once", "--run"]).unwrap();
        let Command::Approve(args) = parsed.command.unwrap() else {
            panic!("comando errado");
        };
        assert!(validate_approval_choice(&args).is_err());
    }

    #[test]
    fn durations_positivas_usam_humantime() {
        assert_eq!(positive_duration("10s").unwrap(), Duration::from_secs(10));
        assert!(positive_duration("0s").is_err());
        assert!(positive_duration("x").is_err());
    }

    #[test]
    fn motivo_de_deny_nao_pode_ser_vazio() {
        assert!(parse(&["sheep", "deny", "gate", "--reason", "  "]).is_err());
    }
}
