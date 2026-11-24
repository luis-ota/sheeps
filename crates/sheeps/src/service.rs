//! Loop do coordenador: actor single-writer, IPC, fila e outbox.
//!
//! Regras principais:
//! - decisões e transições só acontecem aqui;
//! - nenhuma mutação CLI escreve no store;
//! - efeitos externos vão pela outbox (at-least-once);
//! - timeout após envio vira `Ambiguous`, nunca retry cego;
//! - shutdown não mata agentes; eles são reconciliados no próximo `serve`.

use std::{
    collections::{BTreeMap, HashSet},
    process,
    sync::Arc,
    time::Duration,
};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixListener;
use tokio::sync::{mpsc, oneshot};

use crate::{
    approvals::{self, ApprovalScope},
    config::SheepsConfig,
    error::{AppError, ErrorCode},
    lifecycle,
    model::{
        Approval, ApprovalDraft, ApprovalStatus, Bot, FenceProfile, Lease, LeaseKind, OutboxItem,
        OutboxKind, OutboxState, QueueTask, Run, RunStatus, StateSnapshot, TaskPriority, TaskState,
        bot_id, new_id, run_id,
    },
    paths::Paths,
    protocol::{
        ApprovalScopeArg, AddRoutinePayload, HandoffPayload, NewBotPayload, Request,
        RequestCommand, Response, SendTaskPayload, PROTOCOL_VERSION, MAX_FRAME_BYTES,
    },
    queue,
    runtime::{RuntimeOutcome, RuntimePort, RuntimeRequest},
    state::StateStore,
    util::{hash_bytes, hash_json, now_ms},
};

const MAX_HANDOFF_DEPTH: u32 = 3;

pub struct Coordinator {
    state: StateSnapshot,
    store: Arc<dyn StateStore>,
    runtime: Arc<dyn RuntimePort>,
    config: SheepsConfig,
    in_flight: HashSet<String>,
    observing: HashSet<String>,
    stopping: bool,
}

enum ActorInput {
    Request {
        request: Request,
        reply: oneshot::Sender<Response>,
    },
    Tick,
    RuntimeFinished {
        outbox_id: String,
        outcome: RuntimeOutcome,
    },
    ObservationFinished {
        run_id: String,
        observation: Result<crate::runtime::Observation, AppError>,
    },
}

struct Envelope;

#[derive(Debug, Default)]
pub struct RuntimeJobs {
    pub effects: Vec<(String, RuntimeRequest)>,
    pub observations: Vec<String>,
}

impl Coordinator {
    pub fn new(
        store: Arc<dyn StateStore>,
        runtime: Arc<dyn RuntimePort>,
        config: SheepsConfig,
    ) -> Result<Self, AppError> {
        let state = store.load()?;
        Ok(Self {
            state,
            store,
            runtime,
            config,
            in_flight: HashSet::new(),
            observing: HashSet::new(),
            stopping: false,
        })
    }

    fn save(&self) -> Result<(), AppError> {
        self.store.save(&self.state)
    }

    fn now(&self) -> u64 {
        now_ms()
    }

    pub fn handle_request(&mut self, request: Request) -> Result<serde_json::Value, AppError> {
        request.validate()?;
        let request_hash = request.hash()?;
        let key = request
            .idempotency_key
            .clone()
            .unwrap_or_else(|| format!("read-{}", request.request_id));
        if let Some(receipt) = self.state.receipts.get(&key) {
            if receipt.request_hash != request_hash {
                return Err(AppError::conflict(
                    "idempotency_key já foi usada com outro payload",
                ));
            }
            return Ok(receipt.response.clone());
        }

        let command = request.command.clone();
        let response = self.apply(command)?;
        if request.is_mutation() {
            self.state.receipts.insert(
                key,
                crate::model::IdempotencyReceipt {
                    request_hash,
                    response: response.clone(),
                    created_at_ms: self.now(),
                },
            );
            self.save()?;
        }
        Ok(response)
    }

    fn apply(&mut self, command: RequestCommand) -> Result<serde_json::Value, AppError> {
        if self.stopping {
            return Err(AppError::new(
                ErrorCode::CoordinatorUnavailable,
                "coordenador está desligando e não aceita mutações",
            )
            .retryable(true));
        }
        let now = self.now();
        match command {
            RequestCommand::Health => Ok(serde_json::json!({
                "coordinator": true,
                "pid": process::id(),
                "herd": self.state.herd,
                "protocol": PROTOCOL_VERSION,
            })),
            RequestCommand::ListSheep { state, machine } => self.list_sheep(state, machine),
            RequestCommand::ReadSheep { sheep, run } => self.read_sheep(&sheep, run),
            RequestCommand::ReadResult {
                sheep,
                run,
                artifact,
            } => self.read_result(&sheep, run, artifact),
            RequestCommand::NewBot(payload) => self.new_bot(payload, now),
            RequestCommand::SendTask(payload) => self.send_task(payload, now),
            RequestCommand::Archive { sheep, yes } => self.archive(&sheep, yes, now),
            RequestCommand::Accept { run, note } => self.accept(&run, note.as_deref(), now),
            RequestCommand::Logs {
                sheep,
                run,
                since_ms,
            } => self.logs(&sheep, run, since_ms),
            RequestCommand::Stop { sheep, run, yes } => self.stop(&sheep, run, yes, now),
            RequestCommand::ListEvents { after, limit } => self.list_events(after, limit),
            RequestCommand::Handoff(payload) => self.handoff(payload, now),
            RequestCommand::ListApprovals { all, expired } => {
                self.list_approvals(all, expired, self.now())
            }
            RequestCommand::Approve { gate_id, scope } => {
                self.approve(&gate_id, scope, now)
            }
            RequestCommand::Deny {
                gate_id,
                reason,
            } => self.deny(&gate_id, &reason, now),
            RequestCommand::ShowFence { sheep } => self.show_fence(&sheep),
            RequestCommand::SetFence {
                sheep,
                profile,
                yes,
            } => self.set_fence(&sheep, profile, yes, now),
            RequestCommand::ListGrants { sheep } => self.list_grants(sheep),
            RequestCommand::RevokeGrant { id, yes } => self.revoke_grant(&id, yes, now),
            RequestCommand::ListTemplates => Ok(serde_json::to_value(
                self.state.templates.values().collect::<Vec<_>>(),
            )?),
            RequestCommand::ShowTemplate { name } => {
                serde_json::to_value(self.state.templates.get(&name).ok_or_else(|| {
                    AppError::not_found("template")
                        .with_hint("veja `sheep template ls`")
                })?)
                .map_err(AppError::from)
            }
            RequestCommand::AddTemplate {
                source,
                version,
            } => self.add_template(&source, version, now),
            RequestCommand::AddMachine {
                name,
                host,
                user,
                port,
                identity_file,
            } => self.add_machine(name, host, user, port, identity_file, now),
            RequestCommand::AddPasture { path, name } => {
                self.add_pasture(&path, name, now)
            }
            RequestCommand::ListRoutines => Ok(serde_json::to_value(
                self.state.routines.values().collect::<Vec<_>>(),
            )?),
            RequestCommand::RoutineRuns { routine } => self.routine_runs(&routine),
            RequestCommand::AddRoutine(payload) => self.add_routine(payload, now),
            RequestCommand::Bell { enabled } => self.bell(enabled, now),
        }
    }

    fn list_sheep(
        &self,
        state: Option<RunStatus>,
        machine: Option<String>,
    ) -> Result<serde_json::Value, AppError> {
        let sheep = self
            .state
            .bots
            .values()
            .filter(|bot| !bot.archived)
            .filter(|bot| machine.as_deref().is_none_or(|id| &bot.machine_id == id))
            .map(|bot| {
                let run = self.state.latest_run_for_bot(&bot.id);
                serde_json::json!({
                    "id": bot.id,
                    "name": bot.name,
                    "template": bot.template,
                    "fence": bot.fence,
                    "machine": bot.machine_id,
                    "run": run,
                    "task_state": run.and_then(|run| {
                        self.state.tasks.values().find(|task| task.run_id == run.id)
                    }.map(|task| task.state)),
                })
            })
            .filter(|value| {
                state.is_none_or(|wanted| {
                    value
                        .get("run")
                        .and_then(|run| run.get("observed"))
                        .and_then(serde_json::Value::as_str)
                        == Some(wanted.as_str())
                })
            })
            .collect::<Vec<_>>();
        let gates = self.pending_gates(self.now());
        Ok(serde_json::json!({
            "herd": self.state.herd,
            "sheep": sheep,
            "gates": gates,
        }))
    }

    fn read_sheep(&self, sheep: &str, run: Option<String>) -> Result<serde_json::Value, AppError> {
        let bot = self.state.bot(sheep).ok_or_else(|| AppError::not_found("ovelha"))?;
        let run = match run {
            Some(id) => self
                .state
                .run(&id)
                .ok_or_else(|| AppError::not_found("run"))?,
            None => self
                .state
                .latest_run_for_bot(&bot.id)
                .ok_or_else(|| AppError::not_found("run"))?,
        };
        let task = self
            .state
            .tasks
            .values()
            .find(|task| task.run_id == run.id);
        Ok(serde_json::json!({
            "bot": bot,
            "run": run,
            "task": task,
        }))
    }

