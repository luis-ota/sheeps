//! Capacidades negociadas em runtime.
//!
//! A API do core é preview 0.x e evolui rápido: nunca assuma versão —
//! negocie capacidades e trate geração de protocolo diferente como erro
//! (docs/engineering/foundation.md §2 e ADR 010).

/// Versão do core usada como base da pesquisa.
pub const SUPPORTED_CORE_VERSION: &str = "0.1.22";

/// Geração do protocolo suportada.
pub const PROTOCOL_GENERATION: u32 = 1;

/// Conjunto de capacidades declaradas pelo core.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HerdrCapabilities {
    pub core_version: String,
    pub protocol_generation: u32,
}

impl Default for HerdrCapabilities {
    fn default() -> Self {
        Self {
            core_version: SUPPORTED_CORE_VERSION.to_owned(),
            protocol_generation: PROTOCOL_GENERATION,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capacidades_default_seguem_a_base_de_pesquisa() {
        let caps = HerdrCapabilities::default();
        assert_eq!(caps.core_version, "0.1.22");
        assert_eq!(caps.protocol_generation, 1);
    }
}
