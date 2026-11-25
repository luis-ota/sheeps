//! CLI definition (clap).
//!
//! `init` is the `f0` onboarding path. The remaining commands are still
//! placeholders and land in later phases (docs/engineering/foundation.md §5).

use std::path::PathBuf;

use clap::{Parser, Subcommand};

/// Um plano de controle, no terminal, para times de agentes autônomos.
#[derive(Debug, Parser)]
#[command(name = "sheeps", version, about, long_about = None)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,
}

/// CLI subcommands.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// detects the most-used local engine and creates the read-only bento config
    Init {
        /// use this engine instead of the detected recommendation
        #[arg(long, value_name = "ID")]
        engine: Option<String>,
        /// workspace path; defaults to the current directory
        #[arg(long, value_name = "PATH")]
        workspace: Option<PathBuf>,
        /// accept every default without prompting
        #[arg(long)]
        no_input: bool,
        /// emit one json object per step and no ansi output
        #[arg(long)]
        json: bool,
        /// count engine command names in the shell history (signal s6)
        #[arg(long)]
        scan_history: bool,
    },
    /// Opens the dedicated first-run screen (onboarding).
    Onboarding {
        /// render the final frame directly, without the arrival animation
        #[arg(long)]
        no_motion: bool,
        /// no color, no ornamental unicode and no animation
        #[arg(long)]
        plain: bool,
        /// workspace path; defaults to the current directory
        #[arg(long, value_name = "PATH")]
        workspace: Option<PathBuf>,
    },
    /// Mostra um diagnóstico básico do ambiente (placeholder).
    Doctor,
    /// Abre a TUI interativa (estado vazio até o runtime real conectar).
    Tui {
        /// Modo textual: desliga cor, animação e ornamentos Unicode.
        #[arg(long)]
        plain: bool,
    },
    /// Mede latências da TUI (render, input-to-render, startup) com backend sintético.
    Bench {
        /// Amostras por métrica e tamanho.
        #[arg(long, default_value_t = 1000)]
        samples: u32,
        /// Bots sintéticos no fixture do benchmark.
        #[arg(long, default_value_t = 12)]
        bots: u32,
        /// Modo textual: sem ornamentos Unicode.
        #[arg(long)]
        plain: bool,
    },
}
