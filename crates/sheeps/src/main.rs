//! `sheeps` binary: control plane composition root.
//!
//! Wires the real SQLite store, the real `herdr-core` (`hc`) client and the
//! TUI; no simulated adapter takes part in the production path. See
//! docs/engineering/foundation.md and docs/architecture/target.md.

mod accounts;
mod bots;
mod browser_cmd;
mod capataz_cmd;
mod chat;
mod cli;
pub(crate) mod clipboard;
mod config_cmd;
mod config_store;
mod integrations;
mod memory_cmd;
mod onboarding;
mod paths;
mod plugin_cmd;
mod runs_cmd;
mod sanitize;
mod schedule_cmd;
mod secret_cmd;
mod server_cmd;
mod service;
mod settings;
pub(crate) mod text_editor;
mod tui;
mod web_cmd;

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
        Some(Command::Doctor { json }) => doctor(json).await,
        Some(Command::Serve(args)) => match server_cmd::run_serve(args).await {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => {
                eprintln!("🐑 {}", crate::sanitize::text(&message));
                ExitCode::from(2)
            }
        },
        Some(Command::Automation(command)) => {
            run_blocking_cmd("automation", move || server_cmd::run_automation(command)).await
        }
        Some(Command::Send(args)) => {
            run_blocking_cmd("send", move || server_cmd::run_send(args)).await
        }
        Some(Command::Browser(command)) => {
            run_blocking_cmd("browser", move || browser_cmd::run(command)).await
        }
        Some(Command::Web(command)) => match web_cmd::run(command).await {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => {
                eprintln!("🐑 {}", crate::sanitize::text(&message));
                ExitCode::from(2)
            }
        },
        Some(Command::Schedule(command)) => {
            run_blocking_cmd("schedule", move || schedule_cmd::run(command)).await
        }
        Some(Command::Plugin(command)) => {
            run_blocking_cmd("plugin", move || plugin_cmd::run(command)).await
        }
        Some(Command::Secret(command)) => {
            run_blocking_cmd("secret", move || secret_cmd::run(command)).await
        }
        Some(Command::Config(command)) => {
            run_blocking_cmd("config", move || config_cmd::run_config(command)).await
        }
        Some(Command::Grants(command)) => {
            run_blocking_cmd("grants", move || config_cmd::run_grants(command)).await
        }
        Some(Command::Capataz(command)) => {
            run_blocking_cmd("capataz", move || capataz_cmd::run(command)).await
        }
        Some(Command::Memory(command)) => {
            run_blocking_cmd("memory", move || memory_cmd::run(command)).await
        }
        Some(Command::Runs(command)) => {
            run_blocking_cmd("runs", move || runs_cmd::run(command)).await
        }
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
    let coordinator_handle = accounts::CoordinatorHandle::start(5_000);
    let run = tokio::task::spawn_blocking(move || {
        if allow_intro {
            tui::run_with_runtime(Box::new(runtime), options)
        } else {
            tui::run_with_runtime_without_intro(Box::new(runtime), options)
        }
    })
    .await;
    if let Ok(handle) = coordinator_handle {
        handle.stop();
    }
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

