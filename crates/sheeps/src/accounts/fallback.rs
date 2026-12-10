//! M5 cross-CLI `fallback_cli` complexity-tier mapping and portable cross-account resume.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use sheeps_core::config::BrainRoutingConfig;
use sheeps_core::models::ModelTier;
use sheeps_core::policy::router::{
    CliRoutingConfig, FallbackTrigger, RoutingAuditEvent, RoutingDecision, RoutingSignals,
    route_turn,
};
use sheeps_store::{AdmitOutcome, RouteAdmission, WaitTicketRecord};

use super::AccountCliError;

/// Result of routing a turn through the account pool with M5 `fallback_cli` support.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum M5RouteResult {
    /// An account in the pool was admitted and leased.
    PrimaryAccount {
        admission: RouteAdmission,
        decision: RoutingDecision,
        audit: RoutingAuditEvent,
    },
    /// The account pool was exhausted (or hit 429) and routed to `fallback_cli`.
    FallbackCli {
        wait_ticket: WaitTicketRecord,
        decision: RoutingDecision,
        audit: RoutingAuditEvent,
    },
}

/// Maps [`BrainRoutingConfig`] thresholds and [`RoutingSignals`] to a [`ModelTier`].
pub fn map_tier_from_brain_config(
    brain_routing: &BrainRoutingConfig,
    signals: &RoutingSignals,
) -> ModelTier {
    if signals.input_tokens >= brain_routing.complex_min_tokens
        || signals.diff_lines >= brain_routing.complex_min_diff_lines
    {
        ModelTier::Complex
    } else if signals.input_tokens >= brain_routing.medium_min_tokens
        || signals.files_touched >= brain_routing.medium_min_files
    {
        ModelTier::Medium
    } else {
        ModelTier::Simple
    }
}

/// Routes an [`AdmitOutcome`] using `sheeps_core::policy::router::route_turn`.
///
/// When `admit` is [`AdmitOutcome::Waiting`] (quota/capacity exhausted or 429),
/// this triggers [`FallbackTrigger::QuotaOrRateLimit`] and maps to `fallback_cli`
/// using the complexity tier derived from `signals` (or `fallback_tier_override`).
pub fn route_with_fallback_on_exhaustion(
    admit: AdmitOutcome,
    config: &CliRoutingConfig,
    signals: &RoutingSignals,
    fallback_available: bool,
    fallback_tier_override: Option<ModelTier>,
) -> Result<M5RouteResult, AccountCliError> {
    match admit {
        AdmitOutcome::Selected { admission, .. } => {
            let (decision, audit) = route_turn(
                config,
                signals,
                None,
                fallback_available,
                fallback_tier_override,
            )
            .map_err(|code| AccountCliError::new(3, format!("routing policy denied: {code:?}")))?;
            Ok(M5RouteResult::PrimaryAccount {
                admission,
                decision,
                audit,
            })
        }
        AdmitOutcome::Waiting { ticket, .. } => {
            let (decision, audit) = route_turn(
                config,
                signals,
                Some(FallbackTrigger::QuotaOrRateLimit),
                fallback_available,
                fallback_tier_override,
            )
            .map_err(|code| {
                AccountCliError::new(
                    3,
                    format!("fallback_cli unavailable on quota exhaustion: {code:?}"),
                )
            })?;
            Ok(M5RouteResult::FallbackCli {
                wait_ticket: ticket,
                decision,
                audit,
            })
        }
    }
}

/// Portable context captured when rotating a run across accounts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortableResumeContext {
    pub run_id: String,
    pub previous_account_id: String,
    pub target_account_id: String,
    pub engine: String,
    pub provider: String,
    pub workspace: String,
    pub turn_cursor: u64,
    pub conversation_summary: String,
    pub pending_prompt: Option<String>,
}

/// Rehydrated environment and prompt preamble for resuming on a new account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResumePlan {
    pub target_account_id: String,
    pub env_overrides: BTreeMap<String, String>,
    pub rehydrated_prompt: String,
}

