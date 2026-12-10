//! Strict TOML configuration (docs/engineering/foundation.md §8).
//!
//! Layered precedence (`CLI > environment > project > global > defaults`) with
//! per-key origin tracking, side-effect-free validation, `deny_unknown_fields`
//! and JSON Schema generation from the Rust types. Nothing in this module reads
//! files or the process environment: callers pass layer contents in.

use std::collections::BTreeMap;
use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::integrations::IntegrationsConfig;
use crate::models::ModelPlan;
use crate::onboarding::{Confidence, DetectionSource, OnboardingState, SignalScore};
use crate::proposal::SetupSheep;
use crate::time::Timestamp;

/// Configuration shared by the TUI and the CLI.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UiConfig {
    /// Key combination that opens the TUI command prefix, for example
    /// `ctrl+space` or `ctrl+b`.
    #[serde(default)]
    pub leader: Option<String>,
}

/// Identity of the local flock (one installation, one owner).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FlockConfig {
    /// ULID generated once at onboarding.
    pub id: String,
}

/// Workspace created by onboarding from the current directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceConfig {
    /// ULID of the workspace.
    pub id: String,
    /// Lowercase display name.
    pub name: String,
}

/// First pasture of the workspace: a path on this machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PastureConfig {
    /// Resolved absolute path.
    pub path: String,
    /// Machine name reported by the environment.
    pub machine: String,
    /// Default fence applied to runs in this pasture.
    pub fence: String,
}

/// Engine selection and the evidence that produced it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EngineConfig {
    /// Engine id used by default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
    /// Detection summary written by onboarding and refreshed by `doctor`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detection: Option<DetectionSummary>,
}

/// Serializable evidence behind the engine choice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DetectionSummary {
    /// Capped 0-100 score.
    pub score: u32,
    /// Confidence of the recommendation.
    pub confidence: Confidence,
    /// Score difference against the runner-up.
    pub margin: u32,
    /// Where the choice came from.
    pub source: DetectionSource,
    /// Chosen engine id.
    pub chosen: String,
    /// Credential was present at detection time.
    pub authenticated: bool,
    /// The login was not checked by sheeps and is confirmed by the person in
    /// the engine's own CLI. Absent in configs written before this field.
    #[serde(default, skip_serializing_if = "is_false")]
    pub login_unchecked: bool,
    /// Session artifacts changed in the last 7 days.
    pub sessions_7d: u32,
    /// Session artifacts changed in the last 30 days.
    pub sessions_30d: u32,
    /// Newest session artifact, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_session: Option<Timestamp>,
    /// Per-signal points.
    pub signals: Vec<SignalScore>,
    /// Time spent collecting evidence.
    pub elapsed_ms: u64,
    /// Detection timestamp.
    pub detected_at: Timestamp,
}

/// Capataz (`bento`) identity and its own limits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BentoConfig {
    /// Internal id, always `capataz`.
    pub id: String,
    /// Lowercase display name.
    pub display_name: String,
    /// Engine used by Bento.
    pub engine: String,
    /// Fence applied to Bento; onboarding only writes `read`.
    pub fence: String,
    /// Delivery phase; onboarding only writes `f0`.
    pub phase: String,
    /// The one model plan written by the brain screen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub models: Option<ModelPlan>,
    /// Second authenticated CLI used when the brain exits. Absence means no
    /// fallback; there is no `none` sentinel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_cli: Option<String>,
    /// Explicit denials. Absence of a capability is the default.
    pub policy: BentoPolicy,
}

impl BentoConfig {
    /// Configuration written by `f0` onboarding: read-only, no approvals,
    /// no shell and no raw herdr socket.
    pub fn f0(engine: impl Into<String>) -> Self {
        Self {
            id: "capataz".to_owned(),
            display_name: crate::onboarding::DEFAULT_BENTO_NAME.to_owned(),
            engine: engine.into(),
            fence: "read".to_owned(),
            phase: "f0".to_owned(),
            models: None,
            fallback_cli: None,
            policy: BentoPolicy::f0(),
        }
    }

    /// Pins the one model plan from the bundled catalog.
    pub fn with_models(mut self, plan: &ModelPlan) -> Self {
        self.models = Some(plan.clone());
        self
    }

    /// Pins the fallback CLI. `None` means no fallback at all.
    pub fn with_fallback(mut self, fallback: Option<&str>) -> Self {
        self.fallback_cli = fallback.map(str::to_lowercase);
        self
    }

    /// Whether this configuration grants any destructive mutation.
    pub fn grants_destructive_mutation(&self) -> bool {
        self.fence != "read"
            || self.policy.destructive != "deny"
            || self.policy.self_approval
            || self.policy.gate_approval
            || self.policy.shell
            || self.policy.raw_hc
            || self
                .policy
                .allowed_classes
                .iter()
                .any(|class| class != "a0")
    }
}

/// What Bento may do in `f0`. Every permissive flag defaults to false.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BentoPolicy {
    /// Capability classes; `f0` allows only `a0` (reads).
    pub allowed_classes: Vec<String>,
    /// Destructive actions are always denied at this phase.
    pub destructive: String,
    /// Bento cannot approve its own proposals.
    pub self_approval: bool,
    /// Bento cannot approve any gate.
    pub gate_approval: bool,
    /// No shell access.
    pub shell: bool,
    /// No raw `hc` socket access.
    pub raw_hc: bool,
    /// Mutation budget from the product spec.
    pub max_open_proposals: u8,
}