    fn read_result(
        &self,
        sheep: &str,
        run: Option<String>,
        artifact: Option<String>,
    ) -> Result<serde_json::Value, AppError> {
        let bot = self.state.bot(sheep).ok_or_else(|| AppError::not_found("ovelha"))?;
        let run = match run {
            Some(id) => self
                .state
                .run(&id)
                .ok_or_else(|| AppError::not_found("run"))?,
            None => self
                .state
                .latest_run_for_bot(&bot.id)
                .ok_or_else(|| AppError::not_found("run"))?,
        };
        let artifacts: Vec<_> = self
            .state
            .artifacts
            .values()
            .filter(|item| item.run_id == run.id)
            .filter(|item| artifact.as_deref().is_none_or(|id| &item.id == id))
            .collect();
        Ok(serde_json::json!({
            "run": run,
            "artifacts": artifacts,
            "accepted": run.observed == RunStatus::Accepted,
        }))
    }

    fn resolve_pasture(&self, reference: &str) -> Result<&crate::model::Pasture, AppError> {
        self.state
            .pastures
            .get(reference)
            .or_else(|| {
                self.state
                    .pastures
                    .values()
                    .find(|pasture| pasture.name == reference)
            })
            .or_else(|| {
                std::fs::canonicalize(reference)
                    .ok()
                    .and_then(|path| {
                        let path = path.display().to_string();
                        self.state
                            .pastures
                            .values()
                            .find(|pasture| pasture.path == path)
                    })
            })
            .ok_or_else(|| AppError::not_found("pasto").with_hint("use `sheep pasture add`"))
    }

    fn resolve_machine(&self, reference: Option<&str>) -> Result<(String, String), AppError> {
        match reference {
            None | Some("local") => Ok(("local".to_owned(), "local".to_owned())),
            Some(reference) => {
                let machine = self
                    .state
                    .machines
                    .get(reference)
                    .or_else(|| {
                        self.state
                            .machines
                            .values()
                            .find(|machine| machine.name == reference)
                    })
                    .ok_or_else(|| AppError::not_found("máquina"))?;
                Ok((machine.id.clone(), machine.name.clone()))
            }
        }
    }

    fn create_run(
        &mut self,
        bot: &Bot,
        task: &str,
        parent_run: Option<&str>,
        priority: TaskPriority,
        now: u64,
    ) -> Result<String, AppError> {
        let id = run_id();
        let key = new_id();
        let config_hash = self.config.hash()?;
        let spec_hash = hash_json(&serde_json::json!({
            "task": task,
            "template": bot.template,
            "template_version": bot.template_version,
            "pasture": bot.pasture_id,
        }))?;
        let policy_hash = hash_json(&bot.fence)?;
        let run = Run {
            id: id.clone(),
            bot_id: bot.id.clone(),
            task: task.to_owned(),
            parent_run_id: parent_run.map(str::to_owned),
            attempt: 1,
            desired: RunStatus::Queued,
            observed: RunStatus::Queued,
            machine_id: bot.machine_id.clone(),
            terminal: None,
            spec_hash,
            policy_hash,
            config_hash,
            idempotency_key: key.clone(),
            created_at_ms: now,
            updated_at_ms: now,
            finished_at_ms: None,
            exit_code: None,
            error: None,
            next_action: Some("aguardar fila".to_owned()),
        };
        let queue_task = QueueTask {
            id: new_id(),
            run_id: id.clone(),
            bot_id: bot.id.clone(),
            workspace: format!("pasture/{}", bot.pasture_id),
            priority,
            state: TaskState::Created,
            attempts: 0,
            available_at_ms: now,
            last_error: None,
        };
        self.state.runs.insert(id.clone(), run);
        self.state.tasks.insert(queue_task.id.clone(), queue_task);
        self.state.event(
            "run_created",
            Some(&id),
            serde_json::json!({
                "bot_id": bot.id,
                "priority": priority,
                "idempotency_key": key,
            }),
            now,
        );
        Ok(id)
    }

    fn new_bot(&mut self, payload: NewBotPayload, now: u64) -> Result<serde_json::Value, AppError> {
        if payload.name.trim().is_empty() {
            return Err(AppError::usage("nome da ovelha não pode ser vazio"));
        }
        if self.state.bot(&payload.name).is_some() {
            return Err(AppError::conflict("já existe uma ovelha com este nome"));
        }
        let template = self
            .state
            .templates
            .get(&payload.template)
            .cloned()
            .ok_or_else(|| AppError::not_found("template"))?;
        let pasture = self.resolve_pasture(&payload.pasture).cloned()?;
        let (machine_id, _machine_name) = self.resolve_machine(payload.machine.as_deref())?;
        let fence = payload
            .fence
            .unwrap_or(template.fence);
        if fence.rank() > template.fence.rank() {
            return Err(AppError::policy(
                "cerca não pode ampliar o perfil do template",
            ));
        }
        let id = bot_id();
        let bot = Bot {
            id: id.clone(),
            name: payload.name.trim().to_owned(),
            template: template.name.clone(),
            template_version: template.version.clone(),
            pasture_id: pasture.id.clone(),
            machine_id: machine_id.clone(),
            fence,
            argv: self.config.herdr.agent_command.clone(),
            instructions: template.instructions.clone(),
            parent_bot_id: None,
            depth: 0,
            created_at_ms: now,
            archived: false,
        };
        self.state.bots.insert(id.clone(), bot.clone());
        self.state.event(
            "bot_created",
            None,
            serde_json::json!({ "bot_id": id, "template": bot.template }),
            now,
        );
        let run_id = self.create_run(&bot, payload.task.as_deref().unwrap_or_default(), None, TaskPriority::Human, now)?;
        Ok(serde_json::json!({ "bot_id": id, "run_id": run_id }))
    }

    fn send_task(&mut self, payload: SendTaskPayload, now: u64) -> Result<serde_json::Value, AppError> {
        if payload.task.trim().is_empty() {
            return Err(AppError::usage("tarefa não pode ser vazia"));
        }
        let bot = self
            .state
            .bot(&payload.sheep)
            .cloned()
            .ok_or_else(|| AppError::not_found("ovelha"))?;
        if self.state.active_run_for_bot(&bot.id).is_some() {
            if self.config.coordinator.queue_on_busy {
                let run_id = self.create_run(&bot, &payload.task, None, TaskPriority::Human, now)?;
                return Ok(serde_json::json!({
                    "run_id": run_id,
                    "queued": true,
                }));
            }
            return Err(AppError::conflict("ovelha já possui um run ativo"));
        }
        let run_id = self.create_run(&bot, &payload.task, None, TaskPriority::Human, now)?;
        Ok(serde_json::json!({ "run_id": run_id, "queued": false }))
    }

    fn archive(&mut self, sheep: &str, yes: bool, now: u64) -> Result<serde_json::Value, AppError> {
        let bot = self
            .state
            .bot(sheep)
            .cloned()
            .ok_or_else(|| AppError::not_found("ovelha"))?;
        if let Some(active) = self.state.active_run_for_bot(&bot.id).cloned() {
            if !yes {
                return Err(AppError::policy(
                    "arquivar exige cancelar o run ativo; repita com --yes",
                ));
            }
            self.request_stop_for_run(&active, now)?;
        }
        let mut tasks = Vec::new();
        for task in self.state.tasks.values_mut() {
            if task.bot_id == bot.id
                && matches!(task.state, TaskState::Created | TaskState::Retry)
            {
                task.state = TaskState::Cancelled;
                tasks.push(task.id.clone());
            }
        }
        self.state
            .bots
            .get_mut(&bot.id)
            .expect("bot existe")
            .archived = true;
        self.state.event(
            "bot_archived",
            None,
            serde_json::json!({ "bot_id": bot.id, "cancelled_tasks": tasks }),
            now,
        );
        Ok(serde_json::json!({ "bot_id": bot.id, "archived": true }))
    }

    fn accept(
        &mut self,
        run_reference: &str,
        note: Option<&str>,
        now: u64,
    ) -> Result<serde_json::Value, AppError> {
        let run = self
            .state
            .run(run_reference)
            .cloned()
            .ok_or_else(|| AppError::not_found("run"))?;
        if run.observed != RunStatus::Ready {
            return Err(AppError::policy(format!(
                "accept só é permitido de `ready`; run está em `{}`",
                run.observed.as_str()
            )));
        }
        self.transition(&run, RunStatus::Accepted, now)?;
        self.release_workspace(&run.id, now);
        self.state.event(
            "run_accepted",
            Some(&run.id),
            serde_json::json!({
                "accepted_by": local_identity(),
                "note": note,
            }),
            now,
        );
        Ok(serde_json::json!({ "run_id": run.id, "accepted": true }))
    }

    fn logs(
        &self,
        sheep: &str,
        run: Option<String>,
        since_ms: Option<u64>,
    ) -> Result<serde_json::Value, AppError> {
        let bot = self.state.bot(sheep).ok_or_else(|| AppError::not_found("ovelha"))?;
        let run = match run {
            Some(id) => self
                .state
                .run(&id)
                .ok_or_else(|| AppError::not_found("run"))?,
            None => self
                .state
                .latest_run_for_bot(&bot.id)
                .ok_or_else(|| AppError::not_found("run"))?,
        };
        let Some(terminal) = &run.terminal else {
            return Ok(serde_json::json!({ "run_id": run.id, "logs": "" }));
        };
        let text = self.runtime.read(terminal)?;
        let text = redact_text(&text);
        let _ = since_ms;
        Ok(serde_json::json!({ "run_id": run.id, "logs": text }))
    }

    fn stop(
        &mut self,
        sheep: &str,
        run: Option<String>,
        yes: bool,
        now: u64,
    ) -> Result<serde_json::Value, AppError> {
        let bot = self
            .state
            .bot(sheep)
            .cloned()
            .ok_or_else(|| AppError::not_found("ovelha"))?;
        let active = self.state.active_run_for_bot(&bot.id).cloned();
        let target = match run {
            Some(reference) => self
                .state
                .run(&reference)
                .cloned()
                .ok_or_else(|| AppError::not_found("run"))?,
            None => active.ok_or_else(|| AppError::not_found("run ativo"))?,
        };
        if !yes && !self.can_stop_without_confirmation(&target) {
            return Err(AppError::policy(
                "stop cancela trabalho em andamento; repita com --yes",
            ));
        }
        self.request_stop_for_run(&target, now)?;
        Ok(serde_json::json!({ "run_id": target.id, "cancelling": true }))
    }

