//! Esqueleto da configuração TOML estrita (docs/engineering/foundation.md §8).
//!
//! Precedência planejada (`CLI > ambiente > projeto > global > defaults`),
//! `schema_version` obrigatório e `deny_unknown_fields` — o parse em arquivo
//! e a geração de JSON Schema em disco chegam em fases seguintes.

use schemars::JsonSchema;
use serde::Deserialize;

/// Configuração raiz do Sheeps (placeholder — os blocos `[herdr]`,
/// `[coordinator]`, `[secrets]` e `[updates]` serão adicionados depois).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SheepsConfig {
    /// Versão do schema da configuração.
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
}

impl Default for SheepsConfig {
    fn default() -> Self {
        Self {
            schema_version: default_schema_version(),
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
    fn aceita_config_minima() {
        let cfg = SheepsConfig::parse_toml("schema_version = 1").expect("config mínima válida");
        assert_eq!(cfg.schema_version, 1);
    }

    #[test]
    fn aplica_default_sem_chave() {
        let cfg = SheepsConfig::parse_toml("").expect("vazio usa default");
        assert_eq!(cfg.schema_version, 1);
    }

    #[test]
    fn rejeita_campos_desconhecidos() {
        let input = "schema_version = 1\n[extra]\nx = 1\n";
        assert!(SheepsConfig::parse_toml(input).is_err());
    }
}
