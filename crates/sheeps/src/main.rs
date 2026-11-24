//! Binário `sheep`: composition root do plano de controle.
//!
//! Responsabilidades: parsear, carregar/validar configuração, montar adaptadores
//! concretos, executar o comando e mapear erro em exit code. Nenhuma biblioteca
//! interna monta banco, cliente Herdr ou runtime global.

#![forbid(unsafe_code)]

mod approvals;
mod cli;
mod commands;
mod config;
mod coordinator_client;
mod error;
mod lifecycle;
mod lock;
mod model;
mod paths;
mod protocol;
mod queue;
mod runtime;
mod service;
mod state;
mod tui;
mod util;

use std::process::ExitCode;

use clap::Parser;

use crate::cli::Cli;

#[tokio::main]
async fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) => return clap_error(error),
    };
    commands::execute(cli).await
}

fn clap_error(error: clap::Error) -> ExitCode {
    // `--help`/`--version` têm código 0; todo outro erro de parsing é 2.
    let code = if error.use_stderr() {
        ExitCode::from(2)
    } else {
        ExitCode::SUCCESS
    };
    let _ = error.print();
    code
}