async fn run_blocking_cmd<F>(label: &'static str, f: F) -> ExitCode
where
    F: FnOnce() -> Result<(), String> + Send + 'static,
{
    match tokio::task::spawn_blocking(f).await {
        Ok(Ok(())) => ExitCode::SUCCESS,
        Ok(Err(message)) => {
            eprintln!("🐑 {}", crate::sanitize::text(&message));
            ExitCode::from(2)
        }
        Err(error) => {
            eprintln!(
                "🐑 {label} thread failed: {}",
                crate::sanitize::text(&error.to_string())
            );
            ExitCode::from(2)
        }
    }
}

/// Environment diagnostic — queries the real `hc` and opens the durable store.
async fn doctor(json_output: bool) -> ExitCode {
    let ctx = service::AppContext::default();
    let mut healthy = true;

    let store_res = ctx.open_store();
    let (
        store_ok,
        store_detail,
        memory_fts_ok,
        memory_count,
        pools_count,
        capataz_workspaces,
        chat_sessions,
    ) = match &store_res {
        Ok(store) => {
            let conn = store.connection();
            let fts_ok = conn
                .query_row("SELECT COUNT(*) FROM memory_fts", [], |r| {
                    r.get::<_, i64>(0)
                })
                .is_ok();
            let mem_count = conn
                .query_row("SELECT COUNT(*) FROM memory_records", [], |r| {
                    r.get::<_, i64>(0)
                })
                .unwrap_or(0);
            let pools = store.list_pools().map(|p| p.len()).unwrap_or(0);
            let cap_ws = store.list_workspaces(100).map(|w| w.len()).unwrap_or(0);
            let sessions = conn
                .query_row("SELECT COUNT(*) FROM chat_sessions", [], |r| {
                    r.get::<_, i64>(0)
                })
                .unwrap_or(0);
            (
                true,
                store.path().display().to_string(),
                fts_ok,
                mem_count,
                pools,
                cap_ws,
                sessions,
            )
        }
        Err(err) => {
            healthy = false;
            (false, err.to_string(), false, 0, 0, 0, 0)
        }
    };

    let config = sheeps_herdr::HerdrConfig {
        request_timeout: std::time::Duration::from_secs(10),
        ..Default::default()
    };
    let client = sheeps_herdr::HerdrClient::new(config);
    let herdr_status =
        match tokio::time::timeout(std::time::Duration::from_secs(15), client.connect()).await {
            Ok(Ok(caps)) => serde_json::json!({
                "ok": true,
                "core_id": caps.core_id(),
                "core_version": caps.core_version,
                "protocol_generation": caps.protocol_generation,
            }),
            Ok(Err(err)) => {
                healthy = false;
                serde_json::json!({ "ok": false, "error": err.to_string() })
            }
            Err(_) => {
                healthy = false;
                serde_json::json!({ "ok": false, "error": "connection timeout" })
            }
        };

    let browser_detected = sheeps_browser::detect::probe_path(std::path::Path::new("browse"));
    let web_secrets_ok = sheeps_web_tools::WebToolsSecrets::from_environment().is_ok();
    let firecrawl_cloud = std::env::var("FIRECRAWL_CLOUD").ok();
    let exa_endpoint =
        std::env::var("EXA_ENDPOINT").unwrap_or_else(|_| "https://api.exa.ai".to_owned());
    let firecrawl_endpoint =
        std::env::var("FIRECRAWL_ENDPOINT").unwrap_or_else(|_| "http://127.0.0.1:3002".to_owned());

    let integration_reports = integrations::probe_all(&ctx.config.integrations);
    let integrations_granted = integration_reports
        .iter()
        .filter(|r| r.state == integrations::State::Active)
        .count();

    let agy_found = integrations::process::find_on_path("agy");
    let agy_trusted = integrations::process::trusted_or_none(agy_found).is_some();
    let agy_installed = agy_trusted;

    let config_dir = paths::config_dir();

    if json_output {
        let report = serde_json::json!({
            "healthy": healthy,
            "binary": format!("sheeps v{}", env!("CARGO_PKG_VERSION")),
            "sqlite": sheeps_store::sqlite_bundled_version(),
            "schema_version": ctx.config.schema_version,
            "store": {
                "ok": store_ok,
                "detail": store_detail,
            },
            "herdr_core": herdr_status,
            "chat": {
                "sessions": chat_sessions,
                "adapters": ["opencode", "codex", "claude", "agy"],
            },
            "memory": {
                "fts5_ok": memory_fts_ok,
                "records": memory_count,
            },
            "accounts": {
                "pools": pools_count,
            },
            "integrations": {
                "total": integration_reports.len(),
                "granted": integrations_granted,
            },
            "capataz": {
                "workspaces": capataz_workspaces,
                "brain_cli": ctx.config.brain.cli,
            },
            "browser": {
                "pinned_version": sheeps_browser::PINNED_VERSION,
                "ready": browser_detected.is_ready(),
                "supported": browser_detected.is_supported(),
                "version": browser_detected.version,
            },
            "web_tools": {
                "secrets_configured": web_secrets_ok,
                "firecrawl_cloud": firecrawl_cloud,
                "exa_endpoint": exa_endpoint,
                "firecrawl_endpoint": firecrawl_endpoint,
            },
            "agy": {
                "read_only": true,
                "installed_trusted": agy_installed,
            },
            "config_dir": config_dir.as_ref().map(|d| d.display().to_string()),
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}".to_owned())
        );
    } else {
        println!("🐑 sheeps doctor");
        println!("  binary:       sheeps v{}", env!("CARGO_PKG_VERSION"));
        println!(
            "  sqlite:       {} (bundled)",
            sheeps_store::sqlite_bundled_version()
        );
        println!("  schema:       v{}", ctx.config.schema_version);
        if store_ok {
            println!("  store:        ok at {store_detail}");
        } else {
            println!("  store:        failed: {store_detail}");
        }
        if herdr_status["ok"].as_bool() == Some(true) {
            println!(
                "  herdr-core:   connected to {} v{} (protocol {})",
                herdr_status["core_id"].as_str().unwrap_or("?"),
                herdr_status["core_version"].as_str().unwrap_or("?"),
                herdr_status["protocol_generation"]
            );
        } else {
            println!(
                "  herdr-core:   failed: {}",
                herdr_status["error"].as_str().unwrap_or("unknown")
            );
        }
        println!("  chat:         {chat_sessions} session(s)");
        println!("  memory:       fts5={memory_fts_ok} records={memory_count}");
        println!("  accounts:     {pools_count} pool(s)");
        println!(
            "  integrations: {integrations_granted}/{} granted",
            integration_reports.len()
        );
        println!("  capataz:      {capataz_workspaces} workspace(s)");
        println!(
            "  browser:      ready={} version={:?} (pinned {})",
            browser_detected.is_ready(),
            browser_detected.version,
            sheeps_browser::PINNED_VERSION
        );
        println!("  web-tools:    secrets={web_secrets_ok} firecrawl_cloud={firecrawl_cloud:?}");
        println!("  agy:          read-only installed_trusted={agy_installed}");
        match config_dir {
            Some(dir) if dir.exists() => println!("  config dir:   {}", dir.display()),
            Some(dir) => println!("  config dir:   {} (not created)", dir.display()),
            None => println!("  config dir:   undetermined on this platform"),
        }
        println!();
        println!("  The store and runtime above are real; the TUI uses the same connection.");
    }

    if healthy {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
