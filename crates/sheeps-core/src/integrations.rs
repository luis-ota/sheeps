//! Owner grants for third-party integrations.
//!
//! A grant records only that the owner allowed sheeps to use an integration:
//! which workspace it is scoped to, when it was activated and by whom. Tokens,
//! keys and every other credential are never part of this schema. Each vendor
//! CLI keeps its own credential store, and sheeps never reads, copies or
//! writes it.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::ids::BotId;
use crate::time::Timestamp;

/// Schema version of the `[integrations]` table.
pub const INTEGRATIONS_VERSION: u32 = 1;

/// Integrations the owner can grant. Adding one is a code change on purpose.
pub const INTEGRATION_IDS: [&str; 5] = ["instabox", "stripe", "github", "rclone", "gcloud"];

/// Longest accepted workspace or actor reference.
const MAX_REFERENCE_LEN: usize = 64;

/// The `[integrations]` table of `config.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct IntegrationsConfig {
    /// Schema version of this table; only `1` exists.
    #[serde(default = "default_version")]
    pub version: u32,
    /// Owner grants keyed by integration id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub grants: BTreeMap<String, Grant>,
}

/// The owner's permission for one integration. Activation records it; using
/// the integration from a sheep still passes through the action gates.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    /// Whether the owner activated the integration.
    pub active: bool,
    /// Workspace the grant is scoped to, when the flock has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    /// Optional per-sheep allowlist. Empty means workspace-wide (all sheep).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(with = "Vec<String>")]
    pub bots: Vec<BotId>,
    /// When the owner activated it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activated_at: Option<Timestamp>,
    /// Who activated it. One owner per installation, recorded as `owner`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activated_by: Option<String>,
}

/// Decision returned by [`authorize_grant`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrantDecision {
    /// The grant allows the requested integration use.
    Allowed,
    /// The integration is denied with a stable reason.
    Denied(GrantDenialReason),
}

impl GrantDecision {
    /// Returns `true` when the grant allows the integration use.
    pub const fn is_allowed(self) -> bool {
        matches!(self, Self::Allowed)
    }
}

/// Stable reason why [`authorize_grant`] denied access.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrantDenialReason {
    /// Integration id is not in [`INTEGRATION_IDS`].
    UnknownIntegration,
    /// No grant entry exists for the integration.
    NoGrant,
    /// Grant exists but `active` is `false`.
    Inactive,
    /// Grant is scoped to a different workspace.
    WorkspaceMismatch,
    /// Grant has a non-empty `bots` allowlist that excludes the requesting sheep.
    BotNotAllowed,
}

/// Evaluates whether `bot_id` in `workspace` is authorized to use integration `id`.
pub fn authorize_grant(
    config: &IntegrationsConfig,
    id: &str,
    workspace: Option<&str>,
    bot_id: BotId,
) -> GrantDecision {
    if !INTEGRATION_IDS.contains(&id) {
        return GrantDecision::Denied(GrantDenialReason::UnknownIntegration);
    }
    let Some(grant) = config.grant(id) else {
        return GrantDecision::Denied(GrantDenialReason::NoGrant);
    };
    if !grant.active {
        return GrantDecision::Denied(GrantDenialReason::Inactive);
    }
    if let Some(granted_ws) = grant.workspace.as_deref()
        && workspace != Some(granted_ws)
    {
        return GrantDecision::Denied(GrantDenialReason::WorkspaceMismatch);
    }
    if !grant.bots.is_empty() && !grant.bots.contains(&bot_id) {
        return GrantDecision::Denied(GrantDenialReason::BotNotAllowed);
    }
    GrantDecision::Allowed
}

impl Default for IntegrationsConfig {
    fn default() -> Self {
        Self {
            version: INTEGRATIONS_VERSION,
            grants: BTreeMap::new(),
        }
    }
}

impl IntegrationsConfig {
    /// Whether the table holds nothing beyond its defaults.
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }

    /// The owner's grant for `id`, when one exists.
    pub fn grant(&self, id: &str) -> Option<&Grant> {
        self.grants.get(id)
    }

    /// A copy with the grant for `id` replaced, or removed when `None`.
    pub fn with_grant(&self, id: &str, grant: Option<Grant>) -> Self {
        let mut next = self.clone();
        match grant {
            Some(grant) => {
                next.grants.insert(id.to_owned(), grant);
            }
            None => {
                next.grants.remove(id);
            }
        }
        next
    }

    /// Checks the schema before the table is trusted or written.
    pub fn validate(&self) -> Result<(), String> {
        if self.version != INTEGRATIONS_VERSION {
            return Err(format!("unsupported integrations version {}", self.version));
        }
        for (id, grant) in &self.grants {
            if !INTEGRATION_IDS.contains(&id.as_str()) {
                return Err(format!("unknown integration {id}"));
            }
            let references = [
                ("workspace", grant.workspace.as_deref()),
                ("activated_by", grant.activated_by.as_deref()),
            ];
            for (field, value) in references {
                if value.is_some_and(|value| value.is_empty() || value.len() > MAX_REFERENCE_LEN) {
                    return Err(format!("invalid {field} for {id}"));
                }
            }
        }
        Ok(())
    }
}

