//! Binário `sheeps`: composition root do control plane.
//!
//! Fase de integração: o store SQLite é real, mas ainda não há runtime de
//! terminal nem TUI — ver docs/engineering/foundation.md e
//! docs/architecture/target.md.

mod cli;
mod paths;
mod service;
mod tui;

use std::process::ExitCode;

use clap::Parser;

use crate::cli::{Cli, Command};

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();

    match cli.command {
        None => {
            greeting();
            ExitCode::SUCCESS
        }
        Some(Command::Bench {
            samples,
            bots,
            plain,
        }) => {
            let config = tui::bench::BenchConfig {
                samples,
                bots,
                plain,
            };
            match tui::bench::run(config) {
                Ok(()) => ExitCode::SUCCESS,
                Err(msg) => {
                    eprintln!("🐑 {msg}");
                    ExitCode::from(2)
                }
            }
        }
        Some(Command::Doctor) => {
            doctor();
            ExitCode::SUCCESS
        }
        Some(Command::Tui { plain }) => {
            let options = tui::TuiOptions::from_plain(plain);
            let runtime = tui::UnavailableRuntime::new(
                "adapter sheeps-herdr ainda não conectado neste build",
            );
            match tui::run_with_runtime(Box::new(runtime), options) {
                Ok(()) => ExitCode::SUCCESS,
                Err(msg) => {
                    eprintln!("🐑 {msg}");
                    ExitCode::from(2)
                }
            }
        }
    }
}

/// Mensagem inicial: o que existe e o que ainda não existe.
fn greeting() {
    println!(
        "🐑 sheeps v{} — scaffold inicial",
        env!("CARGO_PKG_VERSION")
    );
    println!();
    println!("O store SQLite é real; a TUI abre em estado vazio honesto até o");
    println!("adaptador real do herdr-core ser conectado.");
    println!("Crates:");
    println!("  - sheeps-core    domínio independente");
    println!("  - sheeps-herdr   porta do herdr-core (adaptador real pendente)");
    println!("  - sheeps-store   persistência SQLite (WAL, migrations, lock)");
    println!();
    println!("Experimente:");
    println!("  sheeps --help");
    println!("  sheeps doctor");
    println!("  sheeps tui");
}

/// Diagnóstico do ambiente — não executa o `hc`; abre o store durável.
fn doctor() {
    let ctx = service::AppContext::default();

    println!("🐑 sheeps doctor");
    println!("  binário:      sheeps v{}", env!("CARGO_PKG_VERSION"));
    println!(
        "  sqlite:       {} (bundled)",
        sheeps_store::sqlite_bundled_version()
    );
    println!("  schema:       v{}", ctx.config.schema_version);

    match ctx.open_store() {
        Ok(store) => println!("  store:        ok em {}", store.path().display()),
        Err(err) => println!("  store:        falhou: {err}"),
    }

    println!("  herdr-core:   sem adaptador real nesta fase (nenhuma conexão tentada)");

    match paths::config_dir() {
        Some(dir) => println!("  config dir:   {} (não criado nesta fase)", dir.display()),
        None => println!("  config dir:   indeterminado nesta plataforma"),
    }

    println!();
    println!("  O herdr-core ainda não é executado; o store acima é real — fase de integração.");
}
