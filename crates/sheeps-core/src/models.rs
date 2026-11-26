//! Model selections for the `f0` brain screen.
//!
//! There is no bundled model catalog: model ids come from the selected CLI's
//! local configuration, an existing sheeps config, or a local catalog file.
//! `None` means "use the cli default" and is never persisted as a made-up id.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// One size of task the capataz routes to a model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ModelTier {
    /// Most turns, short answers and tool-call chatter.
    Simple,
    /// Planning, ordinary work and proposals.
    Medium,
    /// Long plans, reviews and migrations.
    Complex,
}

impl ModelTier {
    /// Stable, lowercase wire value.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Simple => "simple",
            Self::Medium => "medium",
            Self::Complex => "complex",
        }
    }

    /// Short lowercase hint shown next to the row.
    pub const fn hint(self) -> &'static str {
        match self {
            Self::Simple => "cheap and fast, most turns",
            Self::Medium => "default for planning and work",
            Self::Complex => "long plans, reviews, migrations",
        }
    }
}

impl std::fmt::Display for ModelTier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The three tiers, in the fixed screen order.
pub const TIERS: [ModelTier; 3] = [ModelTier::Simple, ModelTier::Medium, ModelTier::Complex];

/// One optional model override per tier.
///
/// Model ids are opaque, case-sensitive third-party values. `None` delegates
/// the choice to the CLI instead of inventing a model name.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModelPlan {
    /// Model used for `simple`, or the CLI default.
    pub simple: Option<String>,
    /// Model used for `medium`, or the CLI default.
    pub medium: Option<String>,
    /// Model used for `complex`, or the CLI default.
    pub complex: Option<String>,
}

impl ModelPlan {
    /// Uses one observed model for every tier. With no observed model, every
    /// tier delegates to the CLI default.
    pub fn uniform(model: Option<String>) -> Self {
        Self {
            simple: model.clone(),
            medium: model.clone(),
            complex: model,
        }
    }

    /// Model of one tier, when an override was observed or chosen.
    pub fn get(&self, tier: ModelTier) -> Option<&str> {
        match tier {
            ModelTier::Simple => self.simple.as_deref(),
            ModelTier::Medium => self.medium.as_deref(),
            ModelTier::Complex => self.complex.as_deref(),
        }
    }

    /// Replaces one tier. `None` restores the CLI default.
    pub fn set(&mut self, tier: ModelTier, model: Option<String>) {
        match tier {
            ModelTier::Simple => self.simple = model,
            ModelTier::Medium => self.medium = model,
            ModelTier::Complex => self.complex = model,
        }
    }

    /// Whether any tier has a concrete override.
    pub fn has_override(&self) -> bool {
        TIERS.iter().any(|tier| self.get(*tier).is_some())
    }
}

/// Whether a model id is safe to persist and render as one opaque token.
pub fn is_valid_model_id(model: &str) -> bool {
    !model.is_empty()
        && !model.contains("..")
        && model.len() <= 256
        && model.chars().all(|ch| {
            ch.is_ascii_alphanumeric()
                || matches!(ch, '-' | '_' | '.' | ':' | '/' | '#' | '@' | '+')
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_default_model_is_invented() {
        let plan = ModelPlan::default();
        assert!(!plan.has_override());
        assert_eq!(plan.get(ModelTier::Simple), None);
        let encoded = serde_json::to_string(&plan).expect("encode");
        assert!(!encoded.contains("default"));
    }

    #[test]
    fn one_observed_model_can_serve_every_tier() {
        let plan = ModelPlan::uniform(Some("provider/model#high".to_owned()));
        assert_eq!(plan.get(ModelTier::Simple), Some("provider/model#high"));
        assert_eq!(plan.get(ModelTier::Complex), Some("provider/model#high"));
    }

    #[test]
    fn setting_a_tier_only_changes_that_tier() {
        let mut plan = ModelPlan::uniform(Some("model-a".to_owned()));
        plan.set(ModelTier::Simple, None);
        assert_eq!(plan.get(ModelTier::Simple), None);
        assert_eq!(plan.get(ModelTier::Medium), Some("model-a"));
    }

    #[test]
    fn model_ids_are_opaque_but_single_line() {
        assert!(is_valid_model_id("opendesign/GLM-5.3-Flash#high"));
        assert!(is_valid_model_id("ollama/qwen3:8b"));
        for bad in ["", "two models", "model\n", "model`id", "../model"] {
            assert!(!is_valid_model_id(bad), "{bad:?} was accepted");
        }
    }
}