fn default_version() -> u32 {
    INTEGRATIONS_VERSION
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grant() -> Grant {
        Grant {
            active: true,
            workspace: Some("01ARZ3NDEKTSV4RRFFQ69G5FAW".to_owned()),
            bots: Vec::new(),
            activated_at: Some(Timestamp::from_millis(1_780_000_000_000)),
            activated_by: Some("owner".to_owned()),
        }
    }

    #[test]
    fn empty_table_is_the_default_and_validates() {
        let parsed: IntegrationsConfig = toml::from_str("").expect("empty table");
        assert!(parsed.is_default());
        parsed.validate().expect("defaults are valid");
    }

    #[test]
    fn grants_roundtrip_through_toml() {
        let config = IntegrationsConfig::default().with_grant("stripe", Some(grant()));
        let encoded = toml::to_string_pretty(&config).expect("serializes");
        let decoded: IntegrationsConfig = toml::from_str(&encoded).expect("parses");
        assert_eq!(decoded, config);
        decoded.validate().expect("valid after roundtrip");
    }

    #[test]
    fn credential_fields_cannot_be_stored() {
        let input = "version = 1\n[grants.stripe]\nactive = true\ntoken = \"not-stored\"\n";
        assert!(toml::from_str::<IntegrationsConfig>(input).is_err());
        let input = "version = 1\n[grants.stripe]\nactive = true\napi_key = \"x\"\n";
        assert!(toml::from_str::<IntegrationsConfig>(input).is_err());
    }

    #[test]
    fn unknown_integrations_and_versions_are_rejected() {
        let config = IntegrationsConfig::default().with_grant("slack", Some(grant()));
        assert!(config.validate().is_err());

        let config = IntegrationsConfig {
            version: 2,
            ..IntegrationsConfig::default()
        };
        assert!(config.validate().is_err());
    }

    #[test]
    fn oversized_references_are_rejected() {
        let mut bad = grant();
        bad.workspace = Some("w".repeat(MAX_REFERENCE_LEN + 1));
        let config = IntegrationsConfig::default().with_grant("github", Some(bad));
        assert!(config.validate().is_err());
    }

    #[test]
    fn with_grant_inserts_and_removes() {
        let base = IntegrationsConfig::default();
        let active = base.with_grant("rclone", Some(grant()));
        assert!(active.grant("rclone").is_some_and(|grant| grant.active));
        assert!(active.with_grant("rclone", None).grant("rclone").is_none());
        assert!(base.grants.is_empty(), "the source table is untouched");
    }

    #[test]
    fn authorize_grant_enforces_workspace_and_per_sheep_scope() {
        let ws = "01ARZ3NDEKTSV4RRFFQ69G5FAW";
        let bot_a = BotId::from_ulid(ulid::Ulid::from_parts(1_700_000_000_000, 1));
        let bot_b = BotId::from_ulid(ulid::Ulid::from_parts(1_700_000_000_000, 2));

        // Empty bots list = workspace-wide (allows any bot in matching workspace).
        let wide_cfg = IntegrationsConfig::default().with_grant("stripe", Some(grant()));
        assert_eq!(
            authorize_grant(&wide_cfg, "stripe", Some(ws), bot_a),
            GrantDecision::Allowed
        );
        assert_eq!(
            authorize_grant(&wide_cfg, "stripe", Some(ws), bot_b),
            GrantDecision::Allowed
        );
        assert_eq!(
            authorize_grant(&wide_cfg, "stripe", Some("other-ws"), bot_a),
            GrantDecision::Denied(GrantDenialReason::WorkspaceMismatch)
        );
        assert_eq!(
            authorize_grant(&wide_cfg, "stripe", None, bot_a),
            GrantDecision::Denied(GrantDenialReason::WorkspaceMismatch)
        );

        // Non-empty bots list = per-sheep allowlist.
        let mut scoped = grant();
        scoped.bots = vec![bot_a];
        let scoped_cfg = IntegrationsConfig::default().with_grant("github", Some(scoped));
        assert!(authorize_grant(&scoped_cfg, "github", Some(ws), bot_a).is_allowed());
        assert_eq!(
            authorize_grant(&scoped_cfg, "github", Some(ws), bot_b),
            GrantDecision::Denied(GrantDenialReason::BotNotAllowed)
        );

        // Inactive, missing, and unknown integration checks.
        let mut inactive = grant();
        inactive.active = false;
        let inactive_cfg = IntegrationsConfig::default().with_grant("rclone", Some(inactive));
        assert_eq!(
            authorize_grant(&inactive_cfg, "rclone", Some(ws), bot_a),
            GrantDecision::Denied(GrantDenialReason::Inactive)
        );
        assert_eq!(
            authorize_grant(&inactive_cfg, "instabox", Some(ws), bot_a),
            GrantDecision::Denied(GrantDenialReason::NoGrant)
        );
        assert_eq!(
            authorize_grant(&inactive_cfg, "slack", Some(ws), bot_a),
            GrantDecision::Denied(GrantDenialReason::UnknownIntegration)
        );
    }

    #[test]
    fn per_sheep_bots_roundtrip_and_omit_when_empty() {
        let wide = IntegrationsConfig::default().with_grant("stripe", Some(grant()));
        let wide_toml = toml::to_string_pretty(&wide).expect("serializes");
        assert!(!wide_toml.contains("bots"), "{wide_toml}");

        let bot_a = BotId::from_ulid(ulid::Ulid::from_parts(1_700_000_000_000, 10));
        let mut scoped = grant();
        scoped.bots = vec![bot_a];
        let scoped_cfg = IntegrationsConfig::default().with_grant("stripe", Some(scoped));
        let encoded = toml::to_string_pretty(&scoped_cfg).expect("serializes");
        assert!(encoded.contains("bots"), "{encoded}");
        let decoded: IntegrationsConfig = toml::from_str(&encoded).expect("parses");
        assert_eq!(decoded, scoped_cfg);
    }
}