    fn can_stop_without_confirmation(&self, run: &Run) -> bool {
        matches!(
            run.observed,
            RunStatus::Queued | RunStatus::Provisioning | RunStatus::Unknown
        )
    }

    fn request_stop_for_run(&mut self, run: &Run, now: u64) -> Result<(), AppError> {
        if run.observed.is_terminal() {
            return Ok(());
        }
        let pending_stop = self.state.outbox.values().any(|item| {
            item.run_id == run.id
                && item.kind == OutboxKind::StopTerminal
                && matches!(
                    item.state,
                    OutboxState::Pending | OutboxState::Active | OutboxState::Retry
                )
        });
        if pending_stop {
            return Ok(());
        }
        lifecycle::transition(run.observed, RunStatus::Cancelled)?;
        if let Some(task) = self
            .state
            .tasks
            .values_mut()
            .find(|task| task.run_id == run.id)
        {
            if task.state != TaskState::Completed {
                task.state = TaskState::Cancelled;
            }
        }
        if let Some(terminal) = run.terminal.clone() {
            let item = self.outbox_item(
                OutboxKind::StopTerminal,
                &run.id,
                None,
                serde_json::json!({ "terminal": terminal }),
                now,
            );
            self.state.outbox.insert(item.id.clone(), item);
        }
        self.state.event("stop_requested", Some(&run.id), serde_json::json!({}), now);
        Ok(())
    }

    fn list_events(
        &self,
        after: Option<String>,
        limit: Option<usize>,
    ) -> Result<serde_json::Value, AppError> {
        let limit = limit.unwrap_or(100).min(1_000);
        let mut events: Vec<_> = self
            .state
            .events
            .iter()
            .filter(|event| after.as_deref().is_none_or(|after| event.id > after))
            .cloned()
            .collect();
        events.sort_by(|a, b| a.id.cmp(&b.id));
        events.truncate(limit);
        serde_json::to_value(events).map_err(AppError::from)
    }

    fn handoff(
        &mut self,
        payload: HandoffPayload,
        now: u64,
    ) -> Result<serde_json::Value, AppError> {
        let parent_bot = self
            .state
            .bot(&payload.sheep)
            .cloned()
            .ok_or_else(|| AppError::not_found("ovelha"))?;
        let artifact = self
            .state
            .artifacts
            .values()
            .find(|artifact| artifact.id == payload.with || artifact.path == payload.with)
            .cloned()
            .ok_or_else(|| AppError::not_found("artefato"))?;
        let template = self
            .state
            .templates
            .get(&payload.to)
            .cloned()
            .ok_or_else(|| AppError::not_found("template"))?;
        if parent_bot.depth + 1 >= MAX_HANDOFF_DEPTH {
            return Err(AppError::policy(
                "profundidade máxima de delegação excedida",
            ));
        }
        let child_name = format!("{}-{}", parent_bot.name, template.name);
        if self.state.bot(&child_name).is_some() {
            return Err(AppError::conflict("ovelha filha já existe"));
        }
        let fence = template.fence;
        if fence.rank() > parent_bot.fence.rank() {
            return Err(AppError::policy("filho não pode ter cerca mais ampla"));
        }
        let id = bot_id();
        let bot = Bot {
            id: id.clone(),
            name: child_name,
            template: template.name.clone(),
            template_version: template.version.clone(),
            pasture_id: parent_bot.pasture_id.clone(),
            machine_id: parent_bot.machine_id.clone(),
            fence,
            argv: self.config.herdr.agent_command.clone(),
            instructions: template.instructions.clone(),
            parent_bot_id: Some(parent_bot.id.clone()),
            depth: parent_bot.depth + 1,
            created_at_ms: now,
            archived: false,
        };
        self.state.bots.insert(id.clone(), bot.clone());
        let task = payload
            .task
            .unwrap_or_else(|| format!("continuar a partir do artefato {}", artifact.id));
        let child_run = self.create_run(&bot, &task, None, TaskPriority::Human, now)?;
        self.state.event(
            "handoff_created",
            Some(&child_run),
            serde_json::json!({ "parent_bot": parent_bot.id, "artifact": artifact.id }),
            now,
        );
        Ok(serde_json::json!({ "bot_id": id, "run_id": child_run }))
    }

    fn pending_gates(&self, now: u64) -> Vec<&Approval> {
        let mut gates: Vec<_> = self
            .state
            .approvals
            .values()
            .filter(|gate| gate.status == ApprovalStatus::Pending)
            .collect();
        gates.sort_by(|a, b| a.expires_at_ms.cmp(&b.expires_at_ms).then(a.id.cmp(&b.id)));
        let _ = now;
        gates
    }

    fn list_approvals(
        &self,
        all: bool,
        expired: bool,
        now: u64,
    ) -> Result<serde_json::Value, AppError> {
        let gates: Vec<_> = self
            .state
            .approvals
            .values()
            .filter(|gate| {
                if all {
                    true
                } else if expired {
                    gate.status == ApprovalStatus::Expired
                } else {
                    gate.status == ApprovalStatus::Pending && gate.expires_at_ms > now
                }
            })
            .collect();
        Ok(serde_json::json!({ "gates": gates }))
    }

    fn approve(
        &mut self,
        gate_id: &str,
        scope: ApprovalScopeArg,
        now: u64,
    ) -> Result<serde_json::Value, AppError> {
        let scope = match scope {
            ApprovalScopeArg::Once => ApprovalScope::Once,
            ApprovalScopeArg::Run => ApprovalScope::Run,
        };
        let gate = self
            .state
            .approvals
            .get_mut(gate_id)
            .ok_or_else(|| AppError::not_found("gate"))?;
        let identity = local_identity();
        approvals::approve(gate, scope, &identity, now)?;
        let run_id = gate.run_id.clone();
        self.state.event(
            "approval_decided",
            Some(&run_id),
            serde_json::json!({ "gate_id": gate_id, "decision": "approved", "scope": scope }),
            now,
        );
        if let Some(run) = self.state.runs.get_mut(&run_id)
            && run.observed == RunStatus::WaitingApproval
        {
            lifecycle::transition(run.observed, RunStatus::Running)?;
            run.desired = RunStatus::Running;
            run.updated_at_ms = now;
        }
        Ok(serde_json::json!({ "gate_id": gate_id, "approved": true }))
    }

    fn deny(
        &mut self,
        gate_id: &str,
        reason: &str,
        now: u64,
    ) -> Result<serde_json::Value, AppError> {
        let gate = self
            .state
            .approvals
            .get_mut(gate_id)
            .ok_or_else(|| AppError::not_found("gate"))?;
        let run_id = gate.run_id.clone();
        let denial = serde_json::json!({ "reason": reason });
        approvals::deny(gate, &local_identity(), reason, now)?;
        self.state.event(
            "approval_denied",
            Some(&run_id),
            denial,
            now,
        );
        let run = self.state.runs.get(&run_id).cloned();
        if let Some(mut run) = run {
            if run.observed == RunStatus::WaitingApproval {
                self.transition(&run, RunStatus::Running, now)?;
                run.desired = RunStatus::Running;
                run.updated_at_ms = now;
            }
            if let Some(terminal) = run.terminal.clone() {
                let item = self.outbox_item(
                    OutboxKind::SendContext,
                    &run.id,
                    None,
                    serde_json::json!({
                        "terminal": terminal,
                        "input": format!("Gate recusado pelo pastor. Motivo: {reason}\n"),
                    }),
                    now,
                );
                self.state.outbox.insert(item.id.clone(), item);
            }
        }
        Ok(serde_json::json!({ "gate_id": gate_id, "denied": true }))
    }

    fn show_fence(&self, sheep: &str) -> Result<serde_json::Value, AppError> {
        let bot = self.state.bot(sheep).ok_or_else(|| AppError::not_found("ovelha"))?;
        serde_json::to_value(bot).map_err(AppError::from)
    }

    fn set_fence(
        &mut self,
        sheep: &str,
        profile: FenceProfile,
        yes: bool,
        now: u64,
    ) -> Result<serde_json::Value, AppError> {
        let bot = self
            .state
            .bot(sheep)
            .cloned()
            .ok_or_else(|| AppError::not_found("ovelha"))?;
        if profile.rank() > bot.fence.rank() && !yes {
            return Err(AppError::policy(
                "ampliar a cerca é destrutivo; repita com --yes",
            ));
        }
        let bot_id = bot.id.clone();
        let bot = self
            .state
            .bots
            .get_mut(&bot_id)
            .ok_or_else(|| AppError::not_found("ovelha"))?;
        bot.fence = profile;
        let bot_id = bot.id.clone();
        self.state.event(
            "fence_changed",
            None,
            serde_json::json!({ "bot_id": bot_id, "profile": profile }),
            now,
        );
        Ok(serde_json::json!({ "bot_id": bot_id, "fence": profile }))
    }

    fn list_grants(&self, sheep: Option<String>) -> Result<serde_json::Value, AppError> {
        let grants: Vec<_> = self
            .state
            .grants
            .values()
            .filter(|grant| {
                sheep
                    .as_deref()
                    .is_none_or(|sheep| self.state.bot(sheep).map(|bot| bot.id == grant.bot_id).unwrap_or(false))
            })
            .collect();
        serde_json::to_value(grants).map_err(AppError::from)
    }

