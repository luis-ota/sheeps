//! Esqueleto da configuração TOML estrita (docs/engineering/foundation.md §8).
//!
//! Precedência planejada (`CLI > ambiente > projeto > global > defaults`),
//! `schema_version` obrigatório e `deny_unknown_fields` — o parse em arquivo
//! e a geração de JSON Schema em disco chegam em fases seguintes.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::onboarding::{Confidence, DetectionSource, SignalScore};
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
    /// Activation state written by the onboarding screen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    /// Model used for `simple` tasks, from the brain CLI catalog.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub simple_model: Option<String>,
    /// Model used for `medium` tasks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub medium_model: Option<String>,
    /// Model used for `complex` tasks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub complex_model: Option<String>,
    /// Second authenticated CLI, or `none`.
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
            status: None,
            simple_model: None,
            medium_model: None,
            complex_model: None,
            fallback_cli: None,
            policy: BentoPolicy::f0(),
        }
    }

    /// Pins the three model tiers from the bundled catalog.
    pub fn with_models(mut self, plan: &crate::models::ModelPlan) -> Self {
        self.simple_model = Some(plan.simple.clone());
        self.medium_model = Some(plan.medium.clone());
        self.complex_model = Some(plan.complex.clone());
        self
    }

    /// Pins the fallback CLI (`none` when there is no second authenticated
    /// engine).
    pub fn with_fallback(mut self, fallback: Option<&str>) -> Self {
        self.fallback_cli = Some(fallback.unwrap_or("none").to_lowercase());
        self
    }

    /// Marks Bento active after the activation screen.
    pub fn activate(mut self) -> Self {
        self.status = Some("active".to_owned());
        self
    }

    /// Whether activation already happened.
    pub fn is_active(&self) -> bool {
        self.status.as_deref() == Some("active")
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

/// One sheep of the confirmed first team.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetupSheepConfig {
    /// Lowercase name, unique in the workspace.
    pub name: String,
    /// Template the sheep is created from.
    pub template: String,
    /// `read` or `write`.
    pub fence: String,
    /// Home channel, without `#`.
    pub channel: String,
    /// Brain CLI for this sheep.
    pub cli: String,
}

/// Onboarding draft and resume point.
///
/// A draft never creates a workspace, channel or sheep. `status` moves from
/// `draft` to `confirmed` only when the human accepts the p1 card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetupConfig {
    /// Resume point, one of the onboarding state names.
    pub state: String,
    /// `draft`, `confirmed` or `done`.
    pub status: String,
    /// One-line project description typed by the human.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// Suggested workspace name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    /// Suggested work channels, without `#`.
    #[serde(default)]
    pub channels: Vec<String>,
    /// Suggested sheep.
    #[serde(default)]
    pub sheep: Vec<SetupSheepConfig>,
    /// Whether bots may talk inside shared channels.
    #[serde(default)]
    pub bots_talk: bool,
    /// Last time the draft changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<Timestamp>,
}

impl SetupConfig {
    /// Empty draft at one resume point.
    pub fn draft(state: &str) -> Self {
        Self {
            state: state.to_owned(),
            status: "draft".to_owned(),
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
        matches!(self.status.as_str(), "confirmed" | "done")
    }
}

/// Root configuration of Sheeps (placeholder — the `[herdr]`,
/// `[coordinator]`, `[secrets]` and `[updates]` blocks will land later).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SheepsConfig {
    /// Version of the configuration schema.
    #[serde(default = "default_schema_version")]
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
        }
    }
}

impl SheepsConfig {
    /// Faz parse de TOML em memória. Nenhuma leitura de arquivo nesta fase.
    pub fn parse_toml(input: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(input)
    }
}

fn default_schema_version() -> u32 {
    1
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
    fn bento_can_be_pinned_and_activated() {
        let plan = crate::models::ModelPlan::defaults("opencode").expect("catalog");
        let bento = BentoConfig::f0("opencode")
            .with_models(&plan)
            .with_fallback(Some("claude"))
            .activate();
        assert!(bento.is_active());
        assert_eq!(bento.medium_model.as_deref(), Some("deepseek-v4.1-flash"));
        assert_eq!(bento.fallback_cli.as_deref(), Some("claude"));
        assert!(!bento.grants_destructive_mutation());
    }

    #[test]
    fn setup_draft_is_not_confirmed_and_roundtrips() {
        let mut setup = SetupConfig::draft("team_chat");
        setup.workspace = Some("sheeps".to_owned());
        setup.channels = vec!["sheeps".to_owned(), "reviews".to_owned()];
        setup.sheep.push(SetupSheepConfig {
            name: "scout".to_owned(),
            template: "repo-scout".to_owned(),
            fence: "read".to_owned(),
            channel: "sheeps".to_owned(),
            cli: "opencode".to_owned(),
        });
        assert!(!setup.is_confirmed());

        let cfg = SheepsConfig {
            setup: Some(setup.clone()),
            ..SheepsConfig::default()
        };
        let encoded = toml::to_string_pretty(&cfg).expect("config serializes");
        let decoded = SheepsConfig::parse_toml(&encoded).expect("config parses");
        assert_eq!(decoded.setup, Some(setup));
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
        assert!(cfg.bento.unwrap().status.is_none());
    }
}