impl BentoPolicy {
    /// Read-only policy written by onboarding.
    pub fn f0() -> Self {
        Self {
            allowed_classes: vec!["a0".to_owned()],
            destructive: "deny".to_owned(),
            self_approval: false,
            gate_approval: false,
            shell: false,
            raw_hc: false,
            max_open_proposals: 3,
        }
    }
}

/// Onboarding draft and resume point.
///
/// A draft never creates a workspace, channel or sheep. The single
/// [`OnboardingState`] moves to `done` only when the human accepts the p1
/// card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetupConfig {
    /// The one onboarding state.
    pub state: OnboardingState,
    /// One-line project description typed by the human.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// Suggested workspace name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    /// Suggested work channels, without `#`.
    #[serde(default)]
    pub channels: Vec<String>,
    /// Suggested sheep, the same type the proposal uses.
    #[serde(default)]
    pub sheep: Vec<SetupSheep>,
    /// Whether bots may talk inside shared channels.
    #[serde(default)]
    pub bots_talk: bool,
    /// Last time the draft changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<Timestamp>,
}

impl SetupConfig {
    /// Empty draft at one onboarding state.
    pub fn new(state: OnboardingState) -> Self {
        Self {
            state,
            project: None,
            workspace: None,
            channels: Vec::new(),
            sheep: Vec::new(),
            bots_talk: false,
            updated_at: None,
        }
    }

    /// Whether the human accepted the confirmation card.
    pub fn is_confirmed(&self) -> bool {
        self.state.is_done()
    }
}

/// Rate and quota limit handling preferences.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LimitsConfig {
    /// Automatically continue runs when a 5h, weekly, or tool rate/quota limit
    /// resets. Disabled by default (`false`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub auto_continue: bool,
}

impl LimitsConfig {
    /// Whether every field holds its default value.
    pub fn is_default(&self) -> bool {
        !self.auto_continue
    }
}

/// `[herdr]` block: which Herdr session to drive and the oldest accepted core.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct HerdrConfig {
    /// Herdr session name.
    pub session: String,
    /// Minimum `herdr-core` version the coordinator accepts.
    pub minimum_core_version: String,
}

impl Default for HerdrConfig {
    fn default() -> Self {
        Self {
            session: "default".to_owned(),
            minimum_core_version: "0.1.22".to_owned(),
        }
    }
}

/// `[coordinator]` block: concurrency and restart policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct CoordinatorConfig {
    /// Maximum bots running at the same time.
    pub max_concurrent_bots: u32,
    /// Restart backoff schedule in seconds; the last value repeats.
    pub restart_backoff_seconds: Vec<u64>,
}

impl Default for CoordinatorConfig {
    fn default() -> Self {
        Self {
            max_concurrent_bots: 8,
            restart_backoff_seconds: vec![5, 15, 60],
        }
    }
}

/// `[secrets]` block: where secret values live. Values are never in TOML.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct SecretsConfig {
    /// Secret provider id: `system-keyring` or the explicit opt-in `env`.
    pub provider: String,
}

impl Default for SecretsConfig {
    fn default() -> Self {
        Self {
            provider: "system-keyring".to_owned(),
        }
    }
}

/// `[updates]` block: release channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct UpdatesConfig {
    /// Release channel: `stable`, `beta` or `nightly`.
    pub channel: String,
}

impl Default for UpdatesConfig {
    fn default() -> Self {
        Self {
            channel: "stable".to_owned(),
        }
    }
}

/// `[brain]` block: main-brain CLI and the three model tiers.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct BrainConfig {
    /// Main-brain CLI that runs Bento.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cli: Option<String>,
    /// Cheap model: classification, short answers, summaries.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub simple_model: Option<String>,
    /// Everyday model: reading state, drafting a plan.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub medium_model: Option<String>,
    /// Planning, large diffs, risky reviews.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub complex_model: Option<String>,
    /// Second CLI used only when the primary is unavailable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback_cli: Option<String>,
    /// Deterministic complexity-router thresholds.
    #[serde(skip_serializing_if = "is_default")]
    pub routing: BrainRoutingConfig,
}

/// `[brain.routing]` block: deterministic complexity-router thresholds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct BrainRoutingConfig {
    /// Inputs up to this many tokens may use the simple tier.
    pub simple_max_input_tokens: u32,
    /// Plans with at least this many steps use the complex tier.
    pub complex_min_plan_steps: u32,
    /// Record a routing audit event for every turn.
    pub audit: bool,
}

impl Default for BrainRoutingConfig {
    fn default() -> Self {
        Self {
            simple_max_input_tokens: 8000,
            complex_min_plan_steps: 4,
            audit: true,
        }
    }
}

/// Per-sheep `bots/<name>.toml` file. Same tier keys as `[brain]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BotFileConfig {
    /// Version of the configuration schema.
    #[serde(
        default = "default_schema_version",
        deserialize_with = "deserialize_schema_version"
    )]
    pub schema_version: u32,
    /// Sheep name; defaults to the file stem when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// CLI this sheep runs on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cli: Option<String>,
    /// Single model for this sheep.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Simple-tier model override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub simple_model: Option<String>,
    /// Medium-tier model override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub medium_model: Option<String>,
    /// Complex-tier model override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub complex_model: Option<String>,
    /// Fence applied to this sheep's runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fence: Option<String>,
    /// Relative path of the prompt file (`prompts/*.md`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
}

impl BotFileConfig {
    /// Parses a `bots/<name>.toml` document in memory.
    pub fn parse_toml(input: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(input)
    }

