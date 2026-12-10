//! Capabilities negotiated at runtime.
//!
//! The `methods` list of `hello` is the authority. The version alone does not authorize
//! optional calls.

use std::collections::BTreeSet;

use semver::Version;

use crate::error::HerdrError;

/// Core version used as the contract base.
pub const SUPPORTED_CORE_VERSION: &str = "0.1.22";
/// Supported protocol generation.
pub const PROTOCOL_GENERATION: u32 = 1;

/// Methods indispensable to the MVP.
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

/// Optional methods, negotiated individually.
pub const OPTIONAL_METHODS: &[&str] = &[
    "terminal.keep",
    "terminal.rm",
    "terminal.resize",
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

/// Policy for versions above the tested version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ValidationMode {
    /// Accepts new versions in the same generation, recording a warning.
    #[default]
    Compatible,
    /// Refuses versions outside the tested matrix.
    Strict,
}

/// Permanent identity of the Core.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CoreIdentity {
    /// Permanent ID, reset only when the state is erased.
    pub id: String,
    /// Display name, usually the hostname.
    pub name: String,
}

/// Capabilities declared by `hello`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HerdrCapabilities {
    /// Permanent identity of the Core.
    pub core: CoreIdentity,
    /// Advertised semantic version.
    pub core_version: String,
    /// Advertised protocol generation.
    pub protocol_generation: u32,
    /// Methods available on this connection.
    pub methods: BTreeSet<String>,
    /// Advertised features; unknown features are preserved.
    pub features: BTreeSet<String>,
    /// Whether the Core offers framed mode.
    pub framed: bool,
    /// Protection against logout, when known.
    pub keeps_running_after_logout: Option<bool>,
    /// User for `loginctl enable-linger`, when applicable.
    pub logout_linger_user: Option<String>,
    /// Compatibility warnings.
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
    /// Permanent ID of the Core.
    pub fn core_id(&self) -> &str {
        &self.core.id
    }

    /// Core display name.
    pub fn core_name(&self) -> &str {
        &self.core.name
    }

    /// Whether a method was advertised in `hello`.
    pub fn supports_method(&self, method: &str) -> bool {
        self.methods.contains(method)
    }

    /// Whether a feature was advertised in `hello`.
    pub fn supports_feature(&self, feature: &str) -> bool {
        self.features.contains(feature)
    }

    /// Requires a method before building a call.
    pub fn require_method(&self, method: &str) -> Result<(), HerdrError> {
        if self.supports_method(method) {
            Ok(())
        } else {
            Err(HerdrError::MissingCapability(method.to_owned()))
        }
    }

    /// Validates generation, version and required methods.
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
            Version::parse(SUPPORTED_CORE_VERSION).expect("supported version is valid semver");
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
    fn default_capabilities_follow_research_baseline() {
        let caps = HerdrCapabilities::default();
        assert_eq!(caps.core_version, "0.1.22");
        assert_eq!(caps.protocol_generation, 1);
        caps.validate(ValidationMode::Compatible).unwrap();
    }

    #[test]
    fn rejects_different_generation() {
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
    fn rejects_old_version_and_missing_method() {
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
    fn strict_mode_refuses_untested_version() {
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
    fn unknown_feature_does_not_break_handshake() {
        let mut caps = HerdrCapabilities::default();
        caps.features.insert("future-feature".into());
        caps.validate(ValidationMode::Compatible).unwrap();
        assert!(caps.supports_feature("future-feature"));
    }
}
