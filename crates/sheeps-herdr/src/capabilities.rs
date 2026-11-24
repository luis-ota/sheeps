//! Capacidades negociadas em runtime.
//!
//! A lista `methods` do `hello` é a autoridade. A versão sozinha não autoriza
//! chamadas opcionais.

use std::collections::BTreeSet;

use semver::Version;

use crate::error::HerdrError;

/// Versão do core usada como base do contrato.
pub const SUPPORTED_CORE_VERSION: &str = "0.1.22";
/// Geração do protocolo suportada.
pub const PROTOCOL_GENERATION: u32 = 1;

/// Métodos indispensáveis ao MVP.
pub const REQUIRED_METHODS: &[&str] = &[
    "hello",
    "terminal.run",
    "terminal.get",
    "terminal.list",
    "terminal.send",
    "terminal.read",
    "terminal.wait",
    "terminal.interrupt",
    "terminal.kill",
    "terminal.label",
    "events.subscribe",
];

/// Métodos opcionais, negociados individualmente.
pub const OPTIONAL_METHODS: &[&str] = &[
    "terminal.keep",
    "terminal.rm",
    "terminal.keys",
    "terminal.put",
    "terminal.put_begin",
    "terminal.put_chunk",
    "terminal.put_finish",
    "terminal.put_abort",
    "file.read",
    "file.write",
    "file.edit",
    "machine.list",
    "machine.add",
    "machine.connect",
    "machine.login",
    "machine.rm",
    "doc.get",
    "doc.set",
    "server.status",
    "server.restart",
    "rpc.discover",
];

/// Política para versões acima da versão testada.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ValidationMode {
    /// Aceita versões novas na mesma geração, registrando um aviso.
    #[default]
    Compatible,
    /// Recusa versões fora da matriz testada.
    Strict,
}

/// Identidade permanente do Core.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CoreIdentity {
    /// ID permanente, resetado apenas quando o estado é apagado.
    pub id: String,
    /// Nome de exibição, normalmente o hostname.
    pub name: String,
}

/// Capacidades declaradas pelo `hello`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HerdrCapabilities {
    /// Identidade permanente do Core.
    pub core: CoreIdentity,
    /// Versão semântica anunciada.
    pub core_version: String,
    /// Geração de protocolo anunciada.
    pub protocol_generation: u32,
    /// Métodos disponíveis nesta conexão.
    pub methods: BTreeSet<String>,
    /// Features anunciadas; features desconhecidas são preservadas.
    pub features: BTreeSet<String>,
    /// Se o Core oferece modo framed.
    pub framed: bool,
    /// Proteção contra logout, quando conhecida.
    pub keeps_running_after_logout: Option<bool>,
    /// Usuário para `loginctl enable-linger`, quando aplicável.
    pub logout_linger_user: Option<String>,
    /// Avisos de compatibilidade.
    pub warnings: Vec<String>,
}

impl Default for HerdrCapabilities {
    fn default() -> Self {
        Self {
            core: CoreIdentity {
                id: "test-core".into(),
                name: "test-host".into(),
            },
            core_version: SUPPORTED_CORE_VERSION.into(),
            protocol_generation: PROTOCOL_GENERATION,
            methods: REQUIRED_METHODS.iter().map(|s| (*s).to_owned()).collect(),
            features: BTreeSet::new(),
            framed: false,
            keeps_running_after_logout: None,
            logout_linger_user: None,
            warnings: Vec::new(),
        }
    }
}

impl HerdrCapabilities {
    /// ID permanente do Core.
    pub fn core_id(&self) -> &str {
        &self.core.id
    }

    /// Nome de exibição do Core.
    pub fn core_name(&self) -> &str {
        &self.core.name
    }

    /// Se um método foi anunciado no `hello`.
    pub fn supports_method(&self, method: &str) -> bool {
        self.methods.contains(method)
    }

    /// Se uma feature foi anunciada no `hello`.
    pub fn supports_feature(&self, feature: &str) -> bool {
        self.features.contains(feature)
    }

    /// Exige um método antes de montar uma chamada.
    pub fn require_method(&self, method: &str) -> Result<(), HerdrError> {
        if self.supports_method(method) {
            Ok(())
        } else {
            Err(HerdrError::MissingCapability(method.to_owned()))
        }
    }

    /// Valida geração, versão e métodos obrigatórios.
    pub fn validate(&self, mode: ValidationMode) -> Result<(), HerdrError> {
        if self.protocol_generation != PROTOCOL_GENERATION {
            return Err(HerdrError::UnsupportedProtocolGeneration {
                found: self.protocol_generation,
                expected: PROTOCOL_GENERATION,
            });
        }

        let found =
            Version::parse(&self.core_version).map_err(|_| HerdrError::UnsupportedCoreVersion {
                found: self.core_version.clone(),
                minimum: SUPPORTED_CORE_VERSION.into(),
            })?;
        let minimum =
            Version::parse(SUPPORTED_CORE_VERSION).expect("versão suportada é semver válida");
        if found < minimum {
            return Err(HerdrError::UnsupportedCoreVersion {
                found: self.core_version.clone(),
                minimum: SUPPORTED_CORE_VERSION.into(),
            });
        }
        if mode == ValidationMode::Strict && found > minimum {
            return Err(HerdrError::UntestedCoreVersion {
                found: self.core_version.clone(),
                tested: SUPPORTED_CORE_VERSION.into(),
            });
        }

        for method in REQUIRED_METHODS {
            if !self.supports_method(method) {
                return Err(HerdrError::MissingCapability((*method).to_owned()));
            }
        }
        Ok(())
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
        caps.validate(ValidationMode::Compatible).unwrap();
    }

    #[test]
    fn rejeita_geracao_diferente() {
        let caps = HerdrCapabilities {
            protocol_generation: 2,
            ..HerdrCapabilities::default()
        };
        assert!(matches!(
            caps.validate(ValidationMode::Compatible),
            Err(HerdrError::UnsupportedProtocolGeneration { found: 2, .. })
        ));
    }

    #[test]
    fn rejeita_versao_antiga_e_metodo_ausente() {
        let caps = HerdrCapabilities {
            core_version: "0.1.21".into(),
            ..HerdrCapabilities::default()
        };
        assert!(matches!(
            caps.validate(ValidationMode::Compatible),
            Err(HerdrError::UnsupportedCoreVersion { .. })
        ));

        let mut caps = HerdrCapabilities::default();
        caps.methods.remove("terminal.wait");
        assert!(matches!(
            caps.validate(ValidationMode::Compatible),
            Err(HerdrError::MissingCapability(method)) if method == "terminal.wait"
        ));
    }

    #[test]
    fn modo_estrito_recusa_versao_nao_testada() {
        let caps = HerdrCapabilities {
            core_version: "0.2.0".into(),
            ..HerdrCapabilities::default()
        };
        caps.validate(ValidationMode::Compatible).unwrap();
        assert!(matches!(
            caps.validate(ValidationMode::Strict),
            Err(HerdrError::UntestedCoreVersion { .. })
        ));
    }

    #[test]
    fn feature_desconhecida_nao_quebra_handshake() {
        let mut caps = HerdrCapabilities::default();
        caps.features.insert("future-feature".into());
        caps.validate(ValidationMode::Compatible).unwrap();
        assert!(caps.supports_feature("future-feature"));
    }
}