    /// Side-effect-free semantic validation.
    pub fn validate(&self) -> Result<(), Vec<String>> {
        let mut problems = Vec::new();
        for (field, value) in [
            ("name", &self.name),
            ("cli", &self.cli),
            ("model", &self.model),
            ("simple_model", &self.simple_model),
            ("medium_model", &self.medium_model),
            ("complex_model", &self.complex_model),
            ("fence", &self.fence),
            ("prompt", &self.prompt),
        ] {
            if value.as_deref().is_some_and(|v| v.trim().is_empty()) {
                problems.push(format!("{field} must not be empty"));
            }
        }
        if let Some(prompt) = &self.prompt
            && (prompt.starts_with('/') || prompt.split('/').any(|part| part == ".."))
        {
            problems.push("prompt must be a relative path inside the project".to_owned());
        }
        finish(problems)
    }

    /// JSON Schema of `bots/<name>.toml`.
    pub fn json_schema() -> serde_json::Value {
        schema_value(&schemars::schema_for!(BotFileConfig))
    }
}

/// Where the effective value of a configuration key came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigOrigin {
    /// Built-in default.
    Default,
    /// Global `config.toml`.
    Global,
    /// Project `sheeps.toml`.
    Project,
    /// `SHEEPS_*` environment variable.
    Env,
    /// Command-line override.
    Cli,
}

impl ConfigOrigin {
    /// Stable lowercase label.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Global => "global",
            Self::Project => "project",
            Self::Env => "env",
            Self::Cli => "cli",
        }
    }
}

impl fmt::Display for ConfigOrigin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Failure while resolving or validating configuration layers.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ConfigError {
    /// A layer is not valid TOML or an override has an invalid key.
    #[error("{layer} layer: {message}")]
    Layer {
        /// Layer label.
        layer: ConfigOrigin,
        /// Parser message (never includes values beyond the parser's own excerpt).
        message: String,
    },
    /// The merged document does not match the schema.
    #[error("invalid configuration: {0}")]
    Schema(String),
    /// Semantic validation failed.
    #[error("configuration is invalid: {}", .0.join("; "))]
    Invalid(Vec<String>),
}

/// Raw contents of every layer. Callers read files and the environment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConfigLayers {
    /// Contents of the global `config.toml`.
    pub global: Option<String>,
    /// Contents of the project `sheeps.toml`.
    pub project: Option<String>,
    /// Environment pairs; only `SHEEPS_<SECTION>__<KEY>` names are used, e.g.
    /// `SHEEPS_COORDINATOR__MAX_CONCURRENT_BOTS=4`.
    pub env: Vec<(String, String)>,
    /// CLI overrides as dotted keys, e.g. `coordinator.max_concurrent_bots`.
    pub cli: Vec<(String, String)>,
}

/// Effective configuration plus the origin of every key present in a layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedConfig {
    /// Merged, validated configuration.
    pub config: SheepsConfig,
    /// Origin by dotted key path. Keys absent here come from defaults.
    pub origins: BTreeMap<String, ConfigOrigin>,
}

impl ResolvedConfig {
    /// Origin of a dotted key path; unknown keys report [`ConfigOrigin::Default`].
    pub fn origin(&self, path: &str) -> ConfigOrigin {
        self.origins
            .get(path)
            .copied()
            .unwrap_or(ConfigOrigin::Default)
    }
}

const ENV_PREFIX: &str = "SHEEPS_";
const ENV_SEPARATOR: &str = "__";

/// Merges layers with `CLI > env > project > global > defaults` precedence.
pub fn resolve_config(layers: &ConfigLayers) -> Result<ResolvedConfig, ConfigError> {
    let mut merged = toml::Table::new();
    let mut origins = BTreeMap::new();

    let defaults = toml::Table::try_from(SheepsConfig::default())
        .map_err(|err| ConfigError::Schema(err.to_string()))?;
    apply_layer(&mut merged, &mut origins, defaults, ConfigOrigin::Default);

    for (origin, text) in [
        (ConfigOrigin::Global, layers.global.as_deref()),
        (ConfigOrigin::Project, layers.project.as_deref()),
    ] {
        if let Some(text) = text {
            let table: toml::Table = toml::from_str(text).map_err(|err| ConfigError::Layer {
                layer: origin,
                message: err.to_string(),
            })?;
            apply_layer(&mut merged, &mut origins, table, origin);
        }
    }

    let env_table = overrides_table(
        layers.env.iter().filter_map(|(name, value)| {
            let rest = name.strip_prefix(ENV_PREFIX)?;
            rest.contains(ENV_SEPARATOR).then(|| {
                (
                    rest.to_ascii_lowercase().replace(ENV_SEPARATOR, "."),
                    value.as_str(),
                )
            })
        }),
        ConfigOrigin::Env,
    )?;
    apply_layer(&mut merged, &mut origins, env_table, ConfigOrigin::Env);

    let cli_table = overrides_table(
        layers
            .cli
            .iter()
            .map(|(key, value)| (key.clone(), value.as_str())),
        ConfigOrigin::Cli,
    )?;
    apply_layer(&mut merged, &mut origins, cli_table, ConfigOrigin::Cli);

    let config: SheepsConfig = toml::Value::Table(merged)
        .try_into()
        .map_err(|err: toml::de::Error| ConfigError::Schema(err.to_string()))?;
    config.validate().map_err(ConfigError::Invalid)?;
    Ok(ResolvedConfig { config, origins })
}

