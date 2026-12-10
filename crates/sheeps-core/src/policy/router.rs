//! Deterministic complexity-tier model router and `fallback_cli` audit payload (§8.6).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::hash::ContentHash;
use crate::models::{ModelPlan, ModelTier, is_valid_model_id};
use crate::policy::capataz::ConfirmationClass;
use crate::policy::evaluator::PolicyDenialCode;

/// Deterministic signals used by the coordinator to classify a turn before spawn.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RoutingSignals {
    /// Estimated input token count.
    pub input_tokens: u32,
    /// Expected number of tool calls.
    pub expected_tool_calls: u32,
    /// Number of steps in the proposed plan.
    pub plan_steps: u32,
    /// Number of files touched.
    pub files_touched: u32,
    /// Estimated diff size in lines.
    pub diff_lines: u32,
    /// Number of distinct workspaces in the intent.
    pub workspaces_in_intent: u32,
    /// Retry count for the current turn.
    pub retry_count: u32,
    /// Highest confirmation class the turn may reach (`a0..a3`).
    pub max_confirmation_class: ConfirmationClass,
}

impl Default for ConfirmationClass {
    fn default() -> Self {
        Self::A0
    }
}

/// Explicit triggers that allow entering `fallback_cli` (§8.6).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum FallbackTrigger {
    ProviderError,
    AuthFailure,
    QuotaOrRateLimit,
    Timeout,
    MissingBinary,
    CapabilityMismatch,
}

impl FallbackTrigger {
    /// Human-readable short reason for receipts and audit records.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ProviderError => "provider_error",
            Self::AuthFailure => "auth_failure",
            Self::QuotaOrRateLimit => "quota_or_rate_limit",
            Self::Timeout => "timeout",
            Self::MissingBinary => "missing_binary",
            Self::CapabilityMismatch => "capability_mismatch",
        }
    }
}

/// Configured CLI, tier models, and optional fallback CLI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CliRoutingConfig {
    /// Primary CLI id (e.g. `"opencode"`, `"codex"`).
    pub primary_cli: String,
    /// Tier model overrides for the primary CLI.
    pub models: ModelPlan,
    /// Optional fallback CLI id.
    pub fallback_cli: Option<String>,
    /// Optional tier model overrides for the fallback CLI.
    pub fallback_models: Option<ModelPlan>,
    /// Configuration version for routing audit.
    pub config_version: u64,
    /// Hash of the read-only local CLI detection snapshot.
    pub detection_snapshot_hash: ContentHash,
}

/// One recorded attempt in the CLI routing chain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FallbackAttempt {
    pub cli: String,
    pub model: Option<String>,
    pub trigger: Option<FallbackTrigger>,
    pub outcome: String,
}

/// Routing decision returned to the coordinator before spawning the CLI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RoutingDecision {
    pub tier: ModelTier,
    pub score: u32,
    pub cli: String,
    pub model: Option<String>,
    pub used_fallback: bool,
    pub fallback_trigger: Option<FallbackTrigger>,
    pub degraded: bool,
    pub receipt_note: Option<String>,
}

/// Audit event payload for every routed turn/run (no prompt text, file content, or secrets).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RoutingAuditEvent {
    pub event_type: String,
    pub tier: ModelTier,
    pub signals: RoutingSignals,
    pub score: u32,
    pub cli: String,
    pub model: Option<String>,
    pub fallback_attempts: Vec<FallbackAttempt>,
    pub detection_snapshot_hash: ContentHash,
    pub config_version: u64,
    pub degraded: bool,
}

/// Deterministically classifies turn complexity into [`ModelTier`] and numeric score.
pub fn classify_complexity(signals: &RoutingSignals) -> (ModelTier, u32) {
    let mut score: u32 = 0;
    if signals.input_tokens >= 16_000 {
        score += 40;
    } else if signals.input_tokens >= 4_000 {
        score += 20;
    } else {
        score += 5;
    }

    score += signals.expected_tool_calls.min(10) * 4;
    score += signals.plan_steps.min(10) * 5;
    score += signals.files_touched.min(10) * 3;
    if signals.diff_lines >= 200 {
        score += 20;
    } else if signals.diff_lines >= 40 {
        score += 10;
    }
    if signals.workspaces_in_intent > 1 {
        score += 25;
    }
    score += signals.retry_count.min(3) * 10;
    score += match signals.max_confirmation_class {
        ConfirmationClass::A0 => 0,
        ConfirmationClass::A1 => 5,
        ConfirmationClass::A2 => 20,
        ConfirmationClass::A3 => 40,
    };

    let tier = if signals.workspaces_in_intent > 1
        || signals.max_confirmation_class == ConfirmationClass::A3
        || score >= 75
    {
        ModelTier::Complex
    } else if signals.max_confirmation_class == ConfirmationClass::A2
        || signals.plan_steps >= 2
        || score >= 35
    {
        ModelTier::Medium
    } else {
        ModelTier::Simple
    };

    (tier, score)
}