    fn revoke_grant(&mut self, id: &str, yes: bool, now: u64) -> Result<serde_json::Value, AppError> {
        if !yes {
            return Err(AppError::policy("revogar grant é destrutivo; use --yes"));
        }
        let grant = self
            .state
            .grants
            .get_mut(id)
            .ok_or_else(|| AppError::not_found("grant"))?;
        grant.revoked_at_ms = Some(now);
        self.state.event("grant_revoked", None, serde_json::json!({ "grant": id }), now);
        Ok(serde_json::json!({ "grant_id": id, "revoked": true }))
    }

    fn add_template(
        &mut self,
        source: &str,
        version: Option<String>,
        now: u64,
    ) -> Result<serde_json::Value, AppError> {
        let path = std::path::Path::new(source);
        let (name, instructions, source_path) = if path.is_file() {
            let name = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .ok_or_else(|| AppError::usage("nome de template inválido"))?
                .to_owned();
            let contents = std::fs::read_to_string(path).map_err(|_| {
                AppError::new(ErrorCode::InvalidConfig, "template não pode ser lido")
            })?;
            if contents.len() > 1024 * 1024 {
                return Err(AppError::usage("template excede 1 MiB"));
            }
            (name, contents, Some(source.to_owned()))
        } else {
            if source.trim().is_empty() {
                return Err(AppError::usage("template precisa de nome ou caminho"));
            }
            (source.trim().to_owned(), String::new(), None)
        };
        if self
            .state
            .templates
            .values()
            .any(|template| template.name == name)
        {
            return Err(AppError::conflict("template já existe"));
        }
        let record = crate::model::TemplateRecord {
            name: name.clone(),
            version: version.unwrap_or_else(|| "local".to_owned()),
            tier: "local".to_owned(),
            fence: FenceProfile::Read,
            description: String::new(),
            instructions,
            source_path,
            installed_at_ms: now,
        };
        self.state.templates.insert(name.clone(), record);
        self.state
            .event("template_added", None, serde_json::json!({ "name": name }), now);
        Ok(serde_json::json!({ "name": name }))
    }

    fn add_machine(
        &mut self,
        name: String,
        host: String,
        user: Option<String>,
        port: u16,
        identity_file: Option<String>,
        now: u64,
    ) -> Result<serde_json::Value, AppError> {
        if name.trim().is_empty() || host.trim().is_empty() {
            return Err(AppError::usage("nome e host da máquina são obrigatórios"));
        }
        if self
            .state
            .machines
            .values()
            .any(|machine| machine.name == name)
        {
            return Err(AppError::conflict("máquina já existe"));
        }
        let id = new_id();
        self.state.machines.insert(
            id.clone(),
            crate::model::Machine {
                id: id.clone(),
                name,
                host,
                user,
                port,
                identity_file,
                created_at_ms: now,
            },
        );
        self.state.event("machine_added", None, serde_json::json!({ "id": id }), now);
        Ok(serde_json::json!({ "machine_id": id }))
    }

