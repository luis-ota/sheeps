//! Bundled model catalogs for the `f0` brain screen.
//!
//! These tables are configuration defaults shipped with the release, not
//! runtime data: onboarding never downloads a catalog, never probes an engine
//! over the network and never reads prompt text. A catalog may be replaced by
//! a human-edited list later; the engine itself is still the authority for
//! what it can serve at run time.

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

/// Bundled catalog of one engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EngineCatalog {
    /// Stable engine id (`opencode`, `claude`, ...).
    pub engine: &'static str,
    /// Models offered for `simple`, cheapest first.
    pub simple: &'static [&'static str],
    /// Models offered for `medium`, default first.
    pub medium: &'static [&'static str],
    /// Models offered for `complex`, strongest first.
    pub complex: &'static [&'static str],
}

impl EngineCatalog {
    /// Options for one tier, in presentation order.
    pub fn options(self, tier: ModelTier) -> &'static [&'static str] {
        match tier {
            ModelTier::Simple => self.simple,
            ModelTier::Medium => self.medium,
            ModelTier::Complex => self.complex,
        }
    }

    /// Default model for one tier.
    pub fn default_for(self, tier: ModelTier) -> Option<&'static str> {
        self.options(tier).first().copied()
    }

    /// A catalog can serve the three tiers only when every tier is concrete.
    /// This is the rule that refuses a fallback CLI without a usable catalog.
    pub fn serves_tiers(self) -> bool {
        TIERS.iter().all(|tier| self.default_for(*tier).is_some())
    }
}

/// Catalog bundled with this build. Empty tiers mean "no local catalog".
pub const CATALOGS: &[EngineCatalog] = &[
    EngineCatalog {
        engine: "opencode",
        simple: &["glm-5.3-flash", "deepseek-v4.1-flash", "claude-haiku-5.5"],
        medium: &["deepseek-v4.1-flash", "glm-5.3-flash", "kimi-k2.7-code"],
        complex: &["deepseek-v4-pro", "kimi-k2.7-code", "deepseek-v4.1-flash"],
    },
    EngineCatalog {
        engine: "claude",
        simple: &["claude-haiku-5.5", "claude-sonnet-5"],
        medium: &["claude-sonnet-5", "claude-opus-5"],
        complex: &["claude-opus-5", "claude-sonnet-5"],
    },
    EngineCatalog {
        engine: "codex",
        simple: &["gpt-6-mini", "gpt-6-luna"],
        medium: &["gpt-6-luna", "gpt-6"],
        complex: &["gpt-6-sol", "gpt-6"],
    },
    EngineCatalog {
        engine: "gemini",
        simple: &["gemini-3-flash", "gemini-3-pro"],
        medium: &["gemini-3-pro"],
        complex: &["gemini-3-ultra", "gemini-3-pro"],
    },
];

/// Catalog of an engine, when one is bundled.
pub fn catalog(engine: &str) -> Option<&'static EngineCatalog> {
    CATALOGS.iter().find(|item| item.engine == engine)
}

/// Whether an engine can serve `simple`, `medium` and `complex` from its own
/// bundled catalog. An engine without a catalog is refused as a fallback
/// instead of degrading silently.
pub fn can_serve_tiers(engine: &str) -> bool {
    catalog(engine).is_some_and(|item| item.serves_tiers())
}

/// Options for one tier, empty when the catalog is unavailable.
pub fn options_for(engine: &str, tier: ModelTier) -> Vec<&'static str> {
    catalog(engine)
        .map(|item| item.options(tier).to_vec())
        .unwrap_or_default()
}

/// One concrete model per tier.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModelPlan {
    /// Model used for `simple`.
    pub simple: String,
    /// Model used for `medium`.
    pub medium: String,
    /// Model used for `complex`.
    pub complex: String,
}

impl ModelPlan {
    /// Catalog defaults for an engine. `None` means no bundled catalog, so the
    /// screen must collapse the tiers to the CLI default (`degraded`).
    pub fn defaults(engine: &str) -> Option<Self> {
        let catalog = catalog(engine)?;
        if !catalog.serves_tiers() {
            return None;
        }
        Some(Self {
            simple: catalog.default_for(ModelTier::Simple)?.to_owned(),
            medium: catalog.default_for(ModelTier::Medium)?.to_owned(),
            complex: catalog.default_for(ModelTier::Complex)?.to_owned(),
        })
    }

    /// Same concrete model for every tier, used when the catalog is missing.
    pub fn uniform(engine: &str) -> Self {
        let model = format!("{engine} default");
        Self {
            simple: model.clone(),
            medium: model.clone(),
            complex: model,
        }
    }

    /// Model of one tier.
    pub fn get(&self, tier: ModelTier) -> &str {
        match tier {
            ModelTier::Simple => &self.simple,
            ModelTier::Medium => &self.medium,
            ModelTier::Complex => &self.complex,
        }
    }

    /// Replaces one tier.
    pub fn set(&mut self, tier: ModelTier, model: impl Into<String>) {
        let model = model.into();
        match tier {
            ModelTier::Simple => self.simple = model,
            ModelTier::Medium => self.medium = model,
            ModelTier::Complex => self.complex = model,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_bundled_model_is_a_concrete_lowercase_id() {
        for catalog in CATALOGS {
            assert_eq!(catalog.engine, catalog.engine.to_lowercase());
            for tier in TIERS {
                let options = catalog.options(tier);
                assert!(!options.is_empty(), "{catalog:?} {tier:?}");
                for model in options {
                    assert!(!model.trim().is_empty());
                    assert_eq!(*model, model.to_lowercase(), "model id is not lowercase");
                }
            }
        }
    }

    #[test]
    fn opencode_defaults_match_the_product_reference() {
        let plan = ModelPlan::defaults("opencode").expect("catalog");
        assert_eq!(plan.simple, "glm-5.3-flash");
        assert_eq!(plan.medium, "deepseek-v4.1-flash");
        assert_eq!(plan.complex, "deepseek-v4-pro");
    }

    #[test]
    fn engine_without_catalog_collapses_to_one_default() {
        assert!(ModelPlan::defaults("aider").is_none());
        assert!(!can_serve_tiers("aider"));
        let plan = ModelPlan::uniform("aider");
        assert_eq!(plan.simple, "aider default");
        assert_eq!(plan.get(ModelTier::Complex), "aider default");
    }

    #[test]
    fn setting_a_tier_only_changes_that_tier() {
        let mut plan = ModelPlan::defaults("claude").expect("catalog");
        let before = plan.medium.clone();
        plan.set(ModelTier::Simple, "claude-haiku-5.5");
        assert_eq!(plan.medium, before);
        assert_eq!(plan.get(ModelTier::Simple), "claude-haiku-5.5");
    }
}
