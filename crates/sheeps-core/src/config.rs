//! Esqueleto da configuração TOML estrita (docs/engineering/foundation.md §8).
//!
//! Precedência planejada (`CLI > ambiente > projeto > global > defaults`),
//! `schema_version` obrigatório e `deny_unknown_fields` — o parse em arquivo
//! e a geração de JSON Schema em disco chegam em fases seguintes.

use schemars::JsonSchema;
use serde::Deserialize;

/// Configuration shared by the TUI and the CLI.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UiConfig {
    /// Key combination that opens the TUI command prefix, for example
    /// `ctrl+space` or `ctrl+b`.
    #[serde(default)]
    pub leader: Option<String>,
}

/// Root configuration of Sheeps (placeholder — the `[herdr]`,
/// `[coordinator]`, `[secrets]` and `[updates]` blocks will land later).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SheepsConfig {
    /// Version of the configuration schema.
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    /// Interactive UI preferences.
    #[serde(default)]
    pub ui: UiConfig,
}

impl Default for SheepsConfig {
    fn default() -> Self {
        Self {
            schema_version: default_schema_version(),
            ui: UiConfig::default(),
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
}