fn overrides_table<'a>(
    pairs: impl Iterator<Item = (String, &'a str)>,
    layer: ConfigOrigin,
) -> Result<toml::Table, ConfigError> {
    let mut table = toml::Table::new();
    for (key, raw) in pairs {
        let parts: Vec<&str> = key.split('.').collect();
        if parts.iter().any(|part| part.is_empty()) {
            return Err(ConfigError::Layer {
                layer,
                message: "empty key segment in override".to_owned(),
            });
        }
        let value = parse_override_value(raw);
        let mut cursor = &mut table;
        for part in &parts[..parts.len() - 1] {
            let entry = cursor
                .entry((*part).to_owned())
                .or_insert_with(|| toml::Value::Table(toml::Table::new()));
            cursor = match entry {
                toml::Value::Table(inner) => inner,
                _ => {
                    return Err(ConfigError::Layer {
                        layer,
                        message: "conflicting override keys".to_owned(),
                    });
                }
            };
        }
        cursor.insert(parts[parts.len() - 1].to_owned(), value);
    }
    Ok(table)
}

/// Parses an override as a TOML value, falling back to a plain string.
fn parse_override_value(raw: &str) -> toml::Value {
    toml::from_str::<toml::Table>(&format!("v = {raw}"))
        .ok()
        .and_then(|mut table| table.remove("v"))
        .unwrap_or_else(|| toml::Value::String(raw.to_owned()))
}

fn apply_layer(
    base: &mut toml::Table,
    origins: &mut BTreeMap<String, ConfigOrigin>,
    layer: toml::Table,
    origin: ConfigOrigin,
) {
    merge_table(base, layer, origin, "", origins);
}

fn merge_table(
    base: &mut toml::Table,
    layer: toml::Table,
    origin: ConfigOrigin,
    prefix: &str,
    origins: &mut BTreeMap<String, ConfigOrigin>,
) {
    for (key, value) in layer {
        let path = if prefix.is_empty() {
            key.clone()
        } else {
            format!("{prefix}.{key}")
        };
        match value {
            toml::Value::Table(inner) => match base.get_mut(&key) {
                Some(toml::Value::Table(existing)) => {
                    merge_table(existing, inner, origin, &path, origins);
                }
                _ => {
                    origins.remove(&path);
                    let mut fresh = toml::Table::new();
                    merge_table(&mut fresh, inner, origin, &path, origins);
                    base.insert(key, toml::Value::Table(fresh));
                }
            },
            leaf => {
                let child_prefix = format!("{path}.");
                origins.retain(|existing, _| !existing.starts_with(&child_prefix));
                origins.insert(path, origin);
                base.insert(key, leaf);
            }
        }
    }
}

fn finish(problems: Vec<String>) -> Result<(), Vec<String>> {
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems)
    }
}

fn schema_value(schema: &schemars::Schema) -> serde_json::Value {
    serde_json::to_value(schema).unwrap_or(serde_json::Value::Null)
}

fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

/// Root configuration of Sheeps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SheepsConfig {
    /// Version of the configuration schema.
    #[serde(
        default = "default_schema_version",
        deserialize_with = "deserialize_schema_version"
    )]
    pub schema_version: u32,
    /// Interactive UI preferences.
    #[serde(default)]
    pub ui: UiConfig,
    /// Local flock identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flock: Option<FlockConfig>,
    /// Workspace created by onboarding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<WorkspaceConfig>,
    /// First pasture of that workspace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pasture: Option<PastureConfig>,
    /// Engine choice and evidence.
    #[serde(default)]
    pub engine: EngineConfig,
    /// Capataz identity and limits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bento: Option<BentoConfig>,
    /// Onboarding draft and resume point.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup: Option<SetupConfig>,
    /// Owner grants for third-party integrations. Never holds credentials.
    #[serde(default, skip_serializing_if = "IntegrationsConfig::is_default")]
    pub integrations: IntegrationsConfig,
    /// Rate and quota limit handling preferences.
    #[serde(default, skip_serializing_if = "LimitsConfig::is_default")]
    pub limits: LimitsConfig,
    /// Herdr session and minimum core version.
    #[serde(default, skip_serializing_if = "is_default")]
    pub herdr: HerdrConfig,
    /// Concurrency and restart policy.
    #[serde(default, skip_serializing_if = "is_default")]
    pub coordinator: CoordinatorConfig,
    /// Secret provider selection. Never holds secret values.
    #[serde(default, skip_serializing_if = "is_default")]
    pub secrets: SecretsConfig,
    /// Release channel.
    #[serde(default, skip_serializing_if = "is_default")]
    pub updates: UpdatesConfig,
    /// Main-brain CLI, model tiers and routing thresholds.
    #[serde(default, skip_serializing_if = "is_default")]
    pub brain: BrainConfig,
}

impl Default for SheepsConfig {
    fn default() -> Self {
        Self {
            schema_version: default_schema_version(),
            ui: UiConfig::default(),
            flock: None,
            workspace: None,
            pasture: None,
            engine: EngineConfig::default(),
            bento: None,
            setup: None,
            integrations: IntegrationsConfig::default(),
            limits: LimitsConfig::default(),
            herdr: HerdrConfig::default(),
            coordinator: CoordinatorConfig::default(),
            secrets: SecretsConfig::default(),
            updates: UpdatesConfig::default(),
            brain: BrainConfig::default(),
        }
    }
}

impl SheepsConfig {
    /// Parses TOML in memory. No file is read at this layer.
    pub fn parse_toml(input: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(input)
    }

