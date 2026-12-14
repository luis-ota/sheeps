//! HTTP server (`sheeps serve` / `sheeps server`), `sheeps automation`, and `sheeps send`.

use std::io::IsTerminal;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use clap::{Args, Subcommand};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sheeps_core::ports::RuntimePort;
use sheeps_core::secret::SecretValue;
use sheeps_herdr::{HerdrClient, HerdrConfig, HerdrCoreRuntimePort};
use sheeps_server::store::queue::{EnqueueOutcome, NewWorkItem};
use sheeps_server::store::wake::{self, EventInput};
use sheeps_server::{
    AutomationConfig, AutomationRegistry, DisabledRuntime, HookRegistry, ListenerPolicy,
    RuntimePortInvoker, ServerConfig, ServerState, ServerStore, SheepRegistry, StoreCoordinator,
    TokenRegistry, crypto, serve_with_shutdown, worker,
};

use crate::service::AppContext;

#[derive(Debug, Args)]
#[command(about = "start the sheeps HTTP edge and autonomy worker")]
pub struct ServeArgs {
    /// socket address to bind (defaults to 127.0.0.1:7742)
    #[arg(long, default_value = "127.0.0.1:7742")]
    pub listen: String,
    /// operator bearer token required for non-loopback binds (or set SHEEPS_OPERATOR_TOKEN)
    #[arg(long)]
    pub operator_token: Option<String>,
    /// enable loopback human approval routes
    #[arg(long)]
    pub allow_local_approvals: bool,
    /// autonomy worker tick interval in milliseconds
    #[arg(long, default_value_t = 1000)]
    pub tick_ms: u64,
    /// run without connecting to herdr-core (worker leaves queue untouched)
    #[arg(long)]
    pub no_runtime: bool,
}

#[derive(Debug, Args)]
#[command(about = "manage automations, webhook deliveries, and signatures")]
pub struct AutomationCommand {
    #[command(subcommand)]
    pub action: AutomationAction,
}

