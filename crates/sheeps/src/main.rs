//! `sheeps` binary: control plane composition root.
//!
//! Wires the real SQLite store, the real `herdr-core` (`hc`) client and the
//! TUI; no simulated adapter takes part in the production path. See
//! docs/engineering/foundation.md and docs/architecture/target.md.

mod cli;
mod onboarding;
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
        // Like herdr itself: no subcommand opens the interactive TUI.
        None => run_tui(tui::TuiOptions::from_plain(false)).await,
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
        Some(Command::Init {
            engine,
            workspace,
            no_input,
            json,
            scan_history,
        }) => {
            let options = onboarding::InitOptions {
                engine,
                workspace,
                no_input,
                json,
                scan_history,
            };
            ExitCode::from(onboarding::run(&options))
        }
        Some(Command::Doctor) => {
            doctor().await;
            ExitCode::SUCCESS
        }
        Some(Command::Tui { plain }) => run_tui(tui::TuiOptions::from_plain(plain)).await,
    }
}

/// Opens the real TUI runtime and runs the interactive interface.
async fn run_tui(options: tui::TuiOptions) -> ExitCode {
    let runtime = match open_tui_runtime().await {
        Ok(runtime) => runtime,
        Err(message) => {
            eprintln!("🐑 {message}");
            return ExitCode::from(2);
        }
    };
    let run =
        tokio::task::spawn_blocking(move || tui::run_with_runtime(Box::new(runtime), options))
            .await;
    match run {
        Ok(Ok(tui::ExitAction::Detach)) => {
            println!("detached from the tui; the runtime and agents keep running.");
            ExitCode::SUCCESS
        }
        Ok(Ok(tui::ExitAction::Quit)) => {
            println!("sheeps stopped.");
            ExitCode::SUCCESS
        }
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

/// Opens the real TUI runtime. A failure here is an honest error: there is no
/// fallback to simulated data or to an unavailable runtime in production.
async fn open_tui_runtime() -> Result<tui::HerdrRuntime, String> {
    let config = sheeps_herdr::HerdrConfig {
        request_timeout: std::time::Duration::from_secs(10),
        ..Default::default()
    };
    tokio::task::spawn_blocking(move || tui::HerdrRuntime::connect(config))
        .await
        .map_err(|error| format!("herdr-core connection task failed: {error}"))?
        .map_err(|error| format!("herdr-core unavailable (hc): {error}"))
}

/// Environment diagnostic — queries the real `hc` and opens the durable store.
async fn doctor() {
    let ctx = service::AppContext::default();

    println!("🐑 sheeps doctor");
    println!("  binary:       sheeps v{}", env!("CARGO_PKG_VERSION"));
    println!(
        "  sqlite:       {} (bundled)",
        sheeps_store::sqlite_bundled_version()
    );
    println!("  schema:       v{}", ctx.config.schema_version);

    match ctx.open_store() {
        Ok(store) => println!("  store:        ok at {}", store.path().display()),
        Err(err) => println!("  store:        failed: {err}"),
    }

    let config = sheeps_herdr::HerdrConfig {
        request_timeout: std::time::Duration::from_secs(10),
        ..Default::default()
    };
    let client = sheeps_herdr::HerdrClient::new(config);
    match tokio::time::timeout(std::time::Duration::from_secs(15), client.connect()).await {
        Ok(Ok(caps)) => println!(
            "  herdr-core:   connected to {} v{} (protocol {})",
            caps.core_id(),
            caps.core_version,
            caps.protocol_generation
        ),
        Ok(Err(err)) => println!("  herdr-core:   failed: {err}"),
        Err(_) => println!("  herdr-core:   connection timeout"),
    }

    match paths::config_dir() {
        Some(dir) => println!(
            "  config dir:   {} (not created at this stage)",
            dir.display()
        ),
        None => println!("  config dir:   undetermined on this platform"),
    }

    println!();
    println!("  The store and runtime above are real; the TUI uses the same connection.");
}