    /// Side-effect-free semantic validation. Reads no files or environment.
    pub fn validate(&self) -> Result<(), Vec<String>> {
        let mut problems = Vec::new();
        if self.schema_version != 1 {
            problems.push(format!(
                "unsupported schema_version {}; expected 1",
                self.schema_version
            ));
        }
        if self.herdr.session.trim().is_empty() {
            problems.push("herdr.session must not be empty".to_owned());
        }
        if !is_dotted_version(&self.herdr.minimum_core_version) {
            problems.push("herdr.minimum_core_version must look like 0.1.22".to_owned());
        }
        if self.coordinator.max_concurrent_bots == 0 {
            problems.push("coordinator.max_concurrent_bots must be at least 1".to_owned());
        }
        if self.coordinator.restart_backoff_seconds.is_empty()
            || self.coordinator.restart_backoff_seconds.contains(&0)
        {
            problems.push(
                "coordinator.restart_backoff_seconds must be non-empty and positive".to_owned(),
            );
        }
        if !matches!(self.secrets.provider.as_str(), "system-keyring" | "env") {
            problems.push("secrets.provider must be `system-keyring` or `env`".to_owned());
        }
        if !matches!(self.updates.channel.as_str(), "stable" | "beta" | "nightly") {
            problems.push("updates.channel must be `stable`, `beta` or `nightly`".to_owned());
        }
        for (field, value) in [
            ("brain.cli", &self.brain.cli),
            ("brain.simple_model", &self.brain.simple_model),
            ("brain.medium_model", &self.brain.medium_model),
            ("brain.complex_model", &self.brain.complex_model),
            ("brain.fallback_cli", &self.brain.fallback_cli),
        ] {
            if value.as_deref().is_some_and(|v| v.trim().is_empty()) {
                problems.push(format!("{field} must not be empty"));
            }
        }
        if self.brain.fallback_cli.is_some() && self.brain.fallback_cli == self.brain.cli {
            problems.push("brain.fallback_cli must differ from brain.cli".to_owned());
        }
        if self.brain.routing.simple_max_input_tokens == 0 {
            problems.push("brain.routing.simple_max_input_tokens must be at least 1".to_owned());
        }
        if self.brain.routing.complex_min_plan_steps == 0 {
            problems.push("brain.routing.complex_min_plan_steps must be at least 1".to_owned());
        }
        if let Err(message) = self.integrations.validate() {
            problems.push(message);
        }
        finish(problems)
    }

    /// JSON Schema of the root configuration, generated from the Rust types.
    pub fn json_schema() -> serde_json::Value {
        schema_value(&schemars::schema_for!(SheepsConfig))
    }
}