#[derive(Debug, Subcommand)]
pub enum AutomationAction {
    /// list configured automations
    Ls {
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// show details for one automation
    Show {
        /// automation id
        id: String,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// register a new automation
    Add {
        /// automation id
        id: String,
        /// target sheep/bot name
        #[arg(long)]
        sheep: String,
        /// prompt template
        #[arg(long)]
        prompt: String,
        /// workspace id
        #[arg(long, default_value = "default")]
        workspace: String,
        /// optional webhook id
        #[arg(long)]
        hook: Option<String>,
        /// optional webhook event filter
        #[arg(long)]
        event: Option<String>,
        /// require human approval before executing
        #[arg(long)]
        requires_approval: bool,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// pause an automation
    Pause {
        /// automation id
        id: String,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// resume a paused automation
    Resume {
        /// automation id
        id: String,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// dry-run validate an automation
    Test {
        /// automation id
        id: String,
        /// optional JSON payload
        #[arg(long, default_value = "{}")]
        payload: String,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// enqueue an immediate manual run for an automation
    Run {
        /// automation id
        id: String,
        /// override task prompt
        #[arg(long)]
        task: Option<String>,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// list recorded webhook deliveries
    Deliveries {
        /// filter by hook id
        #[arg(long)]
        hook: Option<String>,
        /// max rows to return
        #[arg(long, default_value_t = 50)]
        limit: u32,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// show recent automation audit logs
    Logs {
        /// max rows to return
        #[arg(long, default_value_t = 50)]
        limit: u32,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// replay a recorded webhook delivery into the work queue
    Replay {
        /// delivery id
        delivery_id: String,
        /// automation id to target
        #[arg(long)]
        automation: String,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// rotate the secret reference associated with an automation
    RotateSecret {
        /// automation id
        id: String,
        /// new secret reference name
        #[arg(long)]
        secret_ref: Option<String>,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// remove an automation
    Rm {
        /// automation id
        id: String,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// sign a webhook envelope using v2 HMAC-SHA-256
    Sign {
        /// hmac secret
        #[arg(long)]
        secret: String,
        /// unix timestamp in seconds
        #[arg(long)]
        timestamp: i64,
        /// event name
        #[arg(long)]
        event: String,
        /// idempotency key
        #[arg(long)]
        key: String,
        /// raw request body
        #[arg(long)]
        body: String,
    },
    /// verify a v2 HMAC-SHA-256 webhook signature
    Verify {
        /// hmac secret
        #[arg(long)]
        secret: String,
        /// unix timestamp in seconds
        #[arg(long)]
        timestamp: i64,
        /// event name
        #[arg(long)]
        event: String,
        /// idempotency key
        #[arg(long)]
        key: String,
        /// raw request body
        #[arg(long)]
        body: String,
        /// signature hex (with or without v2= prefix)
        #[arg(long)]
        signature: String,
    },
}

#[derive(Debug, Args)]
#[command(about = "publish a wake event into the durable automation event log")]
pub struct SendArgs {
    /// workspace id
    #[arg(long, default_value = "default")]
    pub workspace: String,
    /// event kind
    #[arg(long)]
    pub kind: String,
    /// aggregate id
    #[arg(long)]
    pub aggregate: String,
    /// json payload
    #[arg(long, default_value = "{}")]
    pub payload: String,
    /// emit json output
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredAutomation {
    id: String,
    workspace_id: String,
    sheep: String,
    prompt_template: String,
    hook_id: Option<String>,
    event: Option<String>,
    secret_ref: Option<String>,
    paused: bool,
    requires_approval: bool,
    created_at_ms: i64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct AutomationFile {
    automations: Vec<StoredAutomation>,
}

fn automations_path(ctx: &AppContext) -> PathBuf {
    ctx.state_path.with_file_name("automations.json")
}

fn load_automations(path: &Path) -> Result<AutomationFile, String> {
    if !path.exists() {
        return Ok(AutomationFile::default());
    }
    let raw = std::fs::read_to_string(path)
        .map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    serde_json::from_str(&raw).map_err(|e| format!("invalid {}: {e}", path.display()))
}

fn save_automations(path: &Path, file: &AutomationFile) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
    }
    let body = serde_json::to_string_pretty(file).map_err(|e| e.to_string())?;
    std::fs::write(path, body).map_err(|e| format!("failed to write {}: {e}", path.display()))
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

pub async fn run_serve(args: ServeArgs) -> Result<(), String> {
    let addr: SocketAddr = args
        .listen
        .parse()
        .map_err(|e| format!("invalid listen address '{}': {e}", args.listen))?;

    let operator_token = args
        .operator_token
        .or_else(|| std::env::var("SHEEPS_OPERATOR_TOKEN").ok());
    let policy = match operator_token {
        Some(token) if !token.trim().is_empty() => {
            ListenerPolicy::OperatorToken(SecretValue::new(token))
        }
        _ => ListenerPolicy::LoopbackOnly,
    };

    if !addr.ip().is_loopback() && matches!(policy, ListenerPolicy::LoopbackOnly) {
        return Err(
            "non-loopback listener requires --operator-token or SHEEPS_OPERATOR_TOKEN".to_owned(),
        );
    }

    let ctx = AppContext::default();
    let automations_file = load_automations(&automations_path(&ctx))?;
    let mut automation_registry = AutomationRegistry::new();
    for item in automations_file
        .automations
        .into_iter()
        .filter(|a| !a.paused)
    {
        let mut cfg =
            AutomationConfig::new(item.id, item.workspace_id, item.sheep, item.prompt_template);
        if let (Some(hook), Some(event)) = (item.hook_id, item.event) {
            cfg = cfg.on_webhook(hook, event);
        }
        if item.requires_approval {
            cfg = cfg.requiring_approval();
        }
        let _ = automation_registry.add(cfg);
    }

    let store = ctx.open_store().map_err(|e| e.to_string())?;
    let server_store = ServerStore::from_backend(Box::new(store));
    let mut config = ServerConfig::default();
    config.allow_local_approvals = args.allow_local_approvals;

    let state = Arc::new(ServerState::new(
        server_store,
        HookRegistry::new(),
        TokenRegistry::new(),
        automation_registry,
        SheepRegistry::new(),
        config,
    ));

    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .map_err(|e| format!("failed to bind {addr}: {e}"))?;
    let bound_addr = listener.local_addr().map_err(|e| e.to_string())?;
    println!("sheeps server listening on http://{bound_addr}");

    // Embedded accounts coordinator handle
    let coordinator_handle = crate::accounts::CoordinatorHandle::start(5_000);

    let (tick_stop_tx, mut tick_stop_rx) = tokio::sync::oneshot::channel::<()>();
    let tick_state = Arc::clone(&state);
    let tick_interval = Duration::from_millis(args.tick_ms.max(100));
    let no_runtime = args.no_runtime;
    let tick_task = tokio::spawn(async move {
        let mut interval = tokio::time::interval(tick_interval);
        loop {
            tokio::select! {
                _ = &mut tick_stop_rx => break,
                _ = interval.tick() => {
                    let s = Arc::clone(&tick_state);
                    let _ = tokio::task::spawn_blocking(move || {
                        if no_runtime {
                            let _ = worker::tick(&s, &DisabledRuntime, now_ms());
                        } else {
                            let client = Arc::new(HerdrClient::new(HerdrConfig::default()));
                            match HerdrCoreRuntimePort::new(client) {
                                Ok(port) => {
                                    let invoker = RuntimePortInvoker::new(
                                        port,
                                        StoreCoordinator::new(&s),
                                    );
                                    let _ = worker::tick(&s, &invoker, now_ms());
                                }
                                Err(_) => {
                                    let _ = worker::tick(&s, &DisabledRuntime, now_ms());
                                }
                            }
                        }
                    })
                    .await;
                }
            }
        }
    });

    let shutdown = async {
        shutdown_signal().await;
    };

    let result = serve_with_shutdown(Arc::clone(&state), listener, policy, shutdown)
        .await
        .map_err(|e| e.to_string());

    let _ = tick_stop_tx.send(());
    let _ = tick_task.await;
    if let Ok(handle) = coordinator_handle {
        handle.stop();
    }

    result
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut sigterm = signal(SignalKind::terminate()).ok();
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = async {
                if let Some(ref mut s) = sigterm {
                    s.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

pub fn run_automation(command: AutomationCommand) -> Result<(), String> {
    let ctx = AppContext::default();
    let path = automations_path(&ctx);
    match command.action {
        AutomationAction::Ls { json } => {
            let file = load_automations(&path)?;
            if json || !std::io::stdout().is_terminal() {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&file).map_err(|e| e.to_string())?
                );
            } else if file.automations.is_empty() {
                println!("no automations configured.");
            } else {
                for a in file.automations {
                    println!(
                        "{}  sheep={}  workspace={}  paused={}  approval={}",
                        a.id, a.sheep, a.workspace_id, a.paused, a.requires_approval
                    );
                }
            }
            Ok(())
        }
        AutomationAction::Show { id, json } => {
            let file = load_automations(&path)?;
            let found = file
                .automations
                .into_iter()
                .find(|a| a.id == id)
                .ok_or_else(|| format!("automation '{id}' not found"))?;
            if json || !std::io::stdout().is_terminal() {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&found).map_err(|e| e.to_string())?
                );
            } else {
                println!(
                    "{}  sheep={}  workspace={}  paused={}  prompt={:?}",
                    found.id, found.sheep, found.workspace_id, found.paused, found.prompt_template
                );
            }
            Ok(())
        }
        AutomationAction::Add {
            id,
            sheep,
            prompt,
            workspace,
            hook,
            event,
            requires_approval,
            json,
        } => {
            let mut file = load_automations(&path)?;
            if file.automations.iter().any(|a| a.id == id) {
                return Err(format!("automation '{id}' already exists"));
            }
            let item = StoredAutomation {
                id,
                workspace_id: workspace,
                sheep,
                prompt_template: prompt,
                hook_id: hook,
                event,
                secret_ref: None,
                paused: false,
                requires_approval,
                created_at_ms: now_ms(),
            };
            file.automations.push(item.clone());
            save_automations(&path, &file)?;
            emit_json_or(json, &item, || format!("added automation {}", item.id))
        }
        AutomationAction::Pause { id, json } => set_paused(&path, &id, true, json),
        AutomationAction::Resume { id, json } => set_paused(&path, &id, false, json),
        AutomationAction::Test { id, payload, json } => {
            let file = load_automations(&path)?;
            let item = file
                .automations
                .into_iter()
                .find(|a| a.id == id)
                .ok_or_else(|| format!("automation '{id}' not found"))?;
            let parsed: serde_json::Value =
                serde_json::from_str(&payload).map_err(|e| format!("invalid payload JSON: {e}"))?;
            let depth_ok = sheeps_server::automation::json_depth_ok(&parsed, 16);
            emit_json_or(
                json,
                &json!({ "ok": depth_ok, "automation": item.id, "sheep": item.sheep }),
                || format!("automation {} valid (depth_ok={depth_ok})", item.id),
            )
        }
        AutomationAction::Run { id, task, json } => {
            let file = load_automations(&path)?;
            let item = file
                .automations
                .into_iter()
                .find(|a| a.id == id)
                .ok_or_else(|| format!("automation '{id}' not found"))?;
            let prompt = task.unwrap_or_else(|| item.prompt_template.clone());
            let store = ctx.open_store().map_err(|e| e.to_string())?;
            let mut server_store = ServerStore::from_backend(Box::new(store));
            let now = now_ms();
            let dedupe_key = format!("manual:{}", ulid::Ulid::new());
            let payload = json!({
                "sheep": item.sheep,
                "prompt_template": prompt,
            });
            let outcome = sheeps_server::store::queue::enqueue(
                &mut server_store,
                NewWorkItem {
                    workspace_id: &item.workspace_id,
                    automation_id: &item.id,
                    kind: "manual",
                    priority: 1,
                    dedupe_key: &dedupe_key,
                    available_at_ms: now,
                    start_deadline_at_ms: None,
                    deadline_at_ms: None,
                    max_attempts: 3,
                    payload: &payload,
                    now_ms: now,
                },
            )
            .map_err(|e| e.to_string())?;
            let work_id = outcome.id().to_owned();
            let enqueued = matches!(outcome, EnqueueOutcome::Created(_));
            emit_json_or(
                json,
                &json!({ "work_item_id": work_id, "enqueued": enqueued }),
                || format!("enqueued work item {work_id}"),
            )
        }
        AutomationAction::Deliveries { hook, limit, json } => {
            let store = ctx.open_store().map_err(|e| e.to_string())?;
            let mut stmt = store
                .connection()
                .prepare(
                    "SELECT delivery_id, hook_id, event_name, status, received_at_ms
                     FROM webhook_deliveries
                     WHERE (?1 IS NULL OR hook_id = ?1)
                     ORDER BY received_at_ms DESC
                     LIMIT ?2",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(rusqlite::params![hook, i64::from(limit)], |row| {
                    Ok(json!({
                        "delivery_id": row.get::<_, String>(0)?,
                        "hook_id": row.get::<_, String>(1)?,
                        "event_name": row.get::<_, String>(2)?,
                        "status": row.get::<_, String>(3)?,
                        "received_at_ms": row.get::<_, i64>(4)?,
                    }))
                })
                .map_err(|e| e.to_string())?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(|e| e.to_string())?;
            emit_json_or(json, &json!({ "deliveries": rows }), || {
                format!("{} deliveries", rows.len())
            })
        }
        AutomationAction::Logs { limit, json } => {
            let store = ctx.open_store().map_err(|e| e.to_string())?;
            let mut stmt = store
                .connection()
                .prepare(
                    "SELECT event_id, kind, actor_id, occurred_at_ms
                     FROM audit_events
                     ORDER BY occurred_at_ms DESC
                     LIMIT ?1",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([i64::from(limit)], |row| {
                    Ok(json!({
                        "event_id": row.get::<_, String>(0)?,
                        "kind": row.get::<_, String>(1)?,
                        "actor_id": row.get::<_, String>(2)?,
                        "occurred_at_ms": row.get::<_, i64>(3)?,
                    }))
                })
                .map_err(|e| e.to_string())?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(|e| e.to_string())?;
            emit_json_or(json, &json!({ "logs": rows }), || {
                format!("{} audit entries", rows.len())
            })
        }
        AutomationAction::Replay {
            delivery_id,
            automation,
            json,
        } => {
            let store = ctx.open_store().map_err(|e| e.to_string())?;
            let mut server_store = ServerStore::from_backend(Box::new(store));
            let delivery = sheeps_server::store::deliveries::get(&server_store, &delivery_id)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("delivery '{delivery_id}' not found"))?;
            let now = now_ms();
            let dedupe_key = format!("replay:{delivery_id}:{}", ulid::Ulid::new());
            let original_payload = match delivery.work_item_id.as_deref() {
                Some(wi_id) => sheeps_server::store::queue::get(&server_store, wi_id)
                    .map_err(|e| e.to_string())?
                    .map(|wi| wi.payload())
                    .transpose()
                    .map_err(|e| e.to_string())?,
                None => None,
            };
            let replay_payload = original_payload.unwrap_or_else(|| {
                json!({
                    "replay_delivery_id": delivery.delivery_id,
                    "hook_id": delivery.hook_id,
                    "event": delivery.event,
                    "idempotency_key": delivery.idempotency_key,
                    "body_sha256": delivery.body_sha256,
                })
            });
            let outcome = sheeps_server::store::queue::enqueue(
                &mut server_store,
                NewWorkItem {
                    workspace_id: &delivery.workspace_id,
                    automation_id: &automation,
                    kind: "webhook",
                    priority: 1,
                    dedupe_key: &dedupe_key,
                    available_at_ms: now,
                    start_deadline_at_ms: None,
                    deadline_at_ms: None,
                    max_attempts: 3,
                    payload: &replay_payload,
                    now_ms: now,
                },
            )
            .map_err(|e| e.to_string())?;
            let work_id = outcome.id().to_owned();
            emit_json_or(
                json,
                &json!({
                    "replayed": delivery_id,
                    "work_item_id": work_id,
                    "enqueued": matches!(outcome, EnqueueOutcome::Created(_)),
                }),
                || format!("replayed {delivery_id} as {work_id}"),
            )
        }
        AutomationAction::RotateSecret {
            id,
            secret_ref,
            json,
        } => {
            let mut file = load_automations(&path)?;
            let item = file
                .automations
                .iter_mut()
                .find(|a| a.id == id)
                .ok_or_else(|| format!("automation '{id}' not found"))?;
            let new_ref = secret_ref
                .unwrap_or_else(|| format!("secret://webhook_{}_{}", id, ulid::Ulid::new()));
            item.secret_ref = Some(new_ref.clone());
            save_automations(&path, &file)?;
            emit_json_or(json, &json!({ "id": id, "secret_ref": new_ref }), || {
                format!("rotated secret reference for {id} -> {new_ref}")
            })
        }
        AutomationAction::Rm { id, json } => {
            let mut file = load_automations(&path)?;
            let before = file.automations.len();
            file.automations.retain(|a| a.id != id);
            if file.automations.len() == before {
                return Err(format!("automation '{id}' not found"));
            }
            save_automations(&path, &file)?;
            emit_json_or(json, &json!({ "removed": id }), || format!("removed {id}"))
        }
        AutomationAction::Sign {
            secret,
            timestamp,
            event,
            key,
            body,
        } => {
            let sig = crypto::sign(secret.as_bytes(), timestamp, &event, &key, body.as_bytes())
                .map_err(|e| e.to_string())?;
            println!("v2={sig}");
            Ok(())
        }
        AutomationAction::Verify {
            secret,
            timestamp,
            event,
            key,
            body,
            signature,
        } => {
            let candidate = signature
                .strip_prefix("v2=")
                .unwrap_or(&signature)
                .to_owned();
            let valid = crypto::verify_any(
                secret.as_bytes(),
                timestamp,
                &event,
                &key,
                body.as_bytes(),
                &[candidate],
            );
            if valid {
                println!("valid");
                Ok(())
            } else {
                Err("invalid signature".to_owned())
            }
        }
    }
}

pub fn run_send(args: SendArgs) -> Result<(), String> {
    let parsed: serde_json::Value =
        serde_json::from_str(&args.payload).map_err(|e| format!("invalid payload JSON: {e}"))?;
    let ctx = AppContext::default();
    let store = ctx.open_store().map_err(|e| e.to_string())?;
    let mut server_store = ServerStore::from_backend(Box::new(store));
    let published = wake::publish(
        &mut server_store,
        EventInput {
            workspace_id: &args.workspace,
            kind: &args.kind,
            aggregate_id: &args.aggregate,
            payload: &parsed,
            occurred_at_ms: now_ms(),
        },
        &[],
    )
    .map_err(|e| e.to_string())?;
    emit_json_or(
        args.json,
        &json!({
            "event_id": published.event_id,
            "workspace_seq": published.workspace_seq,
        }),
        || {
            format!(
                "published {} (seq {})",
                published.event_id, published.workspace_seq
            )
        },
    )
}

fn set_paused(path: &Path, id: &str, paused: bool, json: bool) -> Result<(), String> {
    let mut file = load_automations(path)?;
    let item = file
        .automations
        .iter_mut()
        .find(|a| a.id == id)
        .ok_or_else(|| format!("automation '{id}' not found"))?;
    item.paused = paused;
    let updated = item.clone();
    save_automations(path, &file)?;
    emit_json_or(json, &updated, || {
        format!(
            "{} automation {}",
            if paused { "paused" } else { "resumed" },
            id
        )
    })
}

fn emit_json_or<T: Serialize>(
    json: bool,
    value: &T,
    human: impl FnOnce() -> String,
) -> Result<(), String> {
    if json || !std::io::stdout().is_terminal() {
        println!(
            "{}",
            serde_json::to_string_pretty(value).map_err(|e| e.to_string())?
        );
    } else {
        println!("{}", human());
    }
    Ok(())
}