    fn add_pasture(
        &mut self,
        path: &str,
        name: Option<String>,
        now: u64,
    ) -> Result<serde_json::Value, AppError> {
        let resolved = std::fs::canonicalize(path).map_err(|_| {
            AppError::not_found("pasto").with_hint("informe um diretório existente")
        })?;
        if !resolved.is_dir() {
            return Err(AppError::usage("pasto precisa ser um diretório"));
        }
        let path_text = resolved.display().to_string();
        if self
            .state
            .pastures
            .values()
            .any(|pasture| pasture.path == path_text)
        {
            return Err(AppError::conflict("pasto já está registrado"));
        }
        let display_name = name
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| {
                resolved
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("pasto")
                    .to_owned()
            });
        if self
            .state
            .pastures
            .values()
            .any(|pasture| pasture.name == display_name)
        {
            return Err(AppError::conflict("nome do pasto já existe"));
        }
        let id = new_id();
        self.state.pastures.insert(
            id.clone(),
            crate::model::Pasture {
                id: id.clone(),
                name: display_name,
                path: path_text,
                created_at_ms: now,
            },
        );
        self.state.event("pasture_added", None, serde_json::json!({ "id": id }), now);
        Ok(serde_json::json!({ "pasture_id": id }))
    }

    fn routine_runs(&self, routine: &str) -> Result<serde_json::Value, AppError> {
        let routine = self
            .state
            .routines
            .get(routine)
            .or_else(|| {
                self.state
                    .routines
                    .values()
                    .find(|item| item.name == routine)
            })
            .ok_or_else(|| AppError::not_found("rotina"))?;
        let runs: Vec<_> = self
            .state
            .routine_runs
            .values()
            .filter(|run| run.routine_id == routine.id)
            .collect();
        Ok(serde_json::json!({ "routine": routine, "runs": runs }))
    }

    fn add_routine(
        &mut self,
        payload: AddRoutinePayload,
        now: u64,
    ) -> Result<serde_json::Value, AppError> {
        if payload.name.trim().is_empty()
            || payload.cron.trim().is_empty()
            || payload.timezone.trim().is_empty()
        {
            return Err(AppError::usage("rotina exige nome, cron e timezone"));
        }
        if payload.timezone != "UTC" {
            return Err(AppError::new(
                ErrorCode::NotImplemented,
                "apenas UTC está validado no MVP",
            ));
        }
        if self
            .state
            .routines
            .values()
            .any(|routine| routine.name == payload.name)
        {
            return Err(AppError::conflict("rotina já existe"));
        }
        let id = new_id();
        self.state.routines.insert(
            id.clone(),
            crate::model::Routine {
                id: id.clone(),
                name: payload.name,
                template: payload.from,
                cron: payload.cron,
                timezone: payload.timezone,
                task: payload.task.unwrap_or_default(),
                pasture_id: payload.pasture.unwrap_or_default(),
                machine_id: payload.machine.unwrap_or_else(|| "local".to_owned()),
                created_at_ms: now,
                last_run_at_ms: None,
                active_run_id: None,
            },
        );
        self.state.event("routine_added", None, serde_json::json!({ "id": id }), now);
        Ok(serde_json::json!({ "routine_id": id }))
    }

    fn bell(
        &mut self,
        enabled: Option<bool>,
        now: u64,
    ) -> Result<serde_json::Value, AppError> {
        let value = self.state.settings.bell;
        match enabled {
            None => Ok(serde_json::json!({ "bell": value })),
            Some(enabled) => {
                self.state.settings.bell = enabled;
                self.state.event("bell_changed", None, serde_json::json!({ "bell": enabled }), now);
                Ok(serde_json::json!({ "bell": enabled }))
            }
        }
    }

    fn transition(&mut self, run: &Run, to: RunStatus, now: u64) -> Result<(), AppError> {
        let from = run.observed;
        let id = run.id.clone();
        lifecycle::transition(from, to)?;
        let previous = from;
        let run = self
            .state
            .runs
            .get_mut(&id)
            .ok_or_else(|| AppError::not_found("run"))?;
        run.observed = to;
        if run.desired != RunStatus::Cancelled {
            run.desired = to;
        }
        run.updated_at_ms = now;
        if run.observed.is_terminal() {
            run.finished_at_ms = Some(now);
        }
        let attempt = run.attempt;
        self.state.event(
            "run_state_changed",
            Some(&id),
            serde_json::json!({
                "from": previous,
                "to": to,
                "attempt": attempt,
                "policy_version": self.config.schema_version,
            }),
            now,
        );
        Ok(())
    }

    fn outbox_item(
        &self,
        kind: OutboxKind,
        run_id: &str,
        task_id: Option<&str>,
        payload: serde_json::Value,
        now: u64,
    ) -> OutboxItem {
        let payload_hash = hash_json(&payload)
            .unwrap_or_else(|_| hash_bytes(kind.as_str().as_bytes()));
        OutboxItem {
            id: new_id(),
            kind,
            run_id: run_id.to_owned(),
            task_id: task_id.map(str::to_owned),
            state: OutboxState::Pending,
            payload,
            payload_hash,
            idempotency_key: new_id(),
            attempts: 0,
            available_at_ms: now,
            lease_until_ms: None,
            approval_id: None,
            receipt: None,
            last_error: None,
        }
    }

    /// Tick puro em relação a I/O: persiste e devolve efeitos a executar.
    pub fn tick(&mut self) -> Result<RuntimeJobs, AppError> {
        let now = self.now();
        let mut jobs = RuntimeJobs::default();
        self.expire_approvals(now)?;
        self.renew_leases(now);
        self.recover_expired(now)?;
        self.schedule_tasks(now)?;
        jobs.effects.extend(self.dispatch_outbox(now)?);
        jobs.observations.extend(self.start_observations(now)?);
        self.save()?;
        Ok(jobs)
    }

    fn expire_approvals(&mut self, now: u64) -> Result<(), AppError> {
        let mut expired = Vec::new();
        for gate in self.state.approvals.values_mut() {
            if approvals::expire(gate, now) {
                expired.push(gate.run_id.clone());
            }
        }
        for run_id in expired {
            if let Some(run) = self.state.runs.get_mut(&run_id) {
                if run.observed == RunStatus::WaitingApproval {
                    lifecycle::transition(run.observed, RunStatus::Unknown)?;
                    run.updated_at_ms = now;
                }
            }
            self.state.event(
                "approval_expired",
                Some(&run_id),
                serde_json::json!({}),
                now,
            );
        }
        Ok(())
    }

    fn renew_leases(&mut self, now: u64) {
        let active_owners: std::collections::HashSet<String> = self
            .state
            .tasks
            .values()
            .filter(|task| task.state == TaskState::Active)
            .map(|task| task.id.clone())
            .collect();
        let ttl = self.config.coordinator.lease_ttl_ms;
        for lease in self.state.leases.values_mut() {
            if lease.kind == LeaseKind::Workspace && active_owners.contains(&lease.owner) {
                lease.expires_at_ms = now.saturating_add(ttl);
            }
        }
    }

    fn recover_expired(&mut self, now: u64) -> Result<(), AppError> {
        let mut changes = Vec::new();
        for item in self.state.outbox.values_mut() {
            if item.state != OutboxState::Active {
                continue;
            }
            let expired = item
                .lease_until_ms
                .is_some_and(|lease| lease <= now);
            if !expired || self.in_flight.contains(&item.id) {
                continue;
            }
            let (state, message) = if item.kind == OutboxKind::StopTerminal
                || item.kind == OutboxKind::VerifyRun
            {
                (OutboxState::Retry, "lease expirou; efeito é idempotente".to_owned())
            } else {
                (OutboxState::Ambiguous, "lease expirou após possível envio".to_owned())
            };
            item.state = state;
            item.last_error = Some(message);
            changes.push(item.run_id.clone());
        }
        for run_id in changes {
            self.mark_run_unknown(&run_id, now);
        }
        Ok(())
    }

    fn schedule_tasks(&mut self, now: u64) -> Result<(), AppError> {
        let active = self
            .state
            .tasks
            .values()
            .filter(|task| task.state == TaskState::Active)
            .count();
        let slots = self.config.coordinator.max_concurrent_bots.saturating_sub(active);
        for task_id in queue::dispatchable(&self.state, now, slots) {
            let Some(task) = self.state.tasks.get(&task_id).cloned() else {
                continue;
            };
            self.state.leases.insert(
                format!("workspace/{}", task.workspace),
                Lease {
                    key: task.workspace.clone(),
                    kind: LeaseKind::Workspace,
                    owner: task.id.clone(),
                    expires_at_ms: now + self.config.coordinator.lease_ttl_ms,
                },
            );
            let task = self.state.tasks.get_mut(&task_id).ok_or_else(|| {
                AppError::new(ErrorCode::Internal, "task da fila desapareceu")
            })?;
            task.state = TaskState::Active;
            let task = self
                .state
                .tasks
                .get(&task_id)
                .cloned()
                .ok_or_else(|| AppError::new(ErrorCode::Internal, "task da fila desapareceu"))?;
            let run_id = task.run_id.clone();
            {
                let Some(run) = self.state.runs.get_mut(&run_id) else {
                    return Err(AppError::not_found("run da task"));
                };
                lifecycle::transition(run.observed, RunStatus::Provisioning)?;
                run.desired = RunStatus::Running;
                run.attempt = run.attempt.saturating_add(1);
                run.updated_at_ms = now;
            }
            let run = self.state.runs.get(&run_id).cloned().ok_or_else(|| {
                AppError::new(ErrorCode::Internal, "run da task desapareceu")
            })?;
            let bot = self.state.bots.get(&run.bot_id).cloned().ok_or_else(|| {
                AppError::new(ErrorCode::Internal, "bot do run desapareceu")
            })?;
            let item = self.outbox_item(
                OutboxKind::SpawnTerminal,
                &run.id,
                Some(&task.id),
                serde_json::json!({
                    "argv": bot.argv,
                    "bot_id": bot.id,
                    "run_id": run.id,
                    "machine_id": run.machine_id,
                    "labels": labels(&self.state.herd, &bot, &run),
                }),
                now,
            );
            self.state.outbox.insert(item.id.clone(), item);
            self.state.event("task_scheduled", Some(&run.id), serde_json::json!({ "task": task.id }), now);
        }
        Ok(())
    }

    fn dispatch_outbox(&mut self, now: u64) -> Result<Vec<(String, RuntimeRequest)>, AppError> {
        let mut candidates: Vec<_> = self
            .state
            .outbox
            .values()
            .filter(|item| {
                matches!(item.state, OutboxState::Pending | OutboxState::Retry)
                    && item.available_at_ms <= now
                    && !self.in_flight.contains(&item.id)
                    && queue::retry_allowed(
                        item.state == OutboxState::Retry,
                        item.attempts,
                        self.config.coordinator.max_retries,
                    )
            })
            .cloned()
            .collect();
        candidates.sort_by(|a, b| a.available_at_ms.cmp(&b.available_at_ms).then(a.id.cmp(&b.id)));

        let mut jobs = Vec::new();
        for mut item in candidates {
            let task = match item.task_id.as_deref() {
                Some(task_id) => match self.state.tasks.get(task_id) {
                    Some(task) if task.state == TaskState::Active => Some(task.clone()),
                    Some(_) => continue,
                    None => {
                        item.state = OutboxState::Failed;
                        item.last_error = Some("task associada não existe".to_owned());
                        self.state.outbox.insert(item.id.clone(), item);
                        continue;
                    }
                },
                None => None,
            };
            if let Some(approval_id) = item.approval_id.clone() {
                let Some(approval) = self.state.approvals.get(&approval_id).cloned() else {
                    item.state = OutboxState::Failed;
                    item.last_error = Some("gate associado não existe".to_owned());
                    self.state.outbox.insert(item.id.clone(), item);
                    continue;
                };
                if let Err(error) = approvals::authorize(&approval, &item.run_id, &item.payload_hash, now) {
                    item.state = OutboxState::Failed;
                    item.last_error = Some(error.message);
                    self.state.outbox.insert(item.id.clone(), item);
                    continue;
                }
                self.state
                    .approvals
                    .get_mut(&approval_id)
                    .ok_or_else(|| AppError::not_found("gate"))?
                    .consumed = true;
            }
            let request = match self.request_for(&item, task.as_ref()) {
                Ok(request) => request,
                Err(error) => {
                    item.state = OutboxState::Failed;
                    item.last_error = Some(error.message);
                    self.state.outbox.insert(item.id.clone(), item);
                    continue;
                }
            };
            let Some(stored) = self.state.outbox.get_mut(&item.id) else {
                continue;
            };
            stored.state = OutboxState::Active;
            stored.attempts = stored.attempts.saturating_add(1);
            stored.lease_until_ms = Some(now + self.config.coordinator.lease_ttl_ms);
            stored.last_error = None;
            self.in_flight.insert(item.id.clone());
            jobs.push((item.id.clone(), request));
        }
        Ok(jobs)
    }

    fn request_for(
        &self,
        item: &OutboxItem,
        task: Option<&QueueTask>,
    ) -> Result<RuntimeRequest, AppError> {
        match item.kind {
            OutboxKind::SpawnTerminal => {
                let task = task.ok_or_else(|| AppError::internal())?;
                let argv: Vec<String> = serde_json::from_value(
                    item.payload
                        .get("argv")
                        .cloned()
                        .unwrap_or(serde_json::json!([])),
                )
                .map_err(|_| AppError::internal())?;
                let bot_id = item
                    .payload
                    .get("bot_id")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or(&task.bot_id)
                    .to_owned();
                let machine_id = item
                    .payload
                    .get("machine_id")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("local")
                    .to_owned();
                Ok(RuntimeRequest::Spawn {
                    argv,
                    bot_id,
                    run_id: item.run_id.clone(),
                    machine_id,
                })
            }
            OutboxKind::SendTask | OutboxKind::SendContext | OutboxKind::ExecuteApprovedAction => {
                let terminal: crate::model::TerminalBinding = serde_json::from_value(
                    item.payload
                        .get("terminal")
                        .cloned()
                        .ok_or_else(|| AppError::internal())?,
                )
                .map_err(|_| AppError::internal())?;
                let input = item
                    .payload
                    .get("input")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                match item.kind {
                    OutboxKind::SendTask => Ok(RuntimeRequest::Send {
                        terminal,
                        input,
                        idempotency_key: item.idempotency_key.clone(),
                    }),
                    OutboxKind::SendContext => Ok(RuntimeRequest::SendContext { terminal, input }),
                    _ => Ok(RuntimeRequest::ExecuteApprovedAction {
                        terminal,
                        action: "structured_action".to_owned(),
                        arguments: Vec::new(),
                        idempotency_key: item.idempotency_key.clone(),
                    }),
                }
            }
            OutboxKind::StopTerminal => {
                let terminal: crate::model::TerminalBinding = serde_json::from_value(
                    item.payload
                        .get("terminal")
                        .cloned()
                        .ok_or_else(|| AppError::internal())?,
                )
                .map_err(|_| AppError::internal())?;
                Ok(RuntimeRequest::Stop { terminal })
            }
            OutboxKind::VerifyRun => {
                let run = self
                    .state
                    .run(&item.run_id)
                    .cloned()
                    .ok_or_else(|| AppError::not_found("run"))?;
                Ok(RuntimeRequest::Verify { run: Box::new(run) })
            }
        }
    }

    fn start_observations(&mut self, now: u64) -> Result<Vec<String>, AppError> {
        let mut jobs = Vec::new();
        for run in self.state.runs.values().filter(|run| run.observed == RunStatus::Running) {
            if run.terminal.is_none()
                || self.observing.contains(&run.id)
                || self.in_flight.contains(&run.id)
            {
                continue;
            }
            self.observing.insert(run.id.clone());
            jobs.push(run.id.clone());
        }
        let _ = now;
        Ok(jobs)
    }

    pub fn on_runtime_finished(
        &mut self,
        outbox_id: &str,
        outcome: RuntimeOutcome,
    ) -> Result<(), AppError> {
        self.in_flight.remove(outbox_id);
        let Some(item) = self.state.outbox.get(outbox_id).cloned() else {
            return Ok(());
        };
        let now = self.now();
        match outcome {
            RuntimeOutcome::Completed { receipt } => self.complete_outbox(&item, receipt, now)?,
            RuntimeOutcome::Retryable { message } => self.fail_outbox(&item, message, true, now)?,
            RuntimeOutcome::Ambiguous { message } => self.ambiguify(&item, message, now)?,
            RuntimeOutcome::Failed { message } => self.fail_outbox(&item, message, false, now)?,
        }
        self.save()
    }

    fn complete_outbox(
        &mut self,
        item: &OutboxItem,
        receipt: serde_json::Value,
        now: u64,
    ) -> Result<(), AppError> {
        let run_id = item.run_id.clone();
        match item.kind {
            OutboxKind::SpawnTerminal => {
                let core_id = receipt
                    .get("core_id")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("unknown")
                    .to_owned();
                let machine_id = receipt
                    .get("machine_id")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("local")
                    .to_owned();
                let terminal_id = receipt
                    .get("terminal_id")
                    .and_then(serde_json::Value::as_str)
                    .ok_or_else(|| AppError::internal())?
                    .to_owned();
                let mut labels = BTreeMap::new();
                if let Some(labels_value) = item.payload.get("labels").and_then(serde_json::Value::as_object) {
                    for (key, value) in labels_value {
                        if let Some(value) = value.as_str() {
                            labels.insert(key.clone(), value.to_owned());
                        }
                    }
                }
                let binding = crate::model::TerminalBinding {
                    core_id,
                    machine_id,
                    terminal_id,
                    labels,
                };
                if let Some(run) = self.state.runs.get_mut(&run_id) {
                    run.terminal = Some(binding);
                }
                self.transition_run(&run_id, RunStatus::Starting, now)?;
                let run = self
                    .state
                    .run(&run_id)
                    .cloned()
                    .ok_or_else(|| AppError::not_found("run"))?;
                let item = self.outbox_item(
                    OutboxKind::SendTask,
                    &run_id,
                    item.task_id.as_deref(),
                    serde_json::json!({
                        "terminal": run.terminal,
                        "input": run.task,
                    }),
                    now,
                );
                self.state.outbox.insert(item.id.clone(), item);
            }
            OutboxKind::SendTask => {
                self.transition_run(&run_id, RunStatus::Running, now)?;
            }
            OutboxKind::SendContext => {
                self.transition_run(&run_id, RunStatus::Running, now)?;
            }
            OutboxKind::StopTerminal => {
                self.transition_run(&run_id, RunStatus::Cancelled, now)?;
                if let Some(task_id) = &item.task_id
                    && let Some(task) = self.state.tasks.get_mut(task_id)
                {
                    task.state = TaskState::Cancelled;
                }
                self.release_workspace(&run_id, now);
            }
            OutboxKind::VerifyRun => {
                let verified = receipt
                    .get("verified")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false);
                if verified {
                    if let Some(run) = self.state.runs.get_mut(&run_id)
                        && run.observed == RunStatus::NeedsReview
                    {
                        lifecycle::transition(run.observed, RunStatus::Verifying)?;
                        run.observed = RunStatus::Verifying;
                        run.updated_at_ms = now;
                    }
                    self.transition_run(&run_id, RunStatus::Ready, now)?;
                    if let Some(task_id) = &item.task_id
                        && let Some(task) = self.state.tasks.get_mut(task_id)
                    {
                        task.state = TaskState::Completed;
                    }
                    self.release_workspace(&run_id, now);
                } else if let Some(run) = self.state.runs.get_mut(&run_id) {
                    run.observed = RunStatus::NeedsReview;
                    run.updated_at_ms = now;
                }
            }
            OutboxKind::ExecuteApprovedAction => {
                if let Some(approval_id) = &item.approval_id
                    && let Some(approval) = self.state.approvals.get_mut(approval_id)
                {
                    approvals::consume(approval, receipt.clone(), now);
                }
                self.transition_run(&run_id, RunStatus::Running, now)?;
            }
        }
        if let Some(stored) = self.state.outbox.get_mut(&outbox_id) {
            stored.state = OutboxState::Completed;
            stored.receipt = Some(receipt);
            stored.lease_until_ms = None;
        }
        Ok(())
    }

    fn fail_outbox(
        &mut self,
        item: &OutboxItem,
        message: String,
        transient: bool,
        now: u64,
    ) -> Result<(), AppError> {
        let attempts = item.attempts.saturating_add(1);
        let can_retry = queue::retry_allowed(
            transient,
            attempts,
            self.config.coordinator.max_retries,
        );
        if let Some(stored) = self.state.outbox.get_mut(&item.id) {
            stored.attempts = attempts;
            stored.last_error = Some(message);
            if can_retry {
                stored.state = OutboxState::Retry;
                stored.lease_until_ms = None;
                stored.available_at_ms = now + queue::backoff_ms(
                    attempts,
                    self.config.coordinator.retry_base_ms,
                    self.config.coordinator.retry_max_ms,
                    &item.id,
                );
                return Ok(());
            }
            stored.state = OutboxState::Failed;
            stored.lease_until_ms = None;
        }
        let run_id = item.run_id.clone();
        if let Some(run) = self.state.runs.get_mut(&run_id) {
            if !run.observed.is_terminal() {
                lifecycle::transition(run.observed, RunStatus::Failed)?;
                run.observed = RunStatus::Failed;
                run.error = Some("efeito do run falhou".to_owned());
                run.updated_at_ms = now;
            }
        }
        if let Some(task_id) = &item.task_id
            && let Some(task) = self.state.tasks.get_mut(task_id)
        {
            task.state = TaskState::Failed;
            task.last_error = Some("efeito falhou".to_owned());
        }
        self.release_workspace(&run_id, now);
        Ok(())
    }

    fn ambiguify(&mut self, item: &OutboxItem, message: String, now: u64) -> Result<(), AppError> {
        if let Some(stored) = self.state.outbox.get_mut(&item.id) {
            stored.state = OutboxState::Ambiguous;
            stored.last_error = Some(message);
            stored.lease_until_ms = None;
        }
        self.mark_run_unknown(&item.run_id, now);
        if let Some(task_id) = &item.task_id
            && let Some(task) = self.state.tasks.get_mut(task_id)
        {
            task.state = TaskState::Failed;
            task.last_error = Some("efeito ambíguo; inspeção humana".to_owned());
        }
        self.state.event(
            "outbox_ambiguous",
            Some(&item.run_id),
            serde_json::json!({ "outbox": item.id }),
            now,
        );
        Ok(())
    }

    fn mark_run_unknown(&mut self, run_id: &str, now: u64) {
        if let Some(run) = self.state.runs.get_mut(run_id) {
            if !run.observed.is_terminal() {
                let _ = lifecycle::transition(run.observed, RunStatus::Unknown);
                run.observed = RunStatus::Unknown;
                run.updated_at_ms = now;
            }
        }
        self.state
            .event("run_unknown", Some(run_id), serde_json::json!({}), now);
    }

    pub fn on_observation(
        &mut self,
        run_id: &str,
        observation: Result<crate::runtime::Observation, AppError>,
    ) -> Result<(), AppError> {
        self.observing.remove(run_id);
        let observation = match observation {
            Ok(observation) => observation,
            Err(error) => {
                self.mark_run_unknown(run_id, self.now());
                self.save()?;
                return Err(error);
            }
        };
        let now = self.now();
        let Some(run) = self.state.run(run_id).cloned() else {
            return Ok(());
        };
        if run.observed != RunStatus::Running {
            return Ok(());
        }
        if observation.runtime_status == "done" {
            self.transition_run(run_id, RunStatus::NeedsReview, now)?;
            let task_id = self
                .state
                .tasks
                .values()
                .find(|task| task.run_id == run.id)
                .map(|task| task.id.clone());
            let item = self.outbox_item(
                OutboxKind::VerifyRun,
                run_id,
                task_id.as_deref(),
                serde_json::json!({ "run_id": run_id }),
                now,
            );
            self.state.outbox.insert(item.id.clone(), item);
        } else if observation.verified {
            self.transition_run(run_id, RunStatus::NeedsReview, now)?;
        } else if let Some(draft) = observation.blocked {
            self.create_approval_from_observation(&run, draft, now)?;
        } else if observation.lost || observation.runtime_status == "error" {
            self.transition_run(run_id, RunStatus::Unknown, now)?;
        }
        self.state.event(
            "runtime_observed",
            Some(run_id),
            serde_json::json!({
                "runtime": observation.runtime_status,
                "idle_is_not_success": true,
            }),
            now,
        );
        self.save()
    }

    fn create_approval_from_observation(
        &mut self,
        run: &Run,
        draft: ApprovalDraft,
        now: u64,
    ) -> Result<(), AppError> {
        let bot = self
            .state
            .bots
            .get(&run.bot_id)
            .cloned()
            .ok_or_else(|| AppError::not_found("bot"))?;
        let gate = approvals::create(
            run,
            &bot,
            draft,
            &bot.id,
            format!("schema-{}", self.config.schema_version).as_str(),
            self.config.coordinator.approval_ttl_ms,
            now,
        )?;
        self.transition_run(&run.id, RunStatus::WaitingApproval, now)?;
        self.state.approvals.insert(gate.id.clone(), gate);
        Ok(())
    }

    fn transition_run(&mut self, run_id: &str, to: RunStatus, now: u64) -> Result<(), AppError> {
        let run = self
            .state
            .run(run_id)
            .cloned()
            .ok_or_else(|| AppError::not_found("run"))?;
        self.transition(&run, to, now)
    }

    fn release_workspace(&mut self, run_id: &str, now: u64) {
        let Some(run) = self.state.runs.get(run_id) else {
            return;
        };
        let task_id = self
            .state
            .tasks
            .values()
            .find(|task| task.run_id == run.id)
            .map(|task| task.id.clone());
        if let Some(task_id) = task_id {
            self.state.leases.retain(|_, lease| {
                !(lease.kind == LeaseKind::Workspace && lease.owner == task_id)
            });
        }
        let _ = now;
    }

    pub fn state(&self) -> &StateSnapshot {
        &self.state
    }

    pub fn shutdown(&mut self) {
        self.stopping = true;
        self.in_flight.clear();
        self.observing.clear();
        self.state.event(
            "coordinator_shutdown",
            None,
            serde_json::json!({ "agents_left_running": true }),
            self.now(),
        );
        let _ = self.save();
    }
}

