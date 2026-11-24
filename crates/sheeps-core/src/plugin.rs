//! Esqueleto do protocolo de plugins subprocess JSONL
//! (docs/engineering/foundation.md §9: manifesto, `describe`,
//! `handle_event`, timeout e limite de saída — tudo em fase futura).

use serde::{Deserialize, Serialize};

/// Manifesto placeholder de um plugin (`sheeps-plugin.toml`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginManifest {
    /// Nome único do plugin.
    pub name: String,
    /// Versão do protocolo JSONL stdin/stdout.
    pub protocol_version: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifesto_faz_parse_de_toml() {
        let manifest: PluginManifest =
            toml::from_str("name = \"eco\"\nprotocol_version = 1\n").expect("manifesto válido");
        assert_eq!(manifest.name, "eco");
        assert_eq!(manifest.protocol_version, 1);
    }
}
