//! `sheeps` binary: control plane composition root.
//!
//! Wires the real SQLite store, the real `herdr-core` (`hc`) client and the
//! TUI; no simulated adapter takes part in the production path. See
//! docs/engineering/foundation.md and docs/architecture/target.md.

mod chat;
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
        Some(Command::Chat {
            bot,
            role,
            cwd,
            session,
            flock,
            adapter,
            plain,
            command,
        }) => {
            let cwd = match cwd {
                Some(path) => path,
                None => match std::env::current_dir() {
                    Ok(path) => path,
                    Err(error) => {
                        eprintln!("🐑 working directory: {error}");
                        return ExitCode::from(2);
                    }
                },
            };
            let flock_id = match flock {
                Some(id) => {
                    if let Err(error) = sheeps_core::chat::validate_flock_id(&id) {
                        eprintln!("🐑 flock id: {error}");
                        return ExitCode::from(2);
                    }
                    id
                }
                None => match sheeps_core::chat::flock_id_for_path(&cwd) {
                    Ok(id) => id,
                    Err(error) => {
                        eprintln!("🐑 flock from working directory: {error}");
                        return ExitCode::from(2);
                    }
                },
            };
            let command = if command.is_empty() {
                vec!["opencode".to_owned()]
            } else {
                command
            };
            let options = chat::ChatOptions {
                bot,
                role,
                cwd,
                command,
                flock_id,
                adapter_id: adapter,
                session,
                plain,
            };
            let run = tokio::task::spawn_blocking(move || chat::run(options)).await;
            match run {
                Ok(Ok(())) => ExitCode::SUCCESS,
                Ok(Err(message)) => {
                    eprintln!("🐑 {message}");
                    ExitCode::from(2)
                }
                Err(error) => {
                    eprintln!("🐑 chat thread failed: {error}");
                    ExitCode::from(2)
                }
            }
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

/// Opening message: what exists and what does not exist yet.
fn greeting() {
    println!("🐑 sheeps v{} — control plane", env!("CARGO_PKG_VERSION"));
    println!();
    println!("The SQLite store is real and the TUI talks to the real herdr-core (hc) adapter.");
    println!("Crates:");
    println!("  - sheeps-core    independent domain");
    println!("  - sheeps-herdr   real herdr-core JSON-RPC client (hc)");
    println!("  - sheeps-store   SQLite persistence (WAL, migrations, lock)");
    println!();
    println!("Try:");
    println!("  sheeps --help");
    println!("  sheeps doctor");
    println!("  sheeps tui");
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
