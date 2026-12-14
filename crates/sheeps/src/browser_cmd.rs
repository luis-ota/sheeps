//! Browser runtime and capability grant CLI (`sheeps browser`).

use std::collections::BTreeSet;
use std::io::IsTerminal;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use clap::{Args, Subcommand};
use serde_json::json;
use sheeps_browser::adapter::cli::SystemCommandRunner;
use sheeps_browser::detect::{PINNED_VERSION, probe_path};
use sheeps_browser::{
    ApprovalClass, ApprovalKey, BrowserGrant, BrowserRuntime, BrowserTool, CliBrowseAdapter,
    ContentTaint, LocalArtifacts, Origin, Principal, ProfileFiles, ProfileId, StoreAuditSink,
    StoreGrantRepository, SystemClock, ToolCall, UlidHandleGenerator,
};
use sheeps_core::ids::{BotId, RunId};
use sheeps_store::NewBrowserGrant;

use crate::service::AppContext;

#[derive(Debug, Args)]
#[command(about = "inspect browse runtime, profiles, grants, and invoke browser.* tools")]
pub struct BrowserCommand {
    #[command(subcommand)]
    pub action: BrowserAction,
}

#[derive(Debug, Subcommand)]
pub enum BrowserAction {
    /// check Browse binary availability and pinned version compatibility
    Status {
        /// path or name of the browse executable
        #[arg(long, default_value = "browse")]
        browse_bin: PathBuf,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// list persisted browser profile authentication states
    Profiles {
        /// filter by workspace id
        #[arg(long)]
        workspace: Option<String>,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// list active browser grants for a bot and workspace
    Grants {
        /// bot ULID
        #[arg(long)]
        bot: String,
        /// workspace id
        #[arg(long, default_value = "default")]
        workspace: String,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// create a persistent browser capability grant
    Grant {
        /// bot ULID
        #[arg(long)]
        bot: String,
        /// workspace id
        #[arg(long, default_value = "default")]
        workspace: String,
        /// comma-separated browser.* tools (e.g. browser.open,browser.read)
        #[arg(long, default_value = "browser.status,browser.open,browser.read")]
        tools: String,
        /// comma-separated allowed origins (e.g. https://example.com)
        #[arg(long, default_value = "")]
        origins: String,
        /// comma-separated allowed profile ids
        #[arg(long, default_value = "")]
        profiles: String,
        /// max approval class (a0, a1, a2, a3)
        #[arg(long, default_value = "a1")]
        max_class: String,
        /// permit authenticated sessions for this grant
        #[arg(long)]
        allow_auth: bool,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// revoke an existing browser capability grant
    Revoke {
        /// grant ULID
        grant_id: String,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// invoke a typed browser.* tool through BrowserRuntime
    Invoke {
        /// canonical browser.* tool name
        #[arg(long)]
        tool: String,
        /// json arguments object
        #[arg(long, default_value = "{}")]
        args: String,
        /// bot ULID (defaults to a fresh ULID)
        #[arg(long)]
        bot: Option<String>,
        /// run ULID (defaults to a fresh ULID)
        #[arg(long)]
        run: Option<String>,
        /// workspace id
        #[arg(long, default_value = "default")]
        workspace: String,
        /// browse binary path
        #[arg(long, default_value = "browse")]
        browse_bin: PathBuf,
        /// mark input content taint as authenticated (tests E_TAINTED_URL)
        #[arg(long)]
        tainted: bool,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// initiate a human authentication handoff for a persistent browser profile
    Handoff {
        /// profile id
        #[arg(long)]
        profile: String,
        /// bot ULID
        #[arg(long)]
        bot: String,
        /// run ULID (defaults to a fresh ULID)
        #[arg(long)]
        run: Option<String>,
        /// workspace id
        #[arg(long, default_value = "default")]
        workspace: String,
        /// browse binary path
        #[arg(long, default_value = "browse")]
        browse_bin: PathBuf,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

fn parse_bot_id(raw: &str) -> Result<BotId, String> {
    let ulid: ulid::Ulid = raw
        .parse()
        .map_err(|e| format!("invalid bot ULID '{raw}': {e}"))?;
    Ok(BotId::from_ulid(ulid))
}

fn parse_run_id(raw: &str) -> Result<RunId, String> {
    let ulid: ulid::Ulid = raw
        .parse()
        .map_err(|e| format!("invalid run ULID '{raw}': {e}"))?;
    Ok(RunId::from_ulid(ulid))
}

fn build_runtime(
    ctx: &AppContext,
    browse_bin: PathBuf,
) -> Result<(BrowserRuntime, Arc<Mutex<sheeps_store::Store>>), String> {
    let store = Arc::new(Mutex::new(ctx.open_store().map_err(|e| e.to_string())?));
    let approval_key = ApprovalKey::load_or_create(&store).map_err(|e| e.to_string())?;
    let state_root = ctx
        .state_path
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."));
    let artifacts = Box::new(LocalArtifacts::new(state_root.join("browser_artifacts")));
    let profiles = ProfileFiles::new(state_root.join("browser_profiles"));
    let audit_sink = Box::new(StoreAuditSink::new(Arc::clone(&store)));
    let grants = Arc::new(StoreGrantRepository::new(Arc::clone(&store)));
    let adapter = Box::new(CliBrowseAdapter::new(browse_bin, SystemCommandRunner));

    let runtime = BrowserRuntime::composition_ready(
        adapter,
        artifacts,
        Box::new(UlidHandleGenerator),
        Box::new(SystemClock),
        audit_sink,
        approval_key,
        profiles,
        grants,
    )
    .map_err(|e| e.to_string())?;
    Ok((runtime, store))
}

fn load_effective_grant(
    store: &sheeps_store::Store,
    workspace: &str,
    bot_id: BotId,
) -> Result<BrowserGrant, String> {
    let records = store
        .list_active_browser_grants(workspace, bot_id, now_ms())
        .map_err(|e| e.to_string())?;
    if let Some(rec) = records.into_iter().next() {
        let max_class = match rec.max_class {
            sheeps_store::BrowserApprovalClass::A0 => ApprovalClass::A0,
            sheeps_store::BrowserApprovalClass::A1 => ApprovalClass::A1,
            sheeps_store::BrowserApprovalClass::A2 => ApprovalClass::A2,
            sheeps_store::BrowserApprovalClass::A3 => ApprovalClass::A3,
        };
        let mut grant = BrowserGrant::empty()
            .max_class(max_class)
            .authenticated_sessions(rec.allow_authenticated_sessions);
        for t in rec.tools {
            if let Ok(parsed) = BrowserTool::parse(&t) {
                grant.tools.insert(parsed);
            }
        }
        for o in rec.origins {
            if let Ok(parsed) = Origin::parse(&o) {
                grant.origins.insert(parsed);
            }
        }
        for p in rec.profiles {
            if let Ok(parsed) = ProfileId::parse(&p) {
                grant.profiles.insert(parsed);
            }
        }
        grant.allow_new_origins = rec.allow_new_origins;
        grant.version = rec.version;
        Ok(grant)
    } else {
        Ok(BrowserGrant::empty()
            .tools([BrowserTool::Status])
            .max_class(ApprovalClass::A0))
    }
}

pub fn run(command: BrowserCommand) -> Result<(), String> {
    let ctx = AppContext::default();
    match command.action {
        BrowserAction::Status { browse_bin, json } => {
            let detected = probe_path(&browse_bin);
            if json || !std::io::stdout().is_terminal() {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "pinned_version": PINNED_VERSION,
                        "ready": detected.is_ready(),
                        "supported": detected.is_supported(),
                        "version": detected.version,
                        "program": browse_bin,
                    }))
                    .map_err(|e| e.to_string())?
                );
            } else {
                println!(
                    "browse: ready={} supported={} version={:?} (pinned {PINNED_VERSION})",
                    detected.is_ready(),
                    detected.is_supported(),
                    detected.version
                );
            }
            Ok(())
        }
        BrowserAction::Profiles { workspace, json } => {
            let profiles = if ctx.state_path.exists() {
                let store = ctx.open_store().map_err(|e| e.to_string())?;
                store
                    .list_browser_profile_auth(workspace.as_deref().unwrap_or("default"))
                    .map_err(|e| e.to_string())?
            } else {
                Vec::new()
            };
            if json || !std::io::stdout().is_terminal() {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({ "profiles": profiles }))
                        .map_err(|e| e.to_string())?
                );
            } else if profiles.is_empty() {
                println!("no browser profiles recorded.");
            } else {
                for p in profiles {
                    println!(
                        "{}  workspace={}  authenticated={}  data_class={}",
                        p.profile_id,
                        p.workspace_id,
                        p.authenticated,
                        p.data_class.word()
                    );
                }
            }
            Ok(())
        }
        BrowserAction::Grants {
            bot,
            workspace,
            json,
        } => {
            let bot_id = parse_bot_id(&bot)?;
            let store = ctx.open_store().map_err(|e| e.to_string())?;
            let grants = store
                .list_active_browser_grants(&workspace, bot_id, now_ms())
                .map_err(|e| e.to_string())?;
            if json || !std::io::stdout().is_terminal() {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({ "grants": grants }))
                        .map_err(|e| e.to_string())?
                );
            } else if grants.is_empty() {
                println!("no active browser grants.");
            } else {
                for g in grants {
                    println!(
                        "{}  max_class={}  tools={:?}  origins={:?}",
                        g.grant_id,
                        g.max_class.word(),
                        g.tools,
                        g.origins
                    );
                }
            }
            Ok(())
        }
        BrowserAction::Grant {
            bot,
            workspace,
            tools,
            origins,
            profiles,
            max_class,
            allow_auth,
            json,
        } => {
            let bot_id = parse_bot_id(&bot)?;
            let class = sheeps_store::BrowserApprovalClass::from_word(&max_class)
                .ok_or_else(|| format!("invalid max_class '{max_class}'; expected a0..a3"))?;
            let tools_set: BTreeSet<String> = tools
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect();
            let origins_set: BTreeSet<String> = origins
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect();
            let profiles_set: BTreeSet<String> = profiles
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect();
            let mut store = ctx.open_store().map_err(|e| e.to_string())?;
            let record = store
                .create_browser_grant(NewBrowserGrant {
                    grant_id: ulid::Ulid::new(),
                    workspace_id: workspace,
                    bot_id,
                    run_id: None,
                    tools: tools_set.into_iter().collect(),
                    max_class: class,
                    origins: origins_set.into_iter().collect(),
                    profiles: profiles_set.into_iter().collect(),
                    provider_clearance: sheeps_store::BrowserDataClass::Public,
                    allow_new_origins: false,
                    upload_clearance: sheeps_store::BrowserDataClass::Public,
                    upload_destinations: json!({}),
                    allow_authenticated_sessions: allow_auth,
                    version: 1,
                    issued_by: "cli-operator".to_owned(),
                    issued_at_ms: now_ms(),
                    expires_at_ms: None,
                })
                .map_err(|e| e.to_string())?;
            if json || !std::io::stdout().is_terminal() {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&record).map_err(|e| e.to_string())?
                );
            } else {
                println!("created browser grant {}", record.grant_id);
            }
            Ok(())
        }
        BrowserAction::Revoke { grant_id, json } => {
            let ulid: ulid::Ulid = grant_id
                .parse()
                .map_err(|e| format!("invalid grant ULID '{grant_id}': {e}"))?;
            let mut store = ctx.open_store().map_err(|e| e.to_string())?;
            let record = store
                .revoke_browser_grant(ulid, now_ms())
                .map_err(|e| e.to_string())?;
            if json || !std::io::stdout().is_terminal() {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&record).map_err(|e| e.to_string())?
                );
            } else {
                println!("revoked browser grant {}", record.grant_id);
            }
            Ok(())
        }
        BrowserAction::Invoke {
            tool,
            args,
            bot,
            run,
            workspace,
            browse_bin,
            tainted,
            json,
        } => {
            let bot_id = match bot {
                Some(b) => parse_bot_id(&b)?,
                None => BotId::from_ulid(ulid::Ulid::new()),
            };
            let run_id = match run {
                Some(r) => parse_run_id(&r)?,
                None => RunId::from_ulid(ulid::Ulid::new()),
            };
            let parsed_args: serde_json::Value =
                serde_json::from_str(&args).map_err(|e| format!("invalid --args JSON: {e}"))?;
            let (mut runtime, store) = build_runtime(&ctx, browse_bin)?;
            let grant = {
                let guard = store.lock().map_err(|_| "store lock poisoned".to_owned())?;
                load_effective_grant(&guard, &workspace, bot_id)?
            };
            let mut principal =
                Principal::new(bot_id, run_id, &workspace, grant).map_err(|e| e.to_string())?;
            if tainted {
                principal = principal.with_taint(ContentTaint::Authenticated);
            }
            let outcome = runtime
                .invoke(&principal, ToolCall::new(tool, parsed_args))
                .map_err(|e| e.to_string())?;
            emit_outcome(json, &outcome)
        }
        BrowserAction::Handoff {
            profile,
            bot,
            run,
            workspace,
            browse_bin,
            json,
        } => {
            let bot_id = parse_bot_id(&bot)?;
            let run_id = match run {
                Some(r) => parse_run_id(&r)?,
                None => RunId::from_ulid(ulid::Ulid::new()),
            };
            let (mut runtime, store) = build_runtime(&ctx, browse_bin)?;
            let grant = {
                let guard = store.lock().map_err(|_| "store lock poisoned".to_owned())?;
                load_effective_grant(&guard, &workspace, bot_id)?
            };
            let principal =
                Principal::new(bot_id, run_id, &workspace, grant).map_err(|e| e.to_string())?;
            let call = ToolCall::new("browser.handoff", json!({ "profile": profile }));
            let outcome = runtime
                .invoke(&principal, call)
                .map_err(|e| e.to_string())?;
            emit_outcome(json, &outcome)
        }
    }
}

fn emit_outcome(json: bool, outcome: &sheeps_browser::ToolOutcome) -> Result<(), String> {
    if json || !std::io::stdout().is_terminal() {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({ "outcome": format!("{outcome:?}") }))
                .map_err(|e| e.to_string())?
        );
    } else {
        println!("{outcome:?}");
    }
    Ok(())
}
