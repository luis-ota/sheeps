//! Skeleton of the subprocess JSONL plugin protocol
//! (docs/engineering/foundation.md §9: manifesto, `describe`,
//! `handle_event`, timeout and output limit — all in a future phase).

use serde::{Deserialize, Serialize};

/// Placeholder manifest of a plugin (`sheeps-plugin.toml`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginManifest {
    /// Unique plugin name.
    pub name: String,
    /// Version of the JSONL stdin/stdout protocol.
    pub protocol_version: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifesto_faz_parse_de_toml() {
        let manifest: PluginManifest =
            toml::from_str("name = \"eco\"\nprotocol_version = 1\n").expect("valid manifest");
        assert_eq!(manifest.name, "eco");
        assert_eq!(manifest.protocol_version, 1);
    }
}