const fn tier_rank(tier: ModelTier) -> u8 {
    match tier {
        ModelTier::Simple => 0,
        ModelTier::Medium => 1,
        ModelTier::Complex => 2,
    }
}

/// Routes a turn to a primary or fallback `(cli, model)` and builds the `routing` audit event.
///
/// Fails closed with [`PolicyDenialCode::EUnavailable`] if the primary CLI fails and no valid
/// fallback is available, or if a configured model id is invalid.
pub fn route_turn(
    config: &CliRoutingConfig,
    signals: &RoutingSignals,
    primary_failure: Option<FallbackTrigger>,
    fallback_available: bool,
    fallback_tier_override: Option<ModelTier>,
) -> Result<(RoutingDecision, RoutingAuditEvent), PolicyDenialCode> {
    let (tier, score) = classify_complexity(signals);
    let primary_model = config.models.get(tier).map(ToString::to_string);
    if let Some(model_id) = primary_model.as_deref() {
        if !is_valid_model_id(model_id) {
            return Err(PolicyDenialCode::EUnavailable);
        }
    }

    let mut attempts = Vec::new();
    let Some(trigger) = primary_failure else {
        attempts.push(FallbackAttempt {
            cli: config.primary_cli.clone(),
            model: primary_model.clone(),
            trigger: None,
            outcome: "selected".to_string(),
        });
        let decision = RoutingDecision {
            tier,
            score,
            cli: config.primary_cli.clone(),
            model: primary_model.clone(),
            used_fallback: false,
            fallback_trigger: None,
            degraded: false,
            receipt_note: None,
        };
        let audit = RoutingAuditEvent {
            event_type: "routing".to_string(),
            tier,
            signals: signals.clone(),
            score,
            cli: config.primary_cli.clone(),
            model: primary_model,
            fallback_attempts: attempts,
            detection_snapshot_hash: config.detection_snapshot_hash,
            config_version: config.config_version,
            degraded: false,
        };
        return Ok((decision, audit));
    };

    // Primary CLI failed on an explicit trigger: record attempt and evaluate fallback_cli.
    attempts.push(FallbackAttempt {
        cli: config.primary_cli.clone(),
        model: primary_model,
        trigger: Some(trigger),
        outcome: "failed".to_string(),
    });

    let Some(ref fallback_cli) = config.fallback_cli else {
        return Err(PolicyDenialCode::EUnavailable);
    };
    if !fallback_available {
        return Err(PolicyDenialCode::EUnavailable);
    }

    let served_tier = fallback_tier_override.unwrap_or(tier);
    if tier_rank(served_tier) > tier_rank(tier) {
        return Err(PolicyDenialCode::EUnavailable);
    }
    let degraded = tier_rank(served_tier) < tier_rank(tier);
    let fallback_model = config
        .fallback_models
        .as_ref()
        .and_then(|plan| plan.get(served_tier))
        .map(ToString::to_string);
    if let Some(model_id) = fallback_model.as_deref() {
        if !is_valid_model_id(model_id) {
            return Err(PolicyDenialCode::EUnavailable);
        }
    }

    let receipt_note = Some(if degraded {
        format!(
            "routed {} -> {}: primary cli hit {}",
            tier,
            served_tier,
            trigger.as_str()
        )
    } else {
        format!(
            "routed {} via fallback {}: primary cli hit {}",
            tier,
            fallback_cli,
            trigger.as_str()
        )
    });

    attempts.push(FallbackAttempt {
        cli: fallback_cli.clone(),
        model: fallback_model.clone(),
        trigger: Some(trigger),
        outcome: if degraded {
            "selected_degraded".to_string()
        } else {
            "selected".to_string()
        },
    });

    let decision = RoutingDecision {
        tier: served_tier,
        score,
        cli: fallback_cli.clone(),
        model: fallback_model.clone(),
        used_fallback: true,
        fallback_trigger: Some(trigger),
        degraded,
        receipt_note,
    };
    let audit = RoutingAuditEvent {
        event_type: "routing".to_string(),
        tier: served_tier,
        signals: signals.clone(),
        score,
        cli: fallback_cli.clone(),
        model: fallback_model,
        fallback_attempts: attempts,
        detection_snapshot_hash: config.detection_snapshot_hash,
        config_version: config.config_version,
        degraded,
    };
    Ok((decision, audit))
}
