//! Public web and search tools CLI (`sheeps web`).

use std::io::IsTerminal;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use clap::{Args, Subcommand};
use serde_json::json;
use sheeps_core::hash::ContentHash;
use sheeps_core::ids::{BotId, RunId};
use sheeps_store::accounting::StoreAccounting;
use sheeps_web_tools::{
    ApprovalClass, LocalCellWiring, NotificationSink, Principal, RequestMeta, SearchGrant,
    SearchRegion, SearchTool, SqliteAuditLedger, SqliteSearchCacheStore, ToolCall, ToolResult,
    WebGrant, WebTool, WebToolsComposition, WebToolsSecrets,
};
use url::Url;

use crate::service::AppContext;

#[derive(Debug, Args)]
#[command(about = "inspect and invoke Exa search.* and Firecrawl Local web.* tools")]
pub struct WebCommand {
    #[command(subcommand)]
    pub action: WebAction,
}

#[derive(Debug, Subcommand)]
pub enum WebAction {
    /// check web-tools credentials, endpoints, egress cell, and audit ledger
    Status {
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// run a search.search query via Exa
    Search {
        /// search query
        query: String,
        /// workspace id
        #[arg(long, default_value = "default")]
        workspace: String,
        /// provider region (us or eu)
        #[arg(long, default_value = "us")]
        region: String,
        /// max results
        #[arg(long, default_value_t = 5)]
        limit: u32,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// fetch a single URL via Firecrawl Local web.fetch
    Fetch {
        /// target URL
        url: String,
        /// workspace id
        #[arg(long, default_value = "default")]
        workspace: String,
        /// allow plain HTTP for local/test origins
        #[arg(long)]
        allow_http: bool,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// crawl a URL via Firecrawl Local web.crawl
    Crawl {
        /// seed URL
        url: String,
        /// workspace id
        #[arg(long, default_value = "default")]
        workspace: String,
        /// max pages to crawl
        #[arg(long, default_value_t = 5)]
        max_pages: u32,
        /// allow plain HTTP for local/test origins
        #[arg(long)]
        allow_http: bool,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// inspect or verify the web-tools SQLite audit ledger
    Audit {
        /// verify the append-only hash chain
        #[arg(long)]
        verify: bool,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
}

struct CliNotificationSink;

#[async_trait]
impl NotificationSink for CliNotificationSink {
    async fn notify(&self, _key: &str, _message: &str) -> ToolResult<()> {
        Ok(())
    }
}

fn state_root(ctx: &AppContext) -> PathBuf {
    ctx.state_path
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."))
        .to_path_buf()
}

fn ensure_private_state_root(ctx: &AppContext) -> Result<PathBuf, String> {
    let root = state_root(ctx);
    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| e.to_string())?;
    }
    Ok(root)
}

fn audit_db_path(ctx: &AppContext) -> PathBuf {
    state_root(ctx).join("web_audit.sqlite3")
}

fn cache_db_path(ctx: &AppContext) -> PathBuf {
    state_root(ctx).join("web_cache.sqlite3")
}

fn wire_composition(
    ctx: &AppContext,
    workspace: &str,
    region: SearchRegion,
    origin: Option<String>,
    allow_http: bool,
) -> Result<(WebToolsComposition, Principal), String> {
    let secrets = WebToolsSecrets::from_environment().map_err(|e| e.to_string())?;
    let store = Arc::new(Mutex::new(ctx.open_store().map_err(|e| e.to_string())?));
    let accounting = Arc::new(StoreAccounting::new(store).map_err(|e| e.to_string())?);

    let bot_id = BotId::from_ulid(ulid::Ulid::new());
    let run_id = RunId::from_ulid(ulid::Ulid::new());

    let mut search_grant = SearchGrant::empty().tools([SearchTool::Query, SearchTool::Status]);
    search_grant.max_class = ApprovalClass::A1;
    search_grant.region = region;

    let mut web_grant =
        WebGrant::empty().tools([WebTool::Read, WebTool::CrawlStart, WebTool::CrawlStatus]);
    web_grant.max_class = ApprovalClass::A1;
    web_grant.allow_http = allow_http;
    if let Some(orig) = origin {
        web_grant = web_grant.allow_origin(orig);
    }

    let principal = Principal::new(bot_id, run_id, workspace)
        .map_err(|e| e.to_string())?
        .with_search_grant(search_grant.clone())
        .with_web_grant(web_grant.clone());

    let root = ensure_private_state_root(ctx)?;
    let firecrawl_endpoint =
        std::env::var("FIRECRAWL_ENDPOINT").unwrap_or_else(|_| "http://127.0.0.1:3002".to_owned());
    let exa_endpoint = std::env::var("EXA_ENDPOINT").ok();
    let netns = std::env::var("SHEEPS_WEB_NETNS").unwrap_or_else(|_| "sheeps-web".to_owned());
    let proxy_endpoint =
        std::env::var("SHEEPS_WEB_PROXY").unwrap_or_else(|_| "http://127.0.0.1:8888".to_owned());
    let netns_root = std::env::var_os("SHEEPS_WEB_NETNS_ROOT").map(PathBuf::from);
    let cell_digest = std::env::var("SHEEPS_WEB_CELL_DIGEST")
        .ok()
        .and_then(|s| ContentHash::from_hex(&s).ok())
        .unwrap_or_else(|| ContentHash::compute_bytes(b"sheeps-web-cell"));

    let wiring = LocalCellWiring {
        audit_path: audit_db_path(ctx),
        cache_path: cache_db_path(ctx),
        artifacts_dir: root.join("web_artifacts"),
        secrets,
        accounting,
        notifier: Arc::new(CliNotificationSink),
        grant: web_grant,
        principal: principal.clone(),
        exa_region: region,
        exa_endpoint,
        firecrawl_endpoint,
        netns,
        proxy_endpoint,
        cell_digest,
        netns_root,
        firecrawl_cloud_setting: std::env::var("FIRECRAWL_CLOUD").ok(),
        policy_version: None,
        limits: None,
    };

    let comp = WebToolsComposition::wire_local_cell(wiring).map_err(|e| e.to_string())?;
    Ok((comp, principal))
}

pub async fn run(command: WebCommand) -> Result<(), String> {
    let ctx = AppContext::default();
    match command.action {
        WebAction::Status { json } => {
            let secrets_ok = WebToolsSecrets::from_environment().is_ok();
            let firecrawl_cloud = std::env::var("FIRECRAWL_CLOUD").ok();
            let exa_endpoint =
                std::env::var("EXA_ENDPOINT").unwrap_or_else(|_| "https://api.exa.ai".to_owned());
            let firecrawl_endpoint = std::env::var("FIRECRAWL_ENDPOINT")
                .unwrap_or_else(|_| "http://127.0.0.1:3002".to_owned());
            let _ = ensure_private_state_root(&ctx);
            let audit_exists = audit_db_path(&ctx).exists();
            let cache_exists = cache_db_path(&ctx).exists();
            let _ = SqliteSearchCacheStore::open(&cache_db_path(&ctx));
            if json || !std::io::stdout().is_terminal() {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "secrets_configured": secrets_ok,
                        "firecrawl_cloud": firecrawl_cloud,
                        "exa_endpoint": exa_endpoint,
                        "firecrawl_endpoint": firecrawl_endpoint,
                        "audit_ledger_exists": audit_exists,
                        "search_cache_exists": cache_exists,
                    }))
                    .map_err(|e| e.to_string())?
                );
            } else {
                println!(
                    "web-tools: secrets_configured={secrets_ok} firecrawl_cloud={firecrawl_cloud:?} firecrawl={firecrawl_endpoint} exa={exa_endpoint}"
                );
            }
            Ok(())
        }
        WebAction::Search {
            query,
            workspace,
            region,
            limit,
            json,
        } => {
            let region = match region.to_ascii_lowercase().as_str() {
                "eu" => SearchRegion::Eu,
                _ => SearchRegion::Us,
            };
            let (mut comp, principal) = wire_composition(&ctx, &workspace, region, None, false)?;
            let call = ToolCall::new(
                "search.search",
                json!({ "query": query, "num_results": limit }),
            );
            let outcome = comp
                .invoke(&principal, call, RequestMeta::default())
                .await
                .map_err(|e| e.to_string())?;
            emit_outcome(json, &outcome)
        }
        WebAction::Fetch {
            url,
            workspace,
            allow_http,
            json,
        } => {
            let parsed = Url::parse(&url).map_err(|e| format!("invalid URL '{url}': {e}"))?;
            let origin = parsed.origin().ascii_serialization();
            let (mut comp, principal) =
                wire_composition(&ctx, &workspace, SearchRegion::Us, Some(origin), allow_http)?;
            let call = ToolCall::new("web.fetch", json!({ "url": url }));
            let outcome = comp
                .invoke(&principal, call, RequestMeta::default())
                .await
                .map_err(|e| e.to_string())?;
            emit_outcome(json, &outcome)
        }
        WebAction::Crawl {
            url,
            workspace,
            max_pages,
            allow_http,
            json,
        } => {
            let parsed = Url::parse(&url).map_err(|e| format!("invalid URL '{url}': {e}"))?;
            let origin = parsed.origin().ascii_serialization();
            let (mut comp, principal) =
                wire_composition(&ctx, &workspace, SearchRegion::Us, Some(origin), allow_http)?;
            let call = ToolCall::new("web.crawl", json!({ "url": url, "limit": max_pages }));
            let outcome = comp
                .invoke(&principal, call, RequestMeta::default())
                .await
                .map_err(|e| e.to_string())?;
            emit_outcome(json, &outcome)
        }
        WebAction::Audit { verify, json } => {
            ensure_private_state_root(&ctx)?;
            let ledger = SqliteAuditLedger::open(audit_db_path(&ctx)).map_err(|e| e.to_string())?;
            let head_hash = ledger.head_hash().map_err(|e| e.to_string())?;
            let verified_count = if verify {
                Some(ledger.verify_chain().map_err(|e| e.to_string())?)
            } else {
                None
            };
            let events = ledger.events().map_err(|e| e.to_string())?;
            if json || !std::io::stdout().is_terminal() {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "head_hash": head_hash,
                        "verified_count": verified_count,
                        "events": events,
                    }))
                    .map_err(|e| e.to_string())?
                );
            } else {
                println!(
                    "web audit: {} events (head={}, verified={:?})",
                    events.len(),
                    head_hash,
                    verified_count
                );
            }
            Ok(())
        }
    }
}

fn emit_outcome(json: bool, outcome: &sheeps_web_tools::ToolOutcome) -> Result<(), String> {
    if json || !std::io::stdout().is_terminal() {
        println!(
            "{}",
            serde_json::to_string_pretty(outcome).map_err(|e| e.to_string())?
        );
    } else {
        println!("{outcome:?}");
    }
    Ok(())
}