/// Builds a [`ResumePlan`] that isolates the target account's home directory and
/// rehydrates conversation context cleanly when rotating across accounts.
pub fn prepare_cross_account_resume(
    ctx: &PortableResumeContext,
    target_home: PathBuf,
) -> ResumePlan {
    let mut env_overrides = BTreeMap::new();
    let home_str = target_home.display().to_string();
    match ctx.engine.as_str() {
        "codex" => {
            env_overrides.insert("CODEX_HOME".to_string(), home_str);
        }
        "claude" | "claude-code" => {
            env_overrides.insert("CLAUDE_CONFIG_DIR".to_string(), home_str);
        }
        _ => {
            env_overrides.insert("XDG_CONFIG_HOME".to_string(), home_str);
        }
    }

    let mut rehydrated_prompt = format!(
        "[Resumed run `{}` from account `{}` to `{}` at turn {}]\nSummary:\n{}",
        ctx.run_id,
        ctx.previous_account_id,
        ctx.target_account_id,
        ctx.turn_cursor,
        ctx.conversation_summary.trim()
    );
    if let Some(pending) = ctx.pending_prompt.as_deref() {
        if !pending.trim().is_empty() {
            rehydrated_prompt.push_str("\n\nPending task:\n");
            rehydrated_prompt.push_str(pending.trim());
        }
    }

    ResumePlan {
        target_account_id: ctx.target_account_id.clone(),
        env_overrides,
        rehydrated_prompt,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sheeps_core::accounts::{
        AccountId, PoolId, RouteDecision, RouteRequest, WaitReason, WaitState,
    };
    use sheeps_core::hash::ContentHash;
    use sheeps_core::models::ModelPlan;

    fn sample_cli_config() -> CliRoutingConfig {
        CliRoutingConfig {
            primary_cli: "codex".to_string(),
            models: ModelPlan {
                simple: Some("gpt-5-mini".to_string()),
                medium: Some("gpt-5".to_string()),
                complex: Some("gpt-5-pro".to_string()),
            },
            fallback_cli: Some("opencode".to_string()),
            fallback_models: Some(ModelPlan {
                simple: Some("gemini-4-hydrogen".to_string()),
                medium: Some("gemini-4-flash".to_string()),
                complex: Some("gemini-4-neon".to_string()),
            }),
            config_version: 1,
            detection_snapshot_hash: ContentHash::from_bytes(b"snapshot"),
        }
    }

    #[test]
    fn maps_brain_routing_config_to_complexity_tiers() {
        let brain_cfg = BrainRoutingConfig::default();
        let simple = RoutingSignals {
            input_tokens: 100,
            ..Default::default()
        };
        assert_eq!(
            map_tier_from_brain_config(&brain_cfg, &simple),
            ModelTier::Simple
        );

        let complex = RoutingSignals {
            input_tokens: brain_cfg.complex_min_tokens,
            ..Default::default()
        };
        assert_eq!(
            map_tier_from_brain_config(&brain_cfg, &complex),
            ModelTier::Complex
        );
    }

    #[test]
    fn routes_to_fallback_cli_on_quota_exhaustion() {
        let cfg = sample_cli_config();
        let signals = RoutingSignals {
            input_tokens: 10_000,
            plan_steps: 4,
            ..Default::default()
        };
        let wait_ticket = WaitTicketRecord {
            ticket_id: "wt-1".to_string(),
            request: RouteRequest {
                engine: "codex".to_string(),
                provider: "openai".to_string(),
                workspace: "/tmp/ws".to_string(),
                pool_id: Some(PoolId::from("pool-1")),
                estimated_tokens: 1000,
                estimated_spend_micros: 0,
            },
            owner: "owner-1".to_string(),
            state: WaitState::Waiting,
            reason: WaitReason::QuotaExhausted,
            generation: 1,
            auto_continue_once: false,
            reserved_tokens: 1000,
            reserved_spend_micros: 0,
            lease_ttl_ms: 60_000,
            next_probe_at_ms: 0,
            created_at_ms: 0,
            updated_at_ms: 0,
            last_error_code: Some("429".to_string()),
        };
        let admit = AdmitOutcome::Waiting {
            ticket: wait_ticket,
            decision: RouteDecision::Wait,
        };
        let result = route_with_fallback_on_exhaustion(admit, &cfg, &signals, true, None).unwrap();
        match result {
            M5RouteResult::FallbackCli {
                decision, audit, ..
            } => {
                assert!(decision.used_fallback);
                assert_eq!(decision.cli, "opencode");
                assert_eq!(
                    decision.fallback_trigger,
                    Some(FallbackTrigger::QuotaOrRateLimit)
                );
                assert_eq!(audit.event_type, "routing");
            }
            M5RouteResult::PrimaryAccount { .. } => panic!("expected fallback_cli"),
        }
    }

    #[test]
    fn prepares_portable_cross_account_resume_with_isolated_home() {
        let ctx = PortableResumeContext {
            run_id: "run-42".to_string(),
            previous_account_id: AccountId::from("acct-1").to_string(),
            target_account_id: AccountId::from("acct-2").to_string(),
            engine: "codex".to_string(),
            provider: "openai".to_string(),
            workspace: "/tmp/ws".to_string(),
            turn_cursor: 7,
            conversation_summary: "Implemented parser".to_string(),
            pending_prompt: Some("Run unit tests".to_string()),
        };
        let plan = prepare_cross_account_resume(&ctx, PathBuf::from("/tmp/codex-acct-2"));
        assert_eq!(
            plan.env_overrides.get("CODEX_HOME").map(String::as_str),
            Some("/tmp/codex-acct-2")
        );
        assert!(plan.rehydrated_prompt.contains("run-42"));
        assert!(plan.rehydrated_prompt.contains("acct-2"));
        assert!(plan.rehydrated_prompt.contains("Run unit tests"));
    }
}
