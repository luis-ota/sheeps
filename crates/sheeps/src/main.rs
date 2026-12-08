//! `sheeps` binary: control plane composition root.
//!
//! Wires the real SQLite store, the real `herdr-core` (`hc`) client and the
//! TUI; no simulated adapter takes part in the production path. See
//! docs/engineering/foundation.md and docs/architecture/target.md.

mod accounts;
mod bots;
mod chat;
mod cli;
pub(crate) mod clipboard;
mod config_store;
mod integrations;
mod onboarding;
mod paths;
mod sanitize;
mod service;
mod settings;
pub(crate) mod text_editor;
mod tui;

use std::process::ExitCode;

use clap::FromArgMatches;

use crate::cli::{Cli, Command};

#[tokio::main]
async fn main() -> ExitCode {
    // Usage errors (`Usage:`, `For more information, try '--help'.`) come from
    // clap's error formatter, which has no hook for its own labels: they stay in
    // clap's wording. Everything else in the help goes through `localized_command`.
    let matches = cli::localized_command().get_matches();
    let cli = match Cli::from_arg_matches(&matches) {
        Ok(cli) => cli,
        Err(error) => error.format(&mut cli::localized_command()).exit(),
    };

    match cli.command {
        // Like herdr itself: no subcommand opens the interactive TUI. The very
        // first run (no confirmed team yet) opens the dedicated onboarding
        // screen instead, which owns the terminal until the team exists.
        None => {
            if onboarding::screen::is_pending() {
                if !onboarding::screen::is_interactive() {
                    greeting();
                    eprintln!(
                        "first run needs a terminal · run `sheeps onboarding` in a tty or `sheeps init --no-input`"
                    );
                    ExitCode::from(3)
                } else {
                    let options = onboarding::screen::ScreenOptions::from_flags(false, false, None);
                    let exit = run_onboarding(options).await;
                    if exit == ExitCode::SUCCESS && !onboarding::screen::is_pending() {
                        run_tui(tui::TuiOptions::from_plain(false), false).await
                    } else {
                        exit
                    }
                }
            } else {
                run_tui(tui::TuiOptions::from_plain(false), !cli.no_intro).await
            }
        }
        Some(Command::Onboarding {
            no_motion,
            plain,
            workspace,
        }) => {
            let options =
                onboarding::screen::ScreenOptions::from_flags(no_motion, plain, workspace);
            run_onboarding(options).await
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
                    eprintln!("🐑 {}", crate::sanitize::text(&msg));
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
        Some(Command::Doctor) => doctor().await,
        Some(Command::Chat {
            bot,
            role,
            cwd,
            session,
            flock,
            adapter,
            plain,
            action_policy,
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
            let command = chat::default_command(&adapter, command);
            let action_policy = match action_policy
                .as_deref()
                .map(chat::ActionPolicy::load)
                .transpose()
            {
                Ok(policy) => policy,
                Err(error) => {
                    eprintln!("🐑 {}", crate::sanitize::text(&error));
                    return ExitCode::from(2);
                }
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
                action_policy,
            };
            let run = tokio::task::spawn_blocking(move || chat::run(options)).await;
            match run {
                Ok(Ok(())) => ExitCode::SUCCESS,
                Ok(Err(message)) => {
                    eprintln!("🐑 {}", crate::sanitize::text(&message));
                    ExitCode::from(2)
                }
                Err(error) => {
                    eprintln!(
                        "🐑 chat thread failed: {}",
                        crate::sanitize::text(&error.to_string())
                    );
                    ExitCode::from(2)
                }
            }
        }
        Some(Command::Accounts(command)) => {
            let run = tokio::task::spawn_blocking(move || accounts::run(command)).await;
            match run {
                Ok(Ok(())) => ExitCode::SUCCESS,
                Ok(Err(error)) => {
                    eprintln!("🐑 {}", crate::sanitize::text(&error.message));
                    ExitCode::from(error.code)
                }
                Err(error) => {
                    eprintln!(
                        "🐑 account thread failed: {}",
                        crate::sanitize::text(&error.to_string())
                    );
                    ExitCode::from(2)
                }
            }
        }
        Some(Command::Integrations(command)) => {
            let run = tokio::task::spawn_blocking(move || integrations::cli::run(command)).await;
            match run {
                Ok(Ok(())) => ExitCode::SUCCESS,
                Ok(Err(error)) => {
                    eprintln!("🐑 {}", crate::sanitize::text(&error.message));
                    ExitCode::from(error.code)
                }
                Err(error) => {
                    eprintln!(
                        "🐑 integration thread failed: {}",
                        crate::sanitize::text(&error.to_string())
                    );
                    ExitCode::from(2)
                }
            }
        }
        Some(Command::Bots(command)) => {
            let run = tokio::task::spawn_blocking(move || bots::cli::run(command)).await;
            match run {
                Ok(Ok(())) => ExitCode::SUCCESS,
                Ok(Err(error)) => {
                    eprintln!("🐑 {}", crate::sanitize::text(&error.message));
                    ExitCode::from(error.code)
                }
                Err(error) => {
                    eprintln!(
                        "🐑 bot thread failed: {}",
                        crate::sanitize::text(&error.to_string())
                    );
                    ExitCode::from(2)
                }
            }
        }
        Some(Command::Pools(command)) => {
            let run = tokio::task::spawn_blocking(move || accounts::run_pools(command)).await;
            match run {
                Ok(Ok(())) => ExitCode::SUCCESS,
                Ok(Err(error)) => {
                    eprintln!("🐑 {}", crate::sanitize::text(&error.message));
                    ExitCode::from(error.code)
                }
                Err(error) => {
                    eprintln!(
                        "🐑 pool thread failed: {}",
                        crate::sanitize::text(&error.to_string())
                    );
                    ExitCode::from(2)
                }
            }
        }
        Some(Command::Settings(command)) => {
            let run = tokio::task::spawn_blocking(move || settings::run(command)).await;
            match run {
                Ok(Ok(())) => ExitCode::SUCCESS,
                Ok(Err(message)) => {
                    eprintln!("🐑 {}", crate::sanitize::text(&message));
                    ExitCode::from(2)
                }
                Err(error) => {
                    eprintln!(
                        "🐑 settings thread failed: {}",
                        crate::sanitize::text(&error.to_string())
                    );
                    ExitCode::from(2)
                }
            }
        }
        Some(Command::Tui { plain }) => {
            run_tui(tui::TuiOptions::from_plain(plain), !cli.no_intro).await
        }
    }
}

/// Runs the onboarding screen on a blocking worker so the terminal stays
/// responsive to the async runtime's shutdown path.
async fn run_onboarding(options: onboarding::screen::ScreenOptions) -> ExitCode {
    let run = tokio::task::spawn_blocking(move || onboarding::screen::run(options)).await;
    match run {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            eprintln!(
                "🐑 onboarding thread failed: {}",
                crate::sanitize::text(&error.to_string())
            );
            ExitCode::from(2)
        }
    }
}

/// Opens the real TUI panel (the screen that exists after onboarding is `done`).
async fn run_tui(options: tui::TuiOptions, allow_intro: bool) -> ExitCode {
    let runtime = match open_tui_runtime().await {
        Ok(runtime) => runtime,
        Err(message) => {
            eprintln!("🐑 {}", crate::sanitize::text(&message));
            return ExitCode::from(2);
        }
    };
    let run = tokio::task::spawn_blocking(move || {
        if allow_intro {
            tui::run_with_runtime(Box::new(runtime), options)
        } else {
            tui::run_with_runtime_without_intro(Box::new(runtime), options)
        }
    })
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
            eprintln!("🐑 {}", crate::sanitize::text(&msg));
            ExitCode::from(2)
        }
        Err(error) => {
            eprintln!(
                "🐑 tui thread failed: {}",
                crate::sanitize::text(&error.to_string())
            );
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
    let mut runtime = tokio::task::spawn_blocking(move || tui::HerdrRuntime::connect(config))
        .await
        .map_err(|error| format!("herdr-core connection task failed: {error}"))?
        .map_err(|error| format!("herdr-core unavailable (hc): {error}"))?;
    runtime.watch_chat_traffic(service::AppContext::default().state_path);
    Ok(runtime)
}

/// Opening message: what exists and what does not exist yet. Used when the
/// first run has no terminal to host the onboarding screen.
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
    println!("  sheeps onboarding");
}

/// Environment diagnostic — queries the real `hc` and opens the durable store.
async fn doctor() -> ExitCode {
    let ctx = service::AppContext::default();
    let mut healthy = true;

    println!("🐑 sheeps doctor");
    println!("  binary:       sheeps v{}", env!("CARGO_PKG_VERSION"));
    println!(
        "  sqlite:       {} (bundled)",
        sheeps_store::sqlite_bundled_version()
    );
    println!("  schema:       v{}", ctx.config.schema_version);

    match ctx.open_store() {
        Ok(store) => println!("  store:        ok at {}", store.path().display()),
        Err(err) => {
            println!("  store:        failed: {err}");
            healthy = false;
        }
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
        Ok(Err(err)) => {
            println!("  herdr-core:   failed: {err}");
            healthy = false;
        }
        Err(_) => {
            println!("  herdr-core:   connection timeout");
            healthy = false;
        }
    }

    match paths::config_dir() {
        Some(dir) if dir.exists() => println!("  config dir:   {}", dir.display()),
        Some(dir) => println!("  config dir:   {} (not created)", dir.display()),
        None => println!("  config dir:   undetermined on this platform"),
    }

    println!();
    println!("  The store and runtime above are real; the TUI uses the same connection.");

    if healthy {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
