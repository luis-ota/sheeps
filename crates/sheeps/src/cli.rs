//! Definição da CLI (clap). Subcomandos placeholder — os comandos reais
//! (`init`, `spawn`, `run`, `list`, ...) chegam nas fases seguintes,
//! conforme docs/engineering/foundation.md §5.

use clap::{Parser, Subcommand};

/// Um plano de controle, no terminal, para times de agentes autônomos.
#[derive(Debug, Parser)]
#[command(name = "sheeps", version, about, long_about = None)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,
}

/// Subcomandos placeholder do scaffold.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Mostra um diagnóstico básico do ambiente (placeholder).
    Doctor,
    /// Abre a TUI interativa (estado vazio até o runtime real conectar).
    Tui {
        /// Modo textual: desliga cor, animação e ornamentos Unicode.
        #[arg(long)]
        plain: bool,
    },
}