async fn read_request_frame(
    stream: &mut tokio::net::UnixStream,
    timeout: Duration,
) -> Result<Request, AppError> {
    let deadline = tokio::time::Instant::now() + timeout;
    let mut buffer = [0_u8; 4096];
    let mut frame = Vec::new();
    loop {
        if frame.len() > MAX_FRAME_BYTES {
            return Err(AppError::new(
                ErrorCode::Internal,
                "requisição IPC excede o limite de tamanho",
            ));
        }
        let remaining = deadline
            .checked_duration_since(tokio::time::Instant::now())
            .unwrap_or_default();
        if remaining.is_zero() {
            return Err(AppError::new(ErrorCode::Timeout, "requisição IPC expirou"));
        }
        let read = tokio::time::timeout(remaining, stream.read(&mut buffer))
            .await
            .map_err(|_| AppError::new(ErrorCode::Timeout, "requisição IPC expirou"))?
            .map_err(|_| AppError::new(ErrorCode::Io, "conexão IPC falhou"))?;
        if read == 0 {
            return Err(AppError::new(
                ErrorCode::CoordinatorUnavailable,
                "cliente fechou a conexão",
            ));
        }
        frame.extend_from_slice(&buffer[..read]);
        if let Some(newline) = frame.iter().position(|byte| *byte == b'\n') {
            if newline > MAX_FRAME_BYTES {
                return Err(AppError::new(
                    ErrorCode::Internal,
                    "requisição IPC excede o limite de tamanho",
                ));
            }
            frame.truncate(newline);
            return serde_json::from_slice(&frame).map_err(|_| {
                AppError::new(ErrorCode::Usage, "requisição IPC inválida")
            });
        }
    }
}

