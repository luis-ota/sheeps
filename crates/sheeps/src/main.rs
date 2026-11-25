//! Binário `sheeps`: composition root do control plane.
//!
//! Fase SCAFFOLD: liga os crates internos com tipos mínimos. Não há
//! runtime, banco nem TUI de verdade ainda — ver
//! docs/engineering/foundation.md e docs/architecture/target.md.

mod cli;
mod paths;
mod service;
mod tui;

use std::process::ExitCode;

use clap::Parser;
use sheeps_herdr::HerdrPort;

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
            let runtime =
                tui::UnavailableRuntime::new("sheeps-herdr adapter not connected in this build");
            match tui::run_with_runtime(Box::new(runtime), options) {
                Ok(tui::ExitAction::Detach) => {
                    println!("detached from the tui; the runtime and agents keep running.");
                    ExitCode::SUCCESS
                }
                Ok(tui::ExitAction::Quit) => {
                    println!("sheeps stopped.");
                    ExitCode::SUCCESS
                }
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
    println!("Esta fase cria a fundação do workspace e uma TUI interativa.");
    println!("A TUI abre em estado vazio até o runtime real ser conectado.");
    println!("Crates:");
    println!("  - sheeps-core    domínio independente");
    println!("  - sheeps-herdr   adaptador do herdr-core (stub)");
    println!("  - sheeps-store   persistência SQLite (placeholder)");
    println!();
    println!("Experimente:");
    println!("  sheeps --help");
    println!("  sheeps doctor");
    println!("  sheeps tui");
}

/// Diagnóstico placeholder — nada toca no `hc` nem no disco.
fn doctor() {
    let ctx = service::AppContext::default();

    println!("🐑 sheeps doctor (scaffold)");
    println!("  binário:      sheeps v{}", env!("CARGO_PKG_VERSION"));
    println!(
        "  sqlite:       {} (bundled, placeholder)",
        sheeps_store::sqlite_bundled_version()
    );
    println!("  schema:       v{}", ctx.config.schema_version);

    match ctx.open_store() {
        Ok(store) => println!(
            "  store:        placeholder ok em {}",
            store.path().display()
        ),
        Err(err) => println!("  store:        erro inesperado: {err}"),
    }

    match ctx.herdr.spawn(&[]) {
        Err(err) => println!("  herdr-core:   não conectado — {err}"),
        Ok(_) => println!("  herdr-core:   conectado (inesperado no scaffold)"),
    }

    match paths::config_dir() {
        Some(dir) => println!("  config dir:   {} (não criado nesta fase)", dir.display()),
        None => println!("  config dir:   indeterminado nesta plataforma"),
    }

    println!();
    println!("  Nada acima executa o herdr-core nem abre o banco ainda — fase SCAFFOLD.");
}
