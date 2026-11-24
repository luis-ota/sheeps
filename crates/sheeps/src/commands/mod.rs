//! Dispatch de comandos. Leituras usam snapshot read-only; mutações só IPC.

pub mod context;
pub mod process;

use std::io::IsTerminal;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use clap::CommandFactory;

use crate::cli::args::{
    BellAction, Cli, Command, ConfigAction, FenceAction, GrantsAction, MachineAction,
    PastureAction, RoutineAction, TemplateAction, validate_approval_choice,
};
use crate::cli::output::{human_approvals, human_ls, Output};
use crate::coordinator_client::CoordinatorClient;
use crate::error::{AppError, ErrorCode};
use crate::model::{FenceProfile, RunStatus, StateSnapshot, new_id};
use crate::protocol::{
    AddRoutinePayload, HandoffPayload, NewBotPayload, RequestCommand, SendTaskPayload,
};
use crate::state::{FileStateStore, StateStore};

use context::AppContext;

const MAX_TASK_BYTES: usize = 1024 * 1024;

pub async fn execute(mut cli: Cli) -> ExitCode {
    let output = Output::resolve(
        cli.global.json,
        cli.global.plain,
        cli.global.quiet,
    );

    // `sheep` sem subcomando é a visão compacta.
    let command = cli.command.take().unwrap_or(Command::Ls(Default::default()));

    // Completion é um contrato do parser e não deve depender de config/estado.
    if let Command::Completion { shell } = command {
        let mut command = Cli::command();
        let mut stdout = std::io::stdout();
        clap_complete::generate(shell, &mut command, "sheep", &mut stdout);
        return ExitCode::SUCCESS;
    }

    if let Command::Tui = command
        && cli.global.json
    {
        return finish(&output, AppError::usage("TUI não aceita --json"));
    }

    let ctx = match bootstrap(&cli) {
        Ok(ctx) => ctx,
        // Completion não depende de configuração.
        Err(error) => {
            if let Command::Completion { .. } = command {
                return finish(&output, error);
            }
            return finish(&output, error);
        }
    };

    if let Err(error) = confirm_destructive(&cli, &command) {
        return finish(&output, error);
    }

    let result = dispatch(&ctx, &cli, command).await;
    match result {
        Ok(code) => code,
        Err(error) => finish(&output, error),
    }
}

fn bootstrap(cli: &Cli) -> Result<Arc<AppContext>, AppError> {
    let temporary_herd = cli
        .global
        .herd
        .clone()
        .or_else(|| std::env::var("SHEEPS_HERD").ok())
        .unwrap_or_else(|| "default".to_owned());
    let temp_paths = crate::paths::Paths::resolve(cli.global.config.as_deref().map(std::path::Path::new), &temporary_herd)?;
    let loaded = crate::config::load(&temp_paths, cli.global.herd.as_deref())?;
    let paths = crate::paths::Paths::resolve(
        cli.global.config.as_deref().map(std::path::Path::new),
        &loaded.config.herd,
    )?;
    let output = Output::resolve(cli.global.json, cli.global.plain, cli.global.quiet);
    Ok(Arc::new(AppContext::new(
        output,
        loaded.config,
        paths,
    )))
}

fn confirm_destructive(cli: &Cli, command: &Command) -> Result<(), AppError> {
    let destructive = matches!(
        command,
        Command::Archive(_)
            | Command::Stop(_)
            | Command::Grants {
                action: GrantsAction::Revoke { .. }
            }
            | Command::Fence {
                action: FenceAction::Set { .. }
            }
    );
    if !destructive || cli.global.yes {
        return Ok(());
    }
    if std::io::stdin().is_terminal() {
        eprint!("Confirme esta ação destrutiva [y/N]: ");
        let mut answer = String::new();
        std::io::Write::flush(&mut std::io::stderr())?;
        std::io::BufRead::read_line(&mut std::io::BufReader::new(std::io::stdin()), &mut answer)?;
        if answer.trim().eq_ignore_ascii_case("y") {
            return Ok(());
        }
        return Err(AppError::policy("ação destrutiva não confirmada"));
    }
    Err(AppError::usage("ação destrutiva exige --yes sem TTY"))
}