async fn write_response_frame(
    stream: &mut tokio::net::UnixStream,
    response: &Response,
) -> Result<(), AppError> {
    let mut bytes = serde_json::to_vec(response).map_err(|_| AppError::internal())?;
    bytes.push(b'\n');
    stream.write_all(&bytes).await.map_err(|_| {
        AppError::new(ErrorCode::Io, "não foi possível responder ao cliente")
    })?;
    stream.flush().await.map_err(|_| {
        AppError::new(ErrorCode::Io, "não foi possível responder ao cliente")
    })
}

#[cfg(unix)]
fn prepare_socket(paths: &Paths) -> Result<UnixListener, AppError> {
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::fs::PermissionsExt;

    let socket_path = paths.socket_path();
    if socket_path.as_os_str().len() >= 104 {
        return Err(AppError::new(
            ErrorCode::InvalidConfig,
            "caminho do socket Unix excede o limite do sistema",
        ));
    }
    crate::state::set_private_dir(&paths.runtime_dir)?;
    if socket_path.exists() {
        let metadata = std::fs::metadata(&socket_path)?;
        let mode = metadata.permissions().mode();
        if metadata.file_type().is_socket()
            && metadata.uid() == crate::util::current_uid().unwrap_or(u32::MAX)
            && mode & 0o077 == 0
        {
            std::fs::remove_file(&socket_path)?;
        } else {
            return Err(AppError::new(
                ErrorCode::PermissionDenied,
                "endpoint IPC inválido ou inseguro; remova-o manualmente",
            ));
        }
    }
    let listener = UnixListener::bind(&socket_path)?;
    std::fs::set_permissions(&socket_path, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

#[cfg(not(unix))]
fn prepare_socket(_paths: &Paths) -> Result<UnixListener, AppError> {
    Err(AppError::new(
        ErrorCode::NotImplemented,
        "named pipes no Windows não estão no MVP",
    ))
}

pub async fn serve(
    store: Arc<dyn StateStore>,
    runtime: Arc<dyn RuntimePort>,
    config: SheepsConfig,
    paths: Paths,
) -> Result<(), AppError> {
    if cfg!(not(unix)) {
        return Err(AppError::new(
            ErrorCode::NotImplemented,
            "named pipes no Windows não estão no MVP",
        ));
    }
    let _state_lock = crate::lock::StateLock::acquire(&paths.lock_path())?;
    let mut coordinator = Coordinator::new(store.clone(), runtime.clone(), config.clone())?;
    let listener = prepare_socket(&paths)?;
    let (input_tx, mut input_rx) = mpsc::channel::<ActorInput>(128);
    let mut sigint = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())?;
    let mut sigterm =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let mut interval = tokio::time::interval(Duration::from_millis(
        config.coordinator.tick_interval_ms,
    ));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            _ = interval.tick() => {
                match coordinator.tick() {
                    Ok(jobs) => {
                        for (outbox_id, request) in jobs.effects {
                            let runtime = runtime.clone();
                            let input_tx = input_tx.clone();
                            tokio::spawn(async move {
                                let outcome = tokio::task::spawn_blocking(move || {
                                    runtime.execute(request)
                                })
                                .await
                                .unwrap_or(RuntimeOutcome::Failed {
                                    message: "tarefa de runtime cancelada".to_owned(),
                                });
                                let _ = input_tx
                                    .send(ActorInput::RuntimeFinished { outbox_id, outcome })
                                    .await;
                            });
                        }
                        for run_id in jobs.observations {
                            let runtime = runtime.clone();
                            let input_tx = input_tx.clone();
                            let run = coordinator.state().run(&run_id).cloned();
                            let Some(run) = run else { continue };
                            tokio::spawn(async move {
                                let observation = tokio::task::spawn_blocking(move || {
                                    runtime.observe(&run)
                                })
                                .await
                                .unwrap_or(Err(AppError::internal()));
                                let _ = input_tx
                                    .send(ActorInput::ObservationFinished { run_id, observation })
                                    .await;
                            });
                        }
                    }
                    Err(error) => {
                        tracing::error!(?error, "coordenador encerrado por falha de persistência");
                        return Err(error);
                    }
                }
            }
            result = listener.accept() => {
                let (mut stream, _addr) = result.map_err(|_| {
                    AppError::new(ErrorCode::CoordinatorUnavailable, "accept IPC falhou")
                        .retryable(true)
                })?;
                let input_tx = input_tx.clone();
                let timeout = Duration::from_millis(config.coordinator.request_timeout_ms);
                let runtime = runtime.clone();
                tokio::spawn(async move {
                    let result = async {
                        let mut request = read_request_frame(&mut stream, timeout).await?;
                        request.validate()?;
                        let request_id = request.request_id.clone();
                        if matches!(request.command, RequestCommand::Health) {
                            let capabilities = runtime.capabilities().ok();
                            return Ok(Response::ok(
                                request_id,
                                serde_json::json!({
                                    "coordinator": true,
                                    "pid": process::id(),
                                    "protocol": PROTOCOL_VERSION,
                                    "herdr_capabilities": capabilities,
                                }),
                            ));
                        }
                        let (reply_tx, reply_rx) = oneshot::channel();
                        input_tx
                            .send(ActorInput::Request { request, reply: reply_tx })
                            .await
                            .map_err(|_| {
                                AppError::new(ErrorCode::CoordinatorUnavailable, "coordenador parou")
                                    .with_request_id(request_id.clone())
                            })?;
                        reply_rx
                            .await
                            .map_err(|_| {
                                AppError::new(ErrorCode::CoordinatorUnavailable, "coordenador parou")
                                    .with_request_id(request_id.clone())
                            })?
                    };
                    let response = match result {
                        Ok(response) => response,
                        Err(mut error) => {
                            if error.request_id.is_none() {
                                error = error.with_request_id(new_id());
                            }
                            let request_id = error.request_id.clone().unwrap_or_else(new_id);
                            Response::error(request_id, error)
                        }
                    };
                    if let Err(error) = write_response_frame(&mut stream, &response).await {
                        tracing::debug!(?error, "falha ao responder cliente IPC");
                    }
                });
            }
            Some(input) = input_rx.recv() => {
                match input {
                    ActorInput::Request { request, reply } => {
                        let request_id = request.request_id.clone();
                        let result = coordinator.handle_request(request);
                        let _ = reply.send(match result {
                            Ok(data) => Response::ok(request_id, data),
                            Err(mut error) => {
                                if error.request_id.is_none() {
                                    error = error.with_request_id(request_id.clone());
                                }
                                Response::error(request_id, error)
                            }
                        });
                    }
                    ActorInput::Tick => {
                        if let Err(error) = coordinator.tick() {
                            return Err(error);
                        }
                    }
                    ActorInput::RuntimeFinished { outbox_id, outcome } => {
                        if let Err(error) = coordinator.on_runtime_finished(&outbox_id, outcome) {
                            return Err(error);
                        }
                    }
                    ActorInput::ObservationFinished { run_id, observation } => {
                        if let Err(error) = coordinator.on_observation(&run_id, observation) {
                            tracing::debug!(?error, "observação falhou");
                        }
                    }
                }
            }
            _ = sigint.recv() => break,
            _ = sigterm.recv() => break,
        }
    }

    coordinator.shutdown();
    cleanup_socket(&paths);
    Ok(())
}