fn is_dotted_version(value: &str) -> bool {
    let parts: Vec<&str> = value.split('.').collect();
    parts.len() >= 2
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn default_schema_version() -> u32 {
    1
}

fn deserialize_schema_version<'de, D>(deserializer: D) -> Result<u32, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let version = u32::deserialize(deserializer)?;
    if version != 1 {
        return Err(serde::de::Error::custom(format!(
            "unsupported schema_version {version}; expected 1"
        )));
    }
    Ok(version)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_minimal_config() {
        let cfg = SheepsConfig::parse_toml("schema_version = 1").expect("minimal config is valid");
        assert_eq!(cfg.schema_version, 1);
    }

    #[test]
    fn defaults_when_key_is_missing() {
        let cfg = SheepsConfig::parse_toml("").expect("empty config uses defaults");
        assert_eq!(cfg.schema_version, 1);
    }

    #[test]
    fn rejects_unsupported_schema_version_zero() {
        let err = SheepsConfig::parse_toml("schema_version = 0")
            .expect_err("schema_version 0 must be rejected");
        assert!(
            err.to_string().contains("unsupported schema_version 0"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn rejects_unsupported_schema_version_future() {
        let err = SheepsConfig::parse_toml("schema_version = 99")
            .expect_err("schema_version 99 must be rejected");
        assert!(
            err.to_string().contains("unsupported schema_version 99"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn rejects_unknown_fields() {
        let input = "schema_version = 1\n[extra]\nx = 1\n";
        assert!(SheepsConfig::parse_toml(input).is_err());
    }

    #[test]
    fn accepts_ui_leader() {
        let cfg = SheepsConfig::parse_toml("schema_version = 1\n[ui]\nleader = \"ctrl+b\"\n")
            .expect("ui.leader is a known field");
        assert_eq!(cfg.ui.leader.as_deref(), Some("ctrl+b"));
    }

    #[test]
    fn ui_defaults_to_no_explicit_leader() {
        let cfg = SheepsConfig::parse_toml("schema_version = 1").expect("minimal config");
        assert_eq!(cfg.ui.leader, None);
    }

    #[test]
    fn f0_bento_is_read_only() {
        let bento = BentoConfig::f0("opencode");
        assert_eq!(bento.id, "capataz");
        assert_eq!(bento.display_name, "bento");
        assert_eq!(bento.fence, "read");
        assert_eq!(bento.phase, "f0");
        assert_eq!(bento.engine, "opencode");
        assert!(!bento.grants_destructive_mutation());
        assert_eq!(bento.policy.allowed_classes, vec!["a0".to_owned()]);
        assert_eq!(bento.policy.destructive, "deny");
        assert!(!bento.policy.self_approval);
        assert!(!bento.policy.gate_approval);
        assert!(!bento.policy.shell);
        assert!(!bento.policy.raw_hc);
    }

    #[test]
    fn f0_policy_detects_a_destructive_grant() {
        let mut bento = BentoConfig::f0("opencode");
        bento.fence = "write".to_owned();
        assert!(bento.grants_destructive_mutation());

        let mut bento = BentoConfig::f0("opencode");
        bento.policy.allowed_classes.push("a2".to_owned());
        assert!(bento.grants_destructive_mutation());

        let mut bento = BentoConfig::f0("opencode");
        bento.policy.gate_approval = true;
        assert!(bento.grants_destructive_mutation());
    }

    #[test]
    fn generated_config_roundtrips_through_toml() {
        let cfg = SheepsConfig {
            flock: Some(FlockConfig {
                id: "01ARZ3NDEKTSV4RRFFQ69G5FAV".to_owned(),
            }),
            workspace: Some(WorkspaceConfig {
                id: "01ARZ3NDEKTSV4RRFFQ69G5FAW".to_owned(),
                name: "sheeps".to_owned(),
            }),
            pasture: Some(PastureConfig {
                path: "/home/luis/dev/sheeps".to_owned(),
                machine: "laptop".to_owned(),
                fence: "read".to_owned(),
            }),
            engine: EngineConfig {
                default: Some("opencode".to_owned()),
                detection: None,
            },
            bento: Some(BentoConfig::f0("opencode")),
            ..SheepsConfig::default()
        };

        let encoded = toml::to_string_pretty(&cfg).expect("config serializes");
        let decoded = SheepsConfig::parse_toml(&encoded).expect("config parses");
        assert_eq!(decoded, cfg);
        assert!(!decoded.bento.unwrap().grants_destructive_mutation());
        assert!(!encoded.contains("api_key"));
        assert!(!encoded.contains("token"));
    }

    #[test]
    fn bento_pins_one_model_plan_and_an_optional_fallback() {
        let plan = ModelPlan::uniform(Some("provider/model".to_owned()));
        let bento = BentoConfig::f0("opencode")
            .with_models(&plan)
            .with_fallback(Some("claude"));
        assert_eq!(bento.models.as_ref(), Some(&plan));
        assert_eq!(bento.fallback_cli.as_deref(), Some("claude"));
        assert!(!bento.grants_destructive_mutation());

        let no_fallback = BentoConfig::f0("opencode").with_fallback(None);
        assert_eq!(no_fallback.fallback_cli, None);
        assert!(
            !toml::to_string_pretty(&no_fallback)
                .unwrap()
                .contains("none")
        );
    }

    #[test]
    fn unchecked_login_roundtrips_and_older_configs_still_parse() {
        let detection = DetectionSummary {
            score: 0,
            confidence: Confidence::Low,
            margin: 0,
            source: DetectionSource::Flag,
            chosen: "agy".to_owned(),
            authenticated: false,
            login_unchecked: true,
            sessions_7d: 0,
            sessions_30d: 0,
            last_session: None,
            signals: Vec::new(),
            elapsed_ms: 1,
            detected_at: crate::time::Timestamp::from_millis(1),
        };
        let mut cfg = SheepsConfig {
            engine: EngineConfig {
                default: Some("agy".to_owned()),
                detection: Some(detection),
            },
            ..SheepsConfig::default()
        };

        let encoded = toml::to_string_pretty(&cfg).expect("config serializes");
        assert!(encoded.contains("login_unchecked = true"), "{encoded}");
        let decoded = SheepsConfig::parse_toml(&encoded).expect("config parses");
        assert_eq!(decoded, cfg);

        // A config written before the field existed reads as "not unchecked".
        let legacy = encoded.replace("login_unchecked = true\n", "");
        let legacy_cfg = SheepsConfig::parse_toml(&legacy).expect("legacy config parses");
        assert!(!legacy_cfg.engine.detection.unwrap().login_unchecked);

        // A verified login never writes the key.
        cfg.engine.detection.as_mut().unwrap().login_unchecked = false;
        let verified = toml::to_string_pretty(&cfg).expect("config serializes");
        assert!(!verified.contains("login_unchecked"), "{verified}");
    }

    #[test]
    fn setup_draft_is_not_confirmed_and_roundtrips() {
        let mut setup = SetupConfig::new(OnboardingState::TeamChat);
        setup.workspace = Some("sheeps".to_owned());
        setup.channels = vec!["sheeps".to_owned(), "reviews".to_owned()];
        setup.sheep.push(SetupSheep {
            name: "scout".to_owned(),
            template: "repo-scout".to_owned(),
            fence: "read".to_owned(),
            channel: "sheeps".to_owned(),
            cli: "opencode".to_owned(),
            model: Some("provider/model".to_owned()),
        });
        assert!(!setup.is_confirmed());

        let cfg = SheepsConfig {
            setup: Some(setup.clone()),
            ..SheepsConfig::default()
        };
        let encoded = toml::to_string_pretty(&cfg).expect("config serializes");
        let decoded = SheepsConfig::parse_toml(&encoded).expect("config parses");
        assert_eq!(decoded.setup, Some(setup));
        assert!(encoded.contains("state = \"team_chat\""));
    }

    #[test]
    fn only_the_done_state_is_confirmed() {
        for state in [
            OnboardingState::Welcome,
            OnboardingState::CliSelect,
            OnboardingState::Brain,
            OnboardingState::TeamChat,
            OnboardingState::Proposal,
            OnboardingState::Confirming,
        ] {
            assert!(
                !SetupConfig::new(state).is_confirmed(),
                "{state} is pending"
            );
            assert!(!state.is_done());
        }
        assert!(SetupConfig::new(OnboardingState::Done).is_confirmed());
        assert!(OnboardingState::Done.is_done());
    }

    #[test]
    fn old_config_without_setup_still_parses() {
        let cfg = SheepsConfig::parse_toml(
            "schema_version = 1\n[bento]\n\
             id = \"capataz\"\ndisplay_name = \"bento\"\nengine = \"opencode\"\n\
             fence = \"read\"\nphase = \"f0\"\n\
             [bento.policy]\nallowed_classes = [\"a0\"]\ndestructive = \"deny\"\n\
             self_approval = false\ngate_approval = false\nshell = false\n\
             raw_hc = false\nmax_open_proposals = 3\n",
        )
        .expect("old config parses");
        assert!(cfg.setup.is_none());
        assert!(cfg.bento.unwrap().models.is_none());
        assert!(!cfg.limits.auto_continue);
    }

    #[test]
    fn limits_auto_continue_defaults_to_false_and_omits_default_section() {
        let cfg = SheepsConfig::default();
        assert!(!cfg.limits.auto_continue);
        assert!(cfg.limits.is_default());
        let encoded = toml::to_string_pretty(&cfg).expect("config serializes");
        assert!(!encoded.contains("[limits]"), "{encoded}");
        let decoded = SheepsConfig::parse_toml(&encoded).expect("config parses");
        assert!(!decoded.limits.auto_continue);
    }

    #[test]
    fn limits_auto_continue_roundtrips_and_rejects_unknown_fields() {
        let mut cfg = SheepsConfig::default();
        cfg.limits.auto_continue = true;
        let encoded = toml::to_string_pretty(&cfg).expect("config serializes");
        assert!(encoded.contains("[limits]"), "{encoded}");
        assert!(encoded.contains("auto_continue = true"), "{encoded}");
        let decoded = SheepsConfig::parse_toml(&encoded).expect("config parses");
        assert_eq!(decoded, cfg);
        assert!(decoded.limits.auto_continue);

        let unknown = "schema_version = 1\n[limits]\nauto_continue = true\nextra = 1\n";
        assert!(SheepsConfig::parse_toml(unknown).is_err());
    }

    #[test]
    fn new_blocks_default_and_stay_out_of_serialized_defaults() {
        let cfg = SheepsConfig::parse_toml("schema_version = 1").expect("parses");
        assert_eq!(cfg.herdr.session, "default");
        assert_eq!(cfg.coordinator.max_concurrent_bots, 8);
        assert_eq!(cfg.coordinator.restart_backoff_seconds, vec![5, 15, 60]);
        assert_eq!(cfg.secrets.provider, "system-keyring");
        assert_eq!(cfg.updates.channel, "stable");
        assert!(cfg.brain.routing.audit);
        cfg.validate().expect("defaults are valid");
        let encoded = toml::to_string_pretty(&cfg).expect("serializes");
        for table in [
            "[herdr]",
            "[coordinator]",
            "[secrets]",
            "[updates]",
            "[brain",
        ] {
            assert!(!encoded.contains(table), "{encoded}");
        }
    }

    #[test]
    fn foundation_example_parses_and_roundtrips() {
        let input = "schema_version = 1\n\
            [herdr]\nsession = \"work\"\nminimum_core_version = \"0.1.22\"\n\
            [coordinator]\nmax_concurrent_bots = 4\nrestart_backoff_seconds = [5, 15, 60]\n\
            [secrets]\nprovider = \"system-keyring\"\n\
            [updates]\nchannel = \"beta\"\n\
            [brain]\ncli = \"opencode\"\nfallback_cli = \"codex\"\nsimple_model = \"a/s\"\n\
            [brain.routing]\nsimple_max_input_tokens = 4000\ncomplex_min_plan_steps = 5\naudit = true\n";
        let cfg = SheepsConfig::parse_toml(input).expect("parses");
        cfg.validate().expect("valid");
        assert_eq!(cfg.herdr.session, "work");
        assert_eq!(cfg.brain.routing.simple_max_input_tokens, 4000);
        let encoded = toml::to_string_pretty(&cfg).expect("serializes");
        assert_eq!(SheepsConfig::parse_toml(&encoded).expect("reparses"), cfg);
    }

    #[test]
    fn new_blocks_reject_unknown_fields() {
        for input in [
            "[herdr]\nextra = 1\n",
            "[coordinator]\nextra = 1\n",
            "[secrets]\ntoken = \"x\"\n",
            "[updates]\nextra = 1\n",
            "[brain]\nextra = 1\n",
            "[brain.routing]\nextra = 1\n",
        ] {
            assert!(SheepsConfig::parse_toml(input).is_err(), "{input}");
        }
    }

    #[test]
    fn validate_reports_every_problem_without_side_effects() {
        let mut cfg = SheepsConfig::default();
        cfg.coordinator.max_concurrent_bots = 0;
        cfg.secrets.provider = "plaintext-file".to_owned();
        cfg.updates.channel = "weekly".to_owned();
        cfg.brain.cli = Some("codex".to_owned());
        cfg.brain.fallback_cli = Some("codex".to_owned());
        let problems = cfg.validate().expect_err("invalid");
        assert_eq!(problems.len(), 4, "{problems:?}");
    }

    #[test]
    fn precedence_is_cli_env_project_global_defaults() {
        let layers = ConfigLayers {
            global: Some(
                "[coordinator]\nmax_concurrent_bots = 2\n[updates]\nchannel = \"beta\"\n\
                 [herdr]\nsession = \"global\"\n[secrets]\nprovider = \"env\"\n"
                    .to_owned(),
            ),
            project: Some(
                "[coordinator]\nmax_concurrent_bots = 3\n[herdr]\nsession = \"project\"\n\
                 [updates]\nchannel = \"nightly\"\n"
                    .to_owned(),
            ),
            env: vec![
                (
                    "SHEEPS_COORDINATOR__MAX_CONCURRENT_BOTS".to_owned(),
                    "5".to_owned(),
                ),
                ("SHEEPS_UPDATES__CHANNEL".to_owned(), "stable".to_owned()),
                ("SHEEPS_CONFIG_DIR".to_owned(), "/ignored".to_owned()),
                ("HOME".to_owned(), "/ignored".to_owned()),
            ],
            cli: vec![("coordinator.max_concurrent_bots".to_owned(), "6".to_owned())],
        };
        let resolved = resolve_config(&layers).expect("resolves");
        let cfg = &resolved.config;
        assert_eq!(cfg.coordinator.max_concurrent_bots, 6);
        assert_eq!(
            resolved.origin("coordinator.max_concurrent_bots"),
            ConfigOrigin::Cli
        );
        assert_eq!(cfg.updates.channel, "stable");
        assert_eq!(resolved.origin("updates.channel"), ConfigOrigin::Env);
        assert_eq!(cfg.herdr.session, "project");
        assert_eq!(resolved.origin("herdr.session"), ConfigOrigin::Project);
        assert_eq!(cfg.secrets.provider, "env");
        assert_eq!(resolved.origin("secrets.provider"), ConfigOrigin::Global);
        assert_eq!(
            resolved.origin("herdr.minimum_core_version"),
            ConfigOrigin::Default
        );
        assert_eq!(resolved.origin("brain.cli"), ConfigOrigin::Default);
    }

    #[test]
    fn resolve_without_layers_is_all_defaults() {
        let resolved = resolve_config(&ConfigLayers::default()).expect("resolves");
        assert_eq!(resolved.config, SheepsConfig::default());
        assert!(
            resolved
                .origins
                .values()
                .all(|o| *o == ConfigOrigin::Default)
        );
    }

    #[test]
    fn resolve_keeps_schema_version_enforcement_and_strictness() {
        let bad_version = ConfigLayers {
            project: Some("schema_version = 2".to_owned()),
            ..ConfigLayers::default()
        };
        assert!(matches!(
            resolve_config(&bad_version),
            Err(ConfigError::Schema(message)) if message.contains("unsupported schema_version 2")
        ));

        let unknown = ConfigLayers {
            global: Some("[extra]\nx = 1\n".to_owned()),
            ..ConfigLayers::default()
        };
        assert!(matches!(
            resolve_config(&unknown),
            Err(ConfigError::Schema(_))
        ));

        let broken = ConfigLayers {
            global: Some("not = [toml".to_owned()),
            ..ConfigLayers::default()
        };
        assert!(matches!(
            resolve_config(&broken),
            Err(ConfigError::Layer {
                layer: ConfigOrigin::Global,
                ..
            })
        ));

        let semantic = ConfigLayers {
            cli: vec![("coordinator.max_concurrent_bots".to_owned(), "0".to_owned())],
            ..ConfigLayers::default()
        };
        assert!(matches!(
            resolve_config(&semantic),
            Err(ConfigError::Invalid(_))
        ));
    }

    #[test]
    fn overrides_parse_scalars_and_arrays() {
        let layers = ConfigLayers {
            cli: vec![
                (
                    "coordinator.restart_backoff_seconds".to_owned(),
                    "[1, 2]".to_owned(),
                ),
                ("brain.routing.audit".to_owned(), "false".to_owned()),
                ("brain.cli".to_owned(), "opencode".to_owned()),
            ],
            ..ConfigLayers::default()
        };
        let cfg = resolve_config(&layers).expect("resolves").config;
        assert_eq!(cfg.coordinator.restart_backoff_seconds, vec![1, 2]);
        assert!(!cfg.brain.routing.audit);
        assert_eq!(cfg.brain.cli.as_deref(), Some("opencode"));
    }

    #[test]
    fn json_schema_describes_root_blocks_and_bot_file() {
        let schema = SheepsConfig::json_schema();
        let properties = schema.get("properties").expect("root properties");
        for key in [
            "schema_version",
            "herdr",
            "coordinator",
            "secrets",
            "updates",
            "brain",
            "integrations",
        ] {
            assert!(properties.get(key).is_some(), "missing {key}");
        }
        let bot = BotFileConfig::json_schema();
        assert!(bot.get("properties").and_then(|p| p.get("cli")).is_some());
    }

    #[test]
    fn bot_file_parses_validates_and_rejects_unknown_fields() {
        let bot = BotFileConfig::parse_toml(
            "schema_version = 1\ncli = \"codex\"\nmodel = \"p/m\"\nprompt = \"prompts/scout.md\"\n",
        )
        .expect("parses");
        bot.validate().expect("valid");
        assert_eq!(bot.cli.as_deref(), Some("codex"));

        assert!(BotFileConfig::parse_toml("api_key = \"x\"").is_err());
        assert!(BotFileConfig::parse_toml("schema_version = 3").is_err());

        let escaping = BotFileConfig::parse_toml("prompt = \"../secret.md\"").unwrap();
        assert!(escaping.validate().is_err());
        let empty = BotFileConfig::parse_toml("cli = \" \"").unwrap();
        assert!(empty.validate().is_err());
    }
}
