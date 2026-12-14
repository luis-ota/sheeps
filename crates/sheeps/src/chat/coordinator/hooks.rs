//! Cross-cutting hooks: canvas `chat_traffic` persistence (`Origin::Sheep` and
//! `Origin::SheepToSheep`), account routing (`admit_route` + per-account
//! `CODEX_HOME` + lease heartbeat), and memory (`episode` create/seal +
//! frozen-core memory injection within the 2,000-token budget).

use std::path::PathBuf;

use sheeps_core::accounts::{ContinuityMode, RouteRequest};
use sheeps_core::chat::{MessageId, Origin, Part, PartId, TurnId, TurnOutcome};
use sheeps_core::ids::RunId;
use sheeps_core::memory::{
    EpisodeId, EpisodeOutcome, EpisodeSeal, MemoryQuery, MemoryReadScope, MemoryStatus, NewEpisode,
    SheepId, WorkspaceId,
};
use sheeps_store::account_model::{AdmitOutcome, AdmitRoute, HeartbeatAccountLease};
use sheeps_store::chat_model::{NewChatMessage, NewChatPart};
use sheeps_store::memory::DEFAULT_CORE_BUDGET_TOKENS;
use ulid::Ulid;

use super::ChatCoordinator;

/// Default lease TTL for chat session account routing (5 minutes).
pub const CHAT_LEASE_TTL_MS: i64 = 5 * 60 * 1_000;
/// Frozen-core memory injection token budget.
pub const FROZEN_CORE_TOKEN_BUDGET: usize = DEFAULT_CORE_BUDGET_TOKENS;

/// Active account route lease bound to a chat session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveAccountLease {
    pub lease_id: String,
    pub account_id: String,
    pub fencing_token: u64,
    pub owner: String,
    pub codex_home: PathBuf,
}

/// Resolves the per-account `CODEX_HOME` directory for an account id.
pub fn account_codex_home(data_dir: &std::path::Path, account_id: &str) -> PathBuf {
    data_dir
        .join("accounts")
        .join(account_id)
        .join("codex_home")
}

impl ChatCoordinator {
    /// Persists an `Origin::Sheep` message so `chat_traffic` emits a
    /// `ChatTrafficKind::SheepReply` canvas pulse.
    pub fn record_sheep_reply(
        &mut self,
        text: &str,
        turn_id: Option<TurnId>,
    ) -> Result<MessageId, String> {
        let message_id: MessageId = self
            .ids
            .message_id()
            .map_err(|_| "id generation failed".to_owned())?;
        let part_id: PartId = self
            .ids
            .part_id()
            .map_err(|_| "id generation failed".to_owned())?;
        let now = self.now();
        self.store
            .append_chat_message(
                self.session,
                NewChatMessage {
                    id: message_id,
                    turn_id,
                    origin: Origin::Sheep,
                    author_id: Some(self.bot.clone()),
                    reply_to: None,
                    parts: vec![NewChatPart {
                        id: part_id,
                        ordinal: 0,
                        part: Part::Text {
                            text: text.to_owned(),
                            markdown: true,
                        },
                    }],
                    created_at: now,
                },
                now,
            )
            .map_err(|error| format!("append sheep reply: {error}"))?;
        Ok(message_id)
    }

    /// Persists an `Origin::SheepToSheep` message so `chat_traffic` emits a
    /// `ChatTrafficKind::SheepMessage` canvas pulse.
    pub fn record_sheep_to_sheep(
        &mut self,
        from: &str,
        to: &str,
        text: &str,
        turn_id: Option<TurnId>,
    ) -> Result<MessageId, String> {
        let message_id: MessageId = self
            .ids
            .message_id()
            .map_err(|_| "id generation failed".to_owned())?;
        let part_id: PartId = self
            .ids
            .part_id()
            .map_err(|_| "id generation failed".to_owned())?;
        let now = self.now();
        self.store
            .append_chat_message(
                self.session,
                NewChatMessage {
                    id: message_id,
                    turn_id,
                    origin: Origin::SheepToSheep {
                        from: from.to_owned(),
                        to: to.to_owned(),
                    },
                    author_id: Some(from.to_owned()),
                    reply_to: None,
                    parts: vec![NewChatPart {
                        id: part_id,
                        ordinal: 0,
                        part: Part::Text {
                            text: text.to_owned(),
                            markdown: true,
                        },
                    }],
                    created_at: now,
                },
                now,
            )
            .map_err(|error| format!("append sheep_to_sheep: {error}"))?;
        Ok(message_id)
    }

