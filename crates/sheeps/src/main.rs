//! Binário `sheeps`: composition root do control plane.
//!
//! Monta store SQLite real, cliente real do `herdr-core` (`hc`) e TUI; nenhum
//! adaptador simulado participa do caminho de produção. Ver
//! docs/engineering/foundation.md e docs/architecture/target.md.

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
            doctor().await;
            ExitCode::SUCCESS
        }
        Some(Command::Tui { plain }) => {
            let options = tui::TuiOptions::from_plain(plain);
            let runtime = match open_tui_runtime().await {
                Ok(runtime) => runtime,
                Err(message) => {
                    eprintln!("🐑 {message}");
                    return ExitCode::from(2);
                }
            };
            let run = tokio::task::spawn_blocking(move || {
                tui::run_with_runtime(Box::new(runtime), options)
            })
            .await;
            match run {
                Ok(Ok(())) => ExitCode::SUCCESS,
                Ok(Err(msg)) => {
                    eprintln!("🐑 {msg}");
                    ExitCode::from(2)
                }
                Err(error) => {
                    eprintln!("🐑 tui thread failed: {error}");
                    ExitCode::from(2)
                }
            }
        }
    }
}

/// Abre o runtime real da TUI. Falha aqui é erro honesto: não há fallback
/// para dados simulados nem para um runtime indisponível em produção.
async fn open_tui_runtime() -> Result<tui::HerdrRuntime, String> {
    let config = sheeps_herdr::HerdrConfig {
        request_timeout: std::time::Duration::from_secs(10),
        ..Default::default()
    };
    tokio::task::spawn_blocking(move || tui::HerdrRuntime::connect(config))
        .await
        .map_err(|error| format!("conexão com o herdr-core falhou: {error}"))?
        .map_err(|error| format!("herdr-core indisponível (hc): {error}"))
}

/// Mensagem inicial: o que existe e o que ainda não existe.
fn greeting() {
    println!(
        "🐑 sheeps v{} — plano de controle",
        env!("CARGO_PKG_VERSION")
    );
    println!();
    println!("O store SQLite é real e a TUI fala com o adaptador real do herdr-core (hc).");
    println!("Crates:");
    println!("  - sheeps-core    domínio independente");
    println!("  - sheeps-herdr   cliente JSON-RPC real do herdr-core (hc)");
    println!("  - sheeps-store   persistência SQLite (WAL, migrations, lock)");
    println!();
    println!("Experimente:");
    println!("  sheeps --help");
    println!("  sheeps doctor");
    println!("  sheeps tui");
}

/// Diagnóstico do ambiente — consulta o `hc` real e abre o store durável.
async fn doctor() {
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

    let config = sheeps_herdr::HerdrConfig {
        request_timeout: std::time::Duration::from_secs(10),
        ..Default::default()
    };
    let client = sheeps_herdr::HerdrClient::new(config);
    match tokio::time::timeout(std::time::Duration::from_secs(15), client.connect()).await {
        Ok(Ok(caps)) => println!(
            "  herdr-core:   conectado a {} v{} (protocolo {})",
            caps.core_id(),
            caps.core_version,
            caps.protocol_generation
        ),
        Ok(Err(err)) => println!("  herdr-core:   falhou: {err}"),
        Err(_) => println!("  herdr-core:   timeout ao conectar"),
    }

    match paths::config_dir() {
        Some(dir) => println!("  config dir:   {} (não criado nesta fase)", dir.display()),
        None => println!("  config dir:   indeterminado nesta plataforma"),
    }

    println!();
    println!("  O store e o runtime acima são reais; a TUI usa a mesma conexão.");
}