#[cfg(unix)]
fn cleanup_socket(paths: &Paths) {
    let _ = std::fs::remove_file(paths.socket_path());
}

#[cfg(not(unix))]
fn cleanup_socket(_paths: &Paths) {}

fn labels(herd: &str, bot: &Bot, run: &Run) -> BTreeMap<String, String> {
    let mut labels = BTreeMap::new();
    labels.insert("sheeps".to_owned(), "true".to_owned());
    labels.insert("sheeps.herd".to_owned(), herd.to_owned());
    labels.insert("sheeps.bot".to_owned(), bot.id.clone());
    labels.insert("sheeps.run".to_owned(), run.id.clone());
    labels.insert("sheeps.attempt".to_owned(), run.attempt.to_string());
    labels
}

fn local_identity() -> String {
    format!(
        "uid:{}:cli:{}",
        crate::util::current_uid()
            .map(|uid| uid.to_string())
            .unwrap_or_else(|| "unknown".to_owned()),
        process::id()
    )
}

pub fn redact_text(text: &str) -> String {
    let mut redacted = text.replace("secret://", "secret://[redacted]");
    while let Some(start) = redacted.find("secret://[redacted]") {
        let after = start + "secret://[redacted]".len();
        let end = redacted[after..]
            .find(['\n', ' ', '\t'])
            .map(|index| after + index)
            .unwrap_or(redacted.len());
        redacted.replace_range(start..end, "secret://[REDACTED]");
    }
    redacted
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ExternalAction;
    use crate::runtime::FakeRuntime;
    use crate::state::MemoryStateStore;

    fn coordinator(runtime: &Arc<FakeRuntime>) -> Coordinator {
        let store = Arc::new(MemoryStateStore::default());
        let state = store.initialize("default").unwrap();
        store.save(&state).unwrap();
        let mut coordinator = Coordinator::new(
            store,
            runtime.clone(),
            SheepsConfig::default(),
        )
        .unwrap();
        coordinator.add_pasture(".", Some("repo".to_owned()), 1).unwrap();
        coordinator
    }

    fn payload() -> NewBotPayload {
        NewBotPayload {
            name: "fix".to_owned(),
            template: "fixer".to_owned(),
            pasture: "repo".to_owned(),
            machine: None,
            task: Some("corrigir".to_owned()),
            fence: None,
        }
    }

    #[test]
    fn fila_um_run_por_bot_e_lock_por_pasto() {
        let runtime = Arc::new(FakeRuntime::default());
        let mut coordinator = coordinator(&runtime);
        let first = coordinator.new_bot(payload(), 1).unwrap();
        let second = coordinator
            .new_bot(
                NewBotPayload {
                    name: "review".to_owned(),
                    template: "reviewer".to_owned(),
                    pasture: "repo".to_owned(),
                    machine: None,
                    task: Some("revisar".to_owned()),
                    fence: None,
                },
                2,
            )
            .unwrap();
        assert!(first.get("run_id").is_some());
        assert!(second.get("run_id").is_some());
        let jobs = coordinator.tick().unwrap();
        assert_eq!(jobs.effects.len(), 2);
        let active = coordinator
            .state()
            .tasks
            .values()
            .filter(|task| task.state == TaskState::Active)
            .count();
        assert_eq!(active, 2);
        assert_eq!(coordinator.state().leases.len(), 2);
    }

    #[test]
    fn done_nunca_vira_aceito_automaticamente() {
        let runtime = Arc::new(FakeRuntime::default());
        let mut coordinator = coordinator(&runtime);
        let response = coordinator.new_bot(payload(), 1).unwrap();
        let run_id = response["run_id"].as_str().unwrap().to_owned();
        let jobs = coordinator.tick().unwrap();
        for (id, request) in jobs {
            let outcome = runtime.execute(request);
            coordinator.on_runtime_finished(&id, outcome).unwrap();
        }
        assert_eq!(coordinator.state().run(&run_id).unwrap().observed, RunStatus::Running);
        runtime.push_observation(crate::runtime::Observation {
            runtime_status: "done".to_owned(),
            exit_code: None,
            blocked: None,
            verified: false,
            lost: false,
            evidence: Some("done".to_owned()),
        });
        let jobs = coordinator.start_observations(2).unwrap();
        assert_eq!(jobs.len(), 1);
        coordinator
            .on_observation(&run_id, Ok(crate::runtime::Observation {
                runtime_status: "done".to_owned(),
                exit_code: None,
                blocked: None,
                verified: false,
                lost: false,
                evidence: None,
            }))
            .unwrap();
        assert_eq!(coordinator.state().run(&run_id).unwrap().observed, RunStatus::NeedsReview);
        assert_ne!(coordinator.state().run(&run_id).unwrap().observed, RunStatus::Accepted);
    }

    #[test]
    fn timeout_apos_envio_vira_ambiguo_sem_retry() {
        let runtime = Arc::new(FakeRuntime::default());
        let mut coordinator = coordinator(&runtime);
        let response = coordinator.new_bot(payload(), 1).unwrap();
        let run_id = response["run_id"].as_str().unwrap().to_owned();
        let jobs = coordinator.tick().unwrap();
        for (id, request) in jobs {
            let outcome = runtime.execute(request);
            coordinator.on_runtime_finished(&id, outcome).unwrap();
        }
        let send_jobs = coordinator.tick().unwrap();
        assert_eq!(send_jobs.effects.len(), 1);
        let (outbox_id, _) = send_jobs.effects[0].clone();
        coordinator
            .on_runtime_finished(
                &outbox_id,
                RuntimeOutcome::Ambiguous {
                    message: "timeout após envio".to_owned(),
                },
            )
            .unwrap();
        let item = coordinator
            .state()
            .outbox
            .values()
            .find(|item| item.id == outbox_id)
            .unwrap();
        assert_eq!(item.state, OutboxState::Ambiguous);
        assert_eq!(coordinator.state().run(&run_id).unwrap().observed, RunStatus::Unknown);
        assert_eq!(runtime.counts().1, 1);
    }

    #[test]
    fn accept_somente_ready() {
        let runtime = Arc::new(FakeRuntime::default());
        let mut coordinator = coordinator(&runtime);
        let response = coordinator.new_bot(payload(), 1).unwrap();
        let run_id = response["run_id"].as_str().unwrap().to_owned();
        assert!(coordinator.accept(&run_id, 2).is_err());
        let run = coordinator.state().run(&run_id).unwrap().clone();
        coordinator.transition(&run, RunStatus::NeedsReview, 2).unwrap();
        let run = coordinator.state().run(&run_id).unwrap().clone();
        coordinator.transition(&run, RunStatus::Verifying, 3).unwrap();
        let run = coordinator.state().run(&run_id).unwrap().clone();
        coordinator.transition(&run, RunStatus::Ready, 4).unwrap();
        assert!(coordinator.accept(&run_id, 5).is_ok());
    }

    #[test]
    fn stop_e_idempotente_sem_retry() {
        let runtime = Arc::new(FakeRuntime::default());
        let mut coordinator = coordinator(&runtime);
        let response = coordinator.new_bot(payload(), 1).unwrap();
        let run_id = response["run_id"].as_str().unwrap().to_owned();
        let jobs = coordinator.tick().unwrap();
        for (id, request) in jobs {
            coordinator
                .on_runtime_finished(&id, runtime.execute(request))
                .unwrap();
        }
        let jobs = coordinator.tick().unwrap();
        for (id, request) in jobs {
            coordinator
                .on_runtime_finished(&id, runtime.execute(request))
                .unwrap();
        }
        let response = coordinator.stop("fix", None, true, 10).unwrap();
        assert_eq!(response["cancelling"], serde_json::json!(true));
        let before = coordinator.state().outbox.len();
        coordinator.stop("fix", None, true, 11).unwrap();
        assert!(coordinator.state().outbox.len() <= before + 1);
    }

    #[test]
    fn approvals_rejeitam_replay_e_expiracao() {
        let runtime = Arc::new(FakeRuntime::default());
        let mut coordinator = coordinator(&runtime);
        let response = coordinator.new_bot(payload(), 1).unwrap();
        let run_id = response["run_id"].as_str().unwrap().to_owned();
        let run = coordinator.state().run(&run_id).unwrap().clone();
        let bot = coordinator.state.bots.values().next().unwrap().clone();
        let gate = approvals::create(
            &run,
            &bot,
            ApprovalDraft {
                action: ExternalAction::GitPush,
                arguments: vec!["push".to_owned()],
                destination: "origin".to_owned(),
                payload: serde_json::json!({"branch": "fix"}),
                reason: "testes".to_owned(),
                impact: "publica".to_owned(),
                artifacts: vec![],
            },
            "bot",
            "schema-1",
            100,
            2,
        )
        .unwrap();
        let gate_id = gate.id.clone();
        coordinator.state.approvals.insert(gate_id.clone(), gate);
        coordinator.approve(&gate_id, ApprovalScopeArg::Once, 3).unwrap();
        assert!(coordinator.approve(&gate_id, ApprovalScopeArg::Once, 4).is_err());
        let mut gate = coordinator.state.approvals.get(&gate_id).unwrap().clone();
        assert!(approvals::expire(&mut gate, 103));
        coordinator.state.approvals.insert(gate_id.clone(), gate);
        assert!(coordinator.approve(&gate_id, ApprovalScopeArg::Once, 104).is_err());
    }

    #[test]
    fn redacao_nao_expoe_referencia_de_segredo() {
        let text = "token secret://OPENAI_API_KEY fim";
        assert!(redact_text(text).contains("secret://[REDACTED]"));
        assert!(!redact_text(text).contains("OPENAI_API_KEY"));
    }
}