    /// Automatically admits an account route for the session, returning the
    /// bound `ActiveAccountLease` (with per-account `CODEX_HOME`) if selected.
    pub fn admit_session_route(
        &mut self,
        pool_id: &str,
        model: &str,
        accounts_root: &std::path::Path,
    ) -> Result<Option<ActiveAccountLease>, String> {
        let now_ms = i64::try_from(self.now().as_millis()).unwrap_or(0);
        let owner = format!("chat:{}", self.session);
        let run_id = format!("chat-route-{}-{}", self.session, Ulid::new());
        let outcome = self
            .store
            .admit_route(AdmitRoute {
                request: RouteRequest {
                    run_id,
                    attempt_id: None,
                    pool_id: pool_id.to_owned(),
                    model: model.to_owned(),
                    model_family: None,
                    tier: None,
                    workspace: self.cwd.display().to_string(),
                    preferred_account_id: None,
                    required_account_id: None,
                    current_account_id: None,
                    continuity_mode: ContinuityMode::NewThread,
                },
                owner: owner.clone(),
                reserved_tokens: 0,
                reserved_spend_micros: 0,
                lease_ttl_ms: CHAT_LEASE_TTL_MS,
                now_ms,
            })
            .map_err(|error| format!("admit_route: {error}"))?;

        match outcome {
            AdmitOutcome::Selected {
                lease_id,
                account_id,
                fencing_token,
                ..
            } => {
                let codex_home = account_codex_home(accounts_root, &account_id);
                let binding = ActiveAccountLease {
                    lease_id,
                    account_id,
                    fencing_token,
                    owner,
                    codex_home,
                };
                self.active_account_lease = Some(binding.clone());
                Ok(Some(binding))
            }
            AdmitOutcome::Waiting { ticket_id, .. } => {
                let _ = self.notify_rate_limit("pool capacity wait", Some(ticket_id));
                Ok(None)
            }
            AdmitOutcome::Blocked { reason } => Err(format!("account route blocked: {reason:?}")),
        }
    }

    /// Sends a heartbeat for the active account lease, if any.
    pub fn heartbeat_account_lease(&mut self) -> Result<(), String> {
        let Some(lease) = self.active_account_lease.clone() else {
            return Ok(());
        };
        let now_ms = i64::try_from(self.now().as_millis()).unwrap_or(0);
        self.store
            .heartbeat_account_lease(HeartbeatAccountLease {
                lease_id: lease.lease_id,
                owner: lease.owner,
                expected_fencing_token: lease.fencing_token,
                lease_ttl_ms: CHAT_LEASE_TTL_MS,
                now_ms,
            })
            .map(|_| ())
            .map_err(|error| format!("lease heartbeat: {error}"))
    }

    /// Creates and seals an episode for a completed turn.
    pub fn record_and_seal_turn_episode(
        &mut self,
        turn_id: TurnId,
        outcome: TurnOutcome,
        goal: &str,
        lessons: Vec<String>,
        failures: Vec<String>,
    ) -> Result<EpisodeId, String> {
        let now = self.now();
        let episode_id = EpisodeId::from_ulid(Ulid::new());
        let run_id = RunId::from_ulid(Ulid::new());
        let workspace = WorkspaceId::new(&self.flock_id)
            .or_else(|_| WorkspaceId::new("chat-workspace"))
            .map_err(|error| format!("workspace id: {error}"))?;
        let sheep = SheepId::new(&self.bot)
            .or_else(|_| SheepId::new("chat-sheep"))
            .map_err(|error| format!("sheep id: {error}"))?;
        let ep_outcome = match outcome {
            TurnOutcome::Succeeded => EpisodeOutcome::Succeeded,
            TurnOutcome::Failed => EpisodeOutcome::Failed,
            TurnOutcome::Cancelled => EpisodeOutcome::Cancelled,
            TurnOutcome::Unknown => EpisodeOutcome::Unknown,
        };
        let created = self
            .store
            .create_episode(NewEpisode {
                id: episode_id,
                run_id,
                attempt: 1,
                workspace,
                channel: None,
                sheep,
                goal: if goal.trim().is_empty() {
                    format!("chat turn {turn_id}")
                } else {
                    goal.chars().take(4_000).collect()
                },
                plan_hash: None,
                outcome: ep_outcome,
                policy_version: self.policy.version.clone(),
                model: None,
                provider: Some(self.adapter_id.clone()),
                cost: serde_json::json!({}),
                transcript_ref: Some(format!("chat:{}:{}", self.session, turn_id)),
                transcript_hash: None,
                artifacts: serde_json::json!([]),
                checks: serde_json::json!({}),
                failures: Vec::new(),
                lessons: Vec::new(),
                open_threads: Vec::new(),
                started_at: now,
                ended_at: now,
                retention_class: "episode-1y".to_owned(),
            })
            .map_err(|error| format!("create episode: {error}"))?;

        let sealed = self
            .store
            .seal_episode(
                created.episode.id,
                EpisodeSeal {
                    failures,
                    lessons,
                    open_threads: Vec::new(),
                },
                now,
            )
            .map_err(|error| format!("seal episode: {error}"))?;
        self.last_episode_id = Some(sealed.id);
        Ok(sealed.id)
    }

    /// Queries workspace memory and builds a frozen-core injection block
    /// bounded by `budget_tokens` (default `2000` tokens).
    pub fn build_frozen_core_memory(
        &self,
        workspace: WorkspaceId,
        budget_tokens: usize,
    ) -> Result<String, String> {
        let budget = budget_tokens.clamp(1, FROZEN_CORE_TOKEN_BUDGET);
        let char_budget = budget.saturating_mul(4);
        let read_scope = MemoryReadScope::workspace(workspace);
        let page = self
            .store
            .search_memory(MemoryQuery {
                scope: read_scope,
                text: None,
                kinds: Vec::new(),
                statuses: vec![MemoryStatus::Active],
                verification: None,
                since: None,
                until: None,
                limit: 50,
                offset: 0,
            })
            .map_err(|error| format!("memory search: {error}"))?;

        if page.hits.is_empty() {
            return Ok(String::new());
        }

        let mut out = String::from("[frozen-core memory]\n");
        for hit in &page.hits {
            let line = format!(
                "- [{}] {}: {}\n",
                hit.record.kind.as_str(),
                hit.record.subject,
                hit.record.body
            );
            if out.len() + line.len() > char_budget {
                break;
            }
            out.push_str(&line);
        }
        Ok(out)
    }
}
