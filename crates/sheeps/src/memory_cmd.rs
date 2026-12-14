//! Durable memory CLI (`sheeps memory`).

use std::io::IsTerminal;
use std::path::PathBuf;

use clap::{Args, Subcommand};
use serde_json::json;
use sheeps_core::ids::MemoryId;
use sheeps_core::memory::{
    Confidence, EpisodeFilter, EpisodeId, EpisodeSeal, MemoryActor, MemoryKind, MemoryOrigin,
    MemoryQuery, MemoryReadScope, MemoryScope, MemoryStatus, MemoryWriteContext, NewMemory, Trust,
    Verification, WorkspaceId,
};
use sheeps_core::model::HumanId;
use sheeps_core::time::Timestamp;
use sheeps_store::DEFAULT_CORE_BUDGET_TOKENS;

use crate::service::AppContext;

#[derive(Debug, Args)]
#[command(about = "search, inspect, create, verify, forget, purge, and project durable memory")]
pub struct MemoryCommand {
    #[command(subcommand)]
    pub action: MemoryAction,
}

#[derive(Debug, Subcommand)]
pub enum MemoryAction {
    /// full-text search across durable memory records (FTS5)
    Search {
        /// lexical search query
        query: String,
        /// workspace id
        #[arg(long, default_value = "default")]
        workspace: String,
        /// max results (1..=50)
        #[arg(long, default_value_t = 20)]
        limit: u32,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// fetch one memory record by ULID
    Get {
        /// memory ULID
        id: String,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// create a new durable memory record
    Create {
        /// short subject
        #[arg(long)]
        subject: String,
        /// record body
        #[arg(long)]
        body: String,
        /// workspace id
        #[arg(long, default_value = "default")]
        workspace: String,
        /// kind (fact, preference, decision, lesson, procedure, episode_summary)
        #[arg(long, default_value = "fact")]
        kind: String,
        /// comma-separated tags
        #[arg(long, default_value = "")]
        tags: String,
        /// pin in core memory projection
        #[arg(long)]
        pinned: bool,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// verify or dispute a memory record
    Verify {
        /// memory ULID
        id: String,
        /// verification state (verified, rejected, unverified)
        #[arg(long, default_value = "verified")]
        state: String,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// forget a memory record immediately or enqueue it for delayed purge
    Forget {
        /// memory ULID
        id: String,
        /// reason for forgetting
        #[arg(long, default_value = "forgotten by operator")]
        reason: String,
        /// if > 0, enqueue in purge_queue with this delay in seconds
        #[arg(long, default_value_t = 0)]
        delay_secs: u64,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// inspect or execute the memory purge queue
    Purge {
        /// execute all due items in purge_queue
        #[arg(long)]
        execute: bool,
        /// immediately purge a specific memory ULID
        #[arg(long)]
        id: Option<String>,
        /// reason for immediate purge
        #[arg(long, default_value = "purged by operator")]
        reason: String,
        /// include already completed/cancelled queue entries
        #[arg(long)]
        include_completed: bool,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// list or seal run episodes
    Episodes {
        /// workspace id
        #[arg(long, default_value = "default")]
        workspace: String,
        /// seal a specific episode ULID
        #[arg(long)]
        seal: Option<String>,
        /// summary text when sealing an episode
        #[arg(long)]
        summary: Option<String>,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// render Markdown memory projections (creating .bak backups on overwrite)
    Project {
        /// output directory for MEMORY.md projections (defaults to state dir/memory)
        #[arg(long)]
        dir: Option<PathBuf>,
        /// optional workspace id (omitted renders all scopes)
        #[arg(long)]
        workspace: Option<String>,
        /// token budget for core section
        #[arg(long, default_value_t = DEFAULT_CORE_BUDGET_TOKENS)]
        budget: usize,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
}

fn now_ts() -> Timestamp {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0);
    Timestamp::from_millis(ms)
}

fn purge_entry_json(entry: &sheeps_store::PurgeQueueEntry) -> serde_json::Value {
    json!({
        "record_id": entry.record_id,
        "requested_by": entry.requested_by,
        "approved_by": entry.approved_by,
        "reason": entry.reason,
        "execute_after_ms": entry.execute_after.as_millis(),
        "created_at_ms": entry.created_at.as_millis(),
        "cancelled_at_ms": entry.cancelled_at.map(Timestamp::as_millis),
        "purged_at_ms": entry.purged_at.map(Timestamp::as_millis),
    })
}

fn projection_report_json(report: &sheeps_store::MemoryProjectionReport) -> serde_json::Value {
    json!({
        "path": report.path,
        "record_count": report.record_count,
        "active_tokens": report.active_tokens,
        "content_hash": report.content_hash,
        "document_hash": report.document_hash,
        "backup_path": report.backup_path,
    })
}

fn human_ctx() -> Result<MemoryWriteContext, String> {
    let human = HumanId::new("human:cli").map_err(|e| e.to_string())?;
    MemoryWriteContext::new(MemoryActor::Human(human), "v1", None).map_err(|e| e.to_string())
}

fn parse_memory_id(raw: &str) -> Result<MemoryId, String> {
    let ulid: ulid::Ulid = raw
        .parse()
        .map_err(|e| format!("invalid memory ULID '{raw}': {e}"))?;
    Ok(MemoryId::from_ulid(ulid))
}

pub fn run(command: MemoryCommand) -> Result<(), String> {
    let ctx = AppContext::default();
    match command.action {
        MemoryAction::Search {
            query,
            workspace,
            limit,
            json,
        } => {
            let ws = WorkspaceId::new(&workspace).map_err(|e| e.to_string())?;
            let read_scope = MemoryReadScope::workspace(ws);
            let mut mem_query = MemoryQuery::new(read_scope).with_text(query);
            mem_query.limit = limit.clamp(1, 50);
            let store = ctx.open_store().map_err(|e| e.to_string())?;
            let page = store.search_memory(mem_query).map_err(|e| e.to_string())?;
            if json || !std::io::stdout().is_terminal() {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&page).map_err(|e| e.to_string())?
                );
            } else if page.hits.is_empty() {
                println!("no memory hits.");
            } else {
                for hit in page.hits {
                    println!(
                        "{}  [{}]  {}  (rank={:?})",
                        hit.record.id,
                        hit.record.kind.as_str(),
                        hit.record.subject,
                        hit.rank
                    );
                }
            }
            Ok(())
        }
        MemoryAction::Get { id, json } => {
            let mem_id = parse_memory_id(&id)?;
            let store = ctx.open_store().map_err(|e| e.to_string())?;
            let record = store
                .get_memory(mem_id)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("memory '{id}' not found"))?;
            if json || !std::io::stdout().is_terminal() {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&record).map_err(|e| e.to_string())?
                );
            } else {
                println!(
                    "{}  [{}]  {}\n{}",
                    record.id,
                    record.kind.as_str(),
                    record.subject,
                    record.body
                );
            }
            Ok(())
        }
        MemoryAction::Create {
            subject,
            body,
            workspace,
            kind,
            tags,
            pinned,
            json,
        } => {
            let ws = WorkspaceId::new(&workspace).map_err(|e| e.to_string())?;
            let kind = MemoryKind::parse(&kind).map_err(|e| e.to_string())?;
            let tags_vec: Vec<String> = tags
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_lowercase)
                .collect();
            let now = now_ts();
            let human = HumanId::new("human:cli").map_err(|e| e.to_string())?;
            let new_mem = NewMemory {
                id: MemoryId::from_ulid(ulid::Ulid::new()),
                scope: MemoryScope::Workspace { workspace: ws },
                kind,
                subject,
                body,
                tags: tags_vec,
                status: MemoryStatus::Active,
                trust: Trust::Trusted,
                confidence: Confidence::new(90).map_err(|e| e.to_string())?,
                verification: Verification::Verified,
                origin: MemoryOrigin::Human(human),
                run_id: None,
                episode_id: None,
                observed_at: now,
                stale_after: None,
                expires_at: None,
                supersedes_id: None,
                pinned,
                locked: false,
                now,
            };
            let mut store = ctx.open_store().map_err(|e| e.to_string())?;
            let outcome = store
                .create_memory(new_mem, human_ctx()?)
                .map_err(|e| e.to_string())?;
            if json || !std::io::stdout().is_terminal() {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&outcome).map_err(|e| e.to_string())?
                );
            } else {
                println!("created memory {:?}", outcome);
            }
            Ok(())
        }
        MemoryAction::Verify { id, state, json } => {
            let mem_id = parse_memory_id(&id)?;
            let verification = match state.to_ascii_lowercase().as_str() {
                "verified" => Verification::Verified,
                "rejected" => Verification::Rejected,
                "unverified" => Verification::Unverified,
                _ => {
                    return Err(format!(
                        "invalid state '{state}'; expected verified|rejected|unverified"
                    ));
                }
            };
            let mut store = ctx.open_store().map_err(|e| e.to_string())?;
            let record = store
                .verify_memory(mem_id, verification, human_ctx()?, now_ts())
                .map_err(|e| e.to_string())?;
            if json || !std::io::stdout().is_terminal() {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&record).map_err(|e| e.to_string())?
                );
            } else {
                println!("verified {} -> {:?}", record.id, record.verification);
            }
            Ok(())
        }
        MemoryAction::Forget {
            id,
            reason,
            delay_secs,
            json,
        } => {
            let mem_id = parse_memory_id(&id)?;
            let mut store = ctx.open_store().map_err(|e| e.to_string())?;
            let now = now_ts();
            if delay_secs > 0 {
                let delay_ms = delay_secs.saturating_mul(1000);
                let after = Timestamp::from_millis(now.as_millis().saturating_add(delay_ms));
                let entry = store
                    .enqueue_memory_forget(mem_id, human_ctx()?, &reason, after, now)
                    .map_err(|e| e.to_string())?;
                if json || !std::io::stdout().is_terminal() {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&purge_entry_json(&entry))
                            .map_err(|e| e.to_string())?
                    );
                } else {
                    println!(
                        "enqueued forget for {} (execute_after_ms={})",
                        entry.record_id,
                        entry.execute_after.as_millis()
                    );
                }
            } else {
                let record = store
                    .forget_memory(mem_id, human_ctx()?, Some(&reason), now)
                    .map_err(|e| e.to_string())?;
                if json || !std::io::stdout().is_terminal() {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&record).map_err(|e| e.to_string())?
                    );
                } else {
                    println!("forgot {} (status={:?})", record.id, record.status);
                }
            }
            Ok(())
        }
        MemoryAction::Purge {
            execute,
            id,
            reason,
            include_completed,
            json,
        } => {
            let mut store = ctx.open_store().map_err(|e| e.to_string())?;
            if let Some(id_str) = id {
                let mem_id = parse_memory_id(&id_str)?;
                let record = store
                    .purge_memory(mem_id, human_ctx()?, Some(&reason), now_ts())
                    .map_err(|e| e.to_string())?;
                if json || !std::io::stdout().is_terminal() {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&record).map_err(|e| e.to_string())?
                    );
                } else {
                    println!("purged {}", record.id);
                }
            } else if execute {
                let purged = store
                    .execute_due_purges(human_ctx()?, now_ts())
                    .map_err(|e| e.to_string())?;
                if json || !std::io::stdout().is_terminal() {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&json!({ "purged": purged }))
                            .map_err(|e| e.to_string())?
                    );
                } else {
                    println!("executed {} due purges", purged.len());
                }
            } else {
                let entries = store
                    .list_purge_queue(include_completed)
                    .map_err(|e| e.to_string())?;
                if json || !std::io::stdout().is_terminal() {
                    let json_entries: Vec<_> = entries.iter().map(purge_entry_json).collect();
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&json!({ "purge_queue": json_entries }))
                            .map_err(|e| e.to_string())?
                    );
                } else if entries.is_empty() {
                    println!("purge queue is empty.");
                } else {
                    for e in entries {
                        println!(
                            "{}  execute_after_ms={}  reason={}",
                            e.record_id,
                            e.execute_after.as_millis(),
                            e.reason
                        );
                    }
                }
            }
            Ok(())
        }
        MemoryAction::Episodes {
            workspace,
            seal,
            summary,
            json,
        } => {
            let mut store = ctx.open_store().map_err(|e| e.to_string())?;
            if let Some(ep_str) = seal {
                let ulid: ulid::Ulid = ep_str
                    .parse()
                    .map_err(|e| format!("invalid episode ULID '{ep_str}': {e}"))?;
                let ep_id = EpisodeId::from_ulid(ulid);
                let seal_report = EpisodeSeal {
                    failures: Vec::new(),
                    lessons: summary.into_iter().collect(),
                    open_threads: Vec::new(),
                };
                let episode = store
                    .seal_episode(ep_id, seal_report, now_ts())
                    .map_err(|e| e.to_string())?;
                if json || !std::io::stdout().is_terminal() {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&episode).map_err(|e| e.to_string())?
                    );
                } else {
                    println!("sealed episode {}", episode.id);
                }
            } else {
                let ws = WorkspaceId::new(&workspace).map_err(|e| e.to_string())?;
                let filter = EpisodeFilter::new(ws);
                let episodes = store.list_episodes(filter).map_err(|e| e.to_string())?;
                if json || !std::io::stdout().is_terminal() {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&json!({ "episodes": episodes }))
                            .map_err(|e| e.to_string())?
                    );
                } else if episodes.is_empty() {
                    println!("no episodes recorded.");
                } else {
                    for ep in episodes {
                        println!(
                            "{}  run={}  outcome={:?}  sealed={}",
                            ep.id,
                            ep.run_id,
                            ep.outcome,
                            ep.is_sealed()
                        );
                    }
                }
            }
            Ok(())
        }
        MemoryAction::Project {
            dir,
            workspace,
            budget,
            json,
        } => {
            let out_dir = dir.unwrap_or_else(|| {
                ctx.state_path
                    .parent()
                    .unwrap_or_else(|| std::path::Path::new("."))
                    .join("memory")
            });
            let mut store = ctx.open_store().map_err(|e| e.to_string())?;
            let reports = match workspace {
                Some(w) => {
                    let ws = WorkspaceId::new(&w).map_err(|e| e.to_string())?;
                    let scope = MemoryScope::Workspace { workspace: ws };
                    vec![
                        store
                            .render_memory_projection(&out_dir, &scope, budget)
                            .map_err(|e| e.to_string())?,
                    ]
                }
                None => store
                    .render_all_memory_projections(&out_dir, budget)
                    .map_err(|e| e.to_string())?,
            };
            if json || !std::io::stdout().is_terminal() {
                let json_reports: Vec<_> = reports.iter().map(projection_report_json).collect();
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({ "projections": json_reports }))
                        .map_err(|e| e.to_string())?
                );
            } else {
                println!(
                    "rendered {} memory projection(s) under {}",
                    reports.len(),
                    out_dir.display()
                );
            }
            Ok(())
        }
    }
}