async fn dispatch(
    ctx: &Arc<AppContext>,
    cli: &Cli,
    command: Command,
) -> Result<ExitCode, AppError> {
    let output = ctx.output;
    match command {
        Command::Init => init(ctx).await,
        Command::Doctor => {
            let report = process::doctor(ctx).await?;
            output.success(&report, Some(render_doctor(&report)))?;
            Ok(ExitCode::SUCCESS)
        }
        Command::Up { foreground } => {
            let value = process::up(ctx, foreground).await?;
            output.success(&value, Some("Coordenador pronto.".to_owned()))?;
            Ok(ExitCode::SUCCESS)
        }
        Command::Serve { .. } => {
            crate::service::serve(
                state_store(ctx)?,
                ctx.runtime.clone(),
                ctx.config.clone(),
                ctx.paths.clone(),
            )
            .await?;
            Ok(ExitCode::SUCCESS)
        }
        Command::Machine { action } => match action {
            MachineAction::Add {
                name,
                host,
                user,
                port,
                identity_file,
            } => {
                let value = mutate(
                    ctx,
                    cli,
                    RequestCommand::AddMachine {
                        name,
                        host,
                        user,
                        port,
                        identity_file,
                    },
                    Some("Máquina registrada.".to_owned()),
                )
                .await?;
                Ok(exit_after_value(&value))
            }
        },
        Command::Pasture { action } => match action {
            PastureAction::Add { path, name } => {
                let value = mutate(ctx, cli, RequestCommand::AddPasture { path, name }, Some("Pasto registrado.".to_owned())).await?;
                Ok(exit_after_value(&value))
            }
        },
        Command::Ls(args) => {
            let state = read_state(ctx)?;
            let machine_id = args.machine.map(|reference| {
                state
                    .machines
                    .get(&reference)
                    .or_else(|| {
                        state
                            .machines
                            .values()
                            .find(|machine| machine.name == reference)
                    })
                    .map(|machine| machine.id.clone())
                    .unwrap_or(reference)
            });
            let value = read_value(&state, RequestCommand::ListSheep {
                state: args.state.map(RunStatus::from),
                machine: machine_id,
            })?;
            let human = if output.json() {
                None
            } else {
                Some(human_ls(&value, 80))
            };
            output.success(&value, human)?;
            Ok(ExitCode::SUCCESS)
        }
        Command::New(args) => {
            let value = mutate(ctx, cli, RequestCommand::NewBot(NewBotPayload {
                name: args.name,
                template: args.from,
                pasture: args.in_path,
                machine: args.on,
                task: args.task,
                fence: args.fence.map(FenceProfile::from),
            }), Some("Ovelha criada.".to_owned())).await?;
            Ok(exit_after_value(&value))
        }
        Command::Send(args) => {
            let task = match (args.task, args.file) {
                (Some(task), None) => task,
                (None, Some(file)) => read_task(&file)?,
                _ => return Err(AppError::usage("informe a tarefa ou --file")),
            };
            let response = mutate(ctx, cli, RequestCommand::SendTask(SendTaskPayload {
                sheep: args.sheep.clone(),
                task,
                wait: args.wait,
                run: None,
            }), Some("Run enfileirado.".to_owned())).await?;
            if args.wait {
                let run_id = response
                    .get("run_id")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let client = client(ctx)?;
                let data = client.wait_status(&args.sheep, Some(run_id), RunStatus::Accepted, Duration::from_secs(30)).await?;
                output.success(&data, None)?;
                return Ok(wait_exit(&data));
            }
            Ok(exit_after_value(&response))
        }
        Command::Show(args) => {
            let state = read_state(ctx)?;
            let value = read_value(&state, RequestCommand::ReadSheep {
                sheep: args.sheep,
                run: args.run,
            })?;
            output.success(&value, Some(serde_json::to_string_pretty(&value)?))?;
            Ok(ExitCode::SUCCESS)
        }
        Command::Result(args) => {
            let state = read_state(ctx)?;
            let value = read_value(&state, RequestCommand::ReadResult {
                sheep: args.sheep,
                run: args.run,
                artifact: args.artifact,
            })?;
            output.success(&value, Some(serde_json::to_string_pretty(&value)?))?;
            Ok(ExitCode::SUCCESS)
        }
        Command::Accept(args) => {
            let value = mutate(ctx, cli, RequestCommand::Accept {
                run: args.run,
                note: args.note,
            }, Some("Resultado aceito.".to_owned())).await?;
            Ok(exit_after_value(&value))
        }
        Command::Archive(args) => {
            let value = mutate(ctx, cli, RequestCommand::Archive {
                sheep: args.sheep,
                yes: true,
            }, Some("Ovelha arquivada.".to_owned())).await?;
            Ok(exit_after_value(&value))
        }
        Command::Logs(args) => {
            let client = client(ctx)?;
            let value = client.request(RequestCommand::Logs {
                sheep: args.sheep.clone(),
                run: args.run.clone(),
                since_ms: args.since.map(|d| d.as_millis() as u64),
            }, None).await?;
            output.success(&value, Some(value.get("logs").and_then(serde_json::Value::as_str).unwrap_or("").to_owned()))?;
            if args.follow {
                loop {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    let value = client.request(RequestCommand::Logs {
                        sheep: args.sheep.clone(),
                        run: args.run.clone(),
                        since_ms: None,
                    }, None).await?;
                    if let Some(text) = value.get("logs").and_then(serde_json::Value::as_str) {
                        println!("{text}");
                    }
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Attach(args) => {
            let code = process::attach(ctx, &args.sheep, args.run, args.observe).await?;
            Ok(ExitCode::from(code.min(255) as u8))
        }
        Command::Wait(args) => {
            let client = client(ctx)?;
            let data = client.wait_status(
                &args.sheep,
                args.run,
                args.state.into(),
                args.timeout,
            ).await?;
            output.success(&data, None)?;
            Ok(wait_exit(&data))
        }
        Command::Stop(args) => {
            let value = mutate(ctx, cli, RequestCommand::Stop {
                sheep: args.sheep,
                run: args.run,
                yes: true,
            }, Some("Cancelamento solicitado.".to_owned())).await?;
            Ok(exit_after_value(&value))
        }
        Command::Watch(args) => watch(ctx, args.interval).await,
        Command::Events(args) => events(ctx, args.follow).await,
        Command::Handoff(args) => {
            let value = mutate(ctx, cli, RequestCommand::Handoff(HandoffPayload {
                sheep: args.sheep,
                to: args.to,
                with: args.with,
                task: args.task,
            }), Some("Handoff criado.".to_owned())).await?;
            Ok(exit_after_value(&value))
        }
        Command::Approvals(args) => {
            let state = read_state(ctx)?;
            let value = read_value(&state, RequestCommand::ListApprovals {
                all: args.all,
                expired: args.expired,
            })?;
            let human = if output.json() { None } else { Some(human_approvals(&value, 80)) };
            output.success(&value, human)?;
            if state
                .approvals
                .values()
                .any(|gate| gate.status == crate::model::ApprovalStatus::Pending)
            {
                return Ok(ExitCode::from(3));
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Approve(args) => {
            validate_approval_choice(&args)?;
            let value = mutate(ctx, cli, RequestCommand::Approve {
                gate_id: args.gate_id,
                scope: if args.once {
                    crate::protocol::ApprovalScopeArg::Once
                } else {
                    crate::protocol::ApprovalScopeArg::Run
                },
            }, Some("Gate aprovado.".to_owned())).await?;
            Ok(exit_after_value(&value))
        }
        Command::Deny(args) => {
            let value = mutate(ctx, cli, RequestCommand::Deny {
                gate_id: args.gate_id,
                reason: args.reason,
            }, Some("Gate negado.".to_owned())).await?;
            Ok(exit_after_value(&value))
        }
        Command::Fence { action } => match action {
            FenceAction::Show { sheep } => {
                let state = read_state(ctx)?;
                let value = read_value(&state, RequestCommand::ShowFence { sheep })?;
                output.success(&value, Some(serde_json::to_string_pretty(&value)?))?;
                Ok(ExitCode::SUCCESS)
            }
            FenceAction::Set { sheep, profile } => {
                let value = mutate(ctx, cli, RequestCommand::SetFence {
                    sheep,
                    profile: profile.into(),
                    yes: true,
                }, Some("Cerca atualizada.".to_owned())).await?;
                Ok(exit_after_value(&value))
            }
        },
        Command::Grants { action } => match action {
            GrantsAction::List { sheep } => {
                let state = read_state(ctx)?;
                let value = read_value(&state, RequestCommand::ListGrants { sheep })?;
                output.success(&value, Some(serde_json::to_string_pretty(&value)?))?;
                Ok(ExitCode::SUCCESS)
            }
            GrantsAction::Revoke { id } => {
                let value = mutate(ctx, cli, RequestCommand::RevokeGrant { id, yes: true }, Some("Grant revogado.".to_owned())).await?;
                Ok(exit_after_value(&value))
            }
        },
        Command::Template { action } => match action {
            TemplateAction::Ls => {
                let state = read_state(ctx)?;
                let value = read_value(&state, RequestCommand::ListTemplates)?;
                output.success(&value, Some(serde_json::to_string_pretty(&value)?))?;
                Ok(ExitCode::SUCCESS)
            }
            TemplateAction::Show { name } => {
                let state = read_state(ctx)?;
                let value = read_value(&state, RequestCommand::ShowTemplate { name })?;
                output.success(&value, Some(serde_json::to_string_pretty(&value)?))?;
                Ok(ExitCode::SUCCESS)
            }
            TemplateAction::Add { source, version } => {
                let value = mutate(ctx, cli, RequestCommand::AddTemplate { source, version }, Some("Template registrado.".to_owned())).await?;
                Ok(exit_after_value(&value))
            }
        },
        Command::Routine { action } => match action {
            RoutineAction::Add {
                name,
                from,
                cron,
                timezone,
                task,
                pasture,
                machine,
            } => {
                let value = mutate(ctx, cli, RequestCommand::AddRoutine(AddRoutinePayload {
                    name,
                    from,
                    cron,
                    timezone,
                    task,
                    pasture,
                    machine,
                }), Some("Rotina registrada.".to_owned())).await?;
                Ok(exit_after_value(&value))
            }
            RoutineAction::Ls => {
                let state = read_state(ctx)?;
                let value = read_value(&state, RequestCommand::ListRoutines)?;
                output.success(&value, Some(serde_json::to_string_pretty(&value)?))?;
                Ok(ExitCode::SUCCESS)
            }
            RoutineAction::Runs { routine } => {
                let state = read_state(ctx)?;
                let value = read_value(&state, RequestCommand::RoutineRuns { routine })?;
                output.success(&value, Some(serde_json::to_string_pretty(&value)?))?;
                Ok(ExitCode::SUCCESS)
            }
        },
        Command::Bell { action } => match action {
            BellAction::On => {
                let value = mutate(ctx, cli, RequestCommand::Bell { enabled: Some(true) }, Some("Sino ativado.".to_owned())).await?;
                Ok(exit_after_value(&value))
            }
            BellAction::Off => {
                let value = mutate(ctx, cli, RequestCommand::Bell { enabled: Some(false) }, Some("Sino desativado.".to_owned())).await?;
                Ok(exit_after_value(&value))
            }
            BellAction::Status => {
                let state = read_state(ctx)?;
                output.success(&serde_json::json!({ "bell": state.settings.bell }), Some(format!("Sino: {}", if state.settings.bell { "on" } else { "off" })))?;
                Ok(ExitCode::SUCCESS)
            }
        },
        Command::Config { action } => config(ctx, action).await,
        Command::Completion { .. } => unreachable!("completion é resolvido antes do bootstrap"),
        Command::Tui => crate::tui::run(ctx.clone()).await.map(|_| ExitCode::SUCCESS),
        Command::Update { action: _ } => Err(AppError::new(
            ErrorCode::NotImplemented,
            "update check/apply não está na primeira fatia de runtime",
        )),
    }
}

async fn init(ctx: &Arc<AppContext>) -> Result<ExitCode, AppError> {
    let store = state_store(ctx)?;
    {
        let _lock = crate::lock::StateLock::acquire(&ctx.paths.lock_path())?;
        store.initialize(&ctx.config.herd)?;
    }
    ctx.output.success(
        &serde_json::json!({
            "herd": ctx.config.herd,
            "state_path": ctx.paths.bridge_state_path(),
            "initialized": true,
        }),
        Some(format!("Rebanho `{}` inicializado.", ctx.config.herd)),
    )?;
    Ok(ExitCode::SUCCESS)
}

async fn config(ctx: &Arc<AppContext>, action: ConfigAction) -> Result<ExitCode, AppError> {
    match action {
        ConfigAction::Validate => {
            ctx.config.validate()?;
            ctx.output.success(
                &serde_json::json!({"valid": true, "schema_version": ctx.config.schema_version}),
                Some("Configuração válida.".to_owned()),
            )?;
            Ok(ExitCode::SUCCESS)
        }
        ConfigAction::Show { origin } => {
            if !origin {
                ctx.output.success(&ctx.config, Some(serde_json::to_string_pretty(&ctx.config)?))?;
            } else {
                let sources = crate::config::load(&ctx.paths, Some(&ctx.config.herd))?;
                let value = sources.show_value();
                ctx.output.success(&value, Some(serde_json::to_string_pretty(&value)?))?;
            }
            Ok(ExitCode::SUCCESS)
        }
        ConfigAction::Schema => {
            let schema = crate::config::json_schema();
            ctx.output.success(&schema, Some(serde_json::to_string_pretty(&schema)?))?;
            Ok(ExitCode::SUCCESS)
        }
    }
}

async fn watch(ctx: &Arc<AppContext>, interval: Duration) -> Result<ExitCode, AppError> {
    loop {
        let state = read_state(ctx)?;
        let value = read_value(&state, RequestCommand::ListSheep {
            state: None,
            machine: None,
        })?;
        if !ctx.output.json() {
            println!("\n{}", human_ls(&value, 80));
        } else {
            println!("{}", serde_json::to_string(&value)?);
        }
        tokio::select! {
            _ = tokio::time::sleep(interval) => {}
            _ = tokio::signal::ctrl_c() => return Ok(ExitCode::from(130)),
        }
    }
}

async fn events(ctx: &Arc<AppContext>, follow: bool) -> Result<ExitCode, AppError> {
    let mut after: Option<String> = None;
    loop {
        let state = read_state(ctx)?;
        let value = read_value(&state, RequestCommand::ListEvents {
            after: after.clone(),
            limit: None,
        })?;
        let events = value
            .as_array()
            .cloned()
            .unwrap_or_default();
        for event in &events {
            if let Some(id) = event.get("id").and_then(serde_json::Value::as_str) {
                after = Some(id.to_owned());
            }
            if ctx.output.json() {
                println!("{}", serde_json::to_string(event)?);
            } else {
                println!(
                    "{} {} {}",
                    event.get("id").and_then(serde_json::Value::as_str).unwrap_or("?"),
                    event.get("kind").and_then(serde_json::Value::as_str).unwrap_or("?"),
                    event.get("payload").map(serde_json::Value::to_string).unwrap_or_default()
                );
            }
        }
        if !follow {
            return Ok(ExitCode::SUCCESS);
        }
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(1)) => {}
            _ = tokio::signal::ctrl_c() => return Ok(ExitCode::from(130)),
        }
    }
}

fn client(ctx: &AppContext) -> Result<CoordinatorClient, AppError> {
    Ok(CoordinatorClient::new(
        ctx.paths.socket_path(),
        Duration::from_millis(ctx.config.coordinator.request_timeout_ms),
    ))
}

fn state_store(ctx: &AppContext) -> Result<Arc<dyn StateStore>, AppError> {
    Ok(Arc::new(FileStateStore::new(
        ctx.paths.bridge_state_path(),
    )))
}

fn read_state(ctx: &AppContext) -> Result<StateSnapshot, AppError> {
    state_store(ctx)?.load()
}

fn read_value(
    state: &StateSnapshot,
    command: RequestCommand,
) -> Result<serde_json::Value, AppError> {
    // Leituras não passam por IPC nem por writer. A regra de negócio permanece
    // no coordenador; aqui apenas serializamos a projeção já persistida.
    match command {
        RequestCommand::ListSheep { state: wanted, machine } => {
            let mut sheep = Vec::new();
            for bot in state.bots.values().filter(|bot| !bot.archived) {
                if let Some(machine_id) = &machine && &bot.machine_id != machine_id {
                    continue;
                }
                let run = state.latest_run_for_bot(&bot.id);
                if let Some(wanted) = wanted {
                    let matches = run.map(|run| run.observed == wanted).unwrap_or(false);
                    if !matches {
                        continue;
                    }
                }
                sheep.push(serde_json::json!({
                    "id": bot.id,
                    "name": bot.name,
                    "template": bot.template,
                    "fence": bot.fence,
                    "machine": bot.machine_id,
                    "run": run,
                }));
            }
            let mut gates: Vec<_> = state
                .approvals
                .values()
                .filter(|gate| gate.status == crate::model::ApprovalStatus::Pending)
                .collect();
            gates.sort_by(|a, b| {
                a.expires_at_ms
                    .cmp(&b.expires_at_ms)
                    .then(a.id.cmp(&b.id))
            });
            Ok(serde_json::json!({
                "herd": state.herd,
                "sheep": sheep,
                "gates": gates,
            }))
        }
        RequestCommand::ListApprovals { all, expired } => {
            let now = crate::util::now_ms();
            let gates: Vec<_> = state
                .approvals
                .values()
                .filter(|gate| {
                    if all {
                        true
                    } else if expired {
                        gate.status == crate::model::ApprovalStatus::Expired
                    } else {
                        gate.status == crate::model::ApprovalStatus::Pending
                            && gate.expires_at_ms > now
                    }
                })
                .collect();
            Ok(serde_json::json!({ "gates": gates }))
        }
        RequestCommand::ListEvents { after, limit } => {
            let limit = limit.unwrap_or(100).min(1_000);
            let mut events: Vec<_> = state
                .events
                .iter()
                .filter(|event| {
                    after
                        .as_deref()
                        .is_none_or(|after| event.id.as_str() > after)
                })
                .cloned()
                .collect();
            events.sort_by(|a, b| a.id.cmp(&b.id));
            events.truncate(limit);
            serde_json::to_value(events).map_err(AppError::from)
        }
        RequestCommand::ListTemplates => {
            serde_json::to_value(state.templates.values().collect::<Vec<_>>()).map_err(AppError::from)
        }
        RequestCommand::ListRoutines => {
            serde_json::to_value(state.routines.values().collect::<Vec<_>>()).map_err(AppError::from)
        }
        RequestCommand::ListGrants { sheep } => {
            let grants: Vec<_> = state
                .grants
                .values()
                .filter(|grant| {
                    sheep.as_deref().is_none_or(|reference| {
                        state.bot(reference).map(|bot| bot.id == grant.bot_id).unwrap_or(false)
                    })
                })
                .collect();
            serde_json::to_value(grants).map_err(AppError::from)
        }
        RequestCommand::ShowFence { sheep } => {
            let bot = state.bot(&sheep).ok_or_else(|| AppError::not_found("ovelha"))?;
            serde_json::to_value(bot).map_err(AppError::from)
        }
        RequestCommand::Bell { enabled: None } => {
            serde_json::to_value(state.settings).map_err(AppError::from)
        }
        RequestCommand::RoutineRuns { routine } => {
            let routine = state
                .routines
                .get(&routine)
                .or_else(|| state.routines.values().find(|item| item.name == routine))
                .ok_or_else(|| AppError::not_found("rotina"))?;
            let runs: Vec<_> = state
                .routine_runs
                .values()
                .filter(|run| run.routine_id == routine.id)
                .collect();
            Ok(serde_json::json!({ "routine": routine, "runs": runs }))
        }
        _ => Err(AppError::usage("comando não é uma leitura local")),
    }
}

async fn mutate(
    ctx: &Arc<AppContext>,
    cli: &Cli,
    command: RequestCommand,
    human: Option<String>,
) -> Result<serde_json::Value, AppError> {
    let client = client(ctx)?;
    let idempotency_key = cli
        .global
        .idempotency_key
        .clone()
        .unwrap_or_else(new_id);
    let value = client.request(command, Some(idempotency_key)).await?;
    ctx.output.success(&value, human)?;
    Ok(value)
}

fn read_task(file: &str) -> Result<String, AppError> {
    if file == "-" {
        use std::io::Read;
        if std::io::stdin().is_terminal() {
            return Err(AppError::usage("stdin requer pipe ou --file"));
        }
        let mut text = String::new();
        std::io::stdin().read_to_string(&mut text).map_err(|_| {
            AppError::usage("stdin de tarefa precisa ser UTF-8")
        })?;
        return validate_task(text);
    }
    let text = std::fs::read_to_string(file).map_err(|_| {
        AppError::not_found("arquivo de tarefa")
    })?;
    validate_task(text)
}

fn validate_task(text: String) -> Result<String, AppError> {
    if text.len() > MAX_TASK_BYTES {
        return Err(AppError::usage("tarefa excede 1 MiB"));
    }
    if text.trim().is_empty() {
        return Err(AppError::usage("tarefa não pode ser vazia"));
    }
    Ok(text)
}

fn wait_exit(data: &serde_json::Value) -> ExitCode {
    let status = data
        .get("run")
        .and_then(|run| run.get("observed"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("unknown");
    if matches!(status, "waiting_gate" | "waiting_input") {
        ExitCode::from(3)
    } else if matches!(status, "accepted") {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(4)
    }
}

fn exit_after_value(value: &serde_json::Value) -> ExitCode {
    if value.get("run_id").is_some() || value.get("accepted").is_some() {
        ExitCode::SUCCESS
    } else {
        ExitCode::SUCCESS
    }
}

fn render_doctor(report: &process::DoctorReport) -> String {
    let status = |value: &process::HealthStatus| match value {
        process::HealthStatus::Ok => "ok",
        process::HealthStatus::Degraded => "degradado",
        process::HealthStatus::Failed => "falha",
        process::HealthStatus::Missing => "ausente",
    };
    format!(
        "🐑 sheep doctor\n  binário:      {} v{}\n  config:       {}\n  estado:       {}\n  sqlite:       {}\n  herdr-core:   {}\n  coordenador:  {}\n  isolamento:   {}",
        report.binary,
        report.version,
        status(&report.config),
        status(&report.state),
        report.sqlite_version,
        report.herdr_version,
        status(&report.coordinator),
        report.isolation,
    )
}

fn finish(output: &Output, error: AppError) -> ExitCode {
    let code = error.exit_code();
    if let Err(print_error) = output.error(&error) {
        eprintln!("erro ao imprimir diagnóstico: {print_error}");
    }
    code
}
