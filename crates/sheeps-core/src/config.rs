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
            policy: BentoPolicy::f0(),
        }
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
}
