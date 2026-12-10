//! Secrets by reference: zeroization, validation, store port, and redaction
//! (docs/engineering/foundation.md §10 — no secret in logs, errors,
//! configuration, or plaintext persistence).

use std::fmt;
use std::str::FromStr;

use schemars::JsonSchema;
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use thiserror::Error;

/// Prefix required for all secret references.
pub const SECRET_REF_PREFIX: &str = "secret://";

/// Maximum length of the `<NAME>` component in a [`SecretRef`].
pub const MAX_SECRET_NAME_LEN: usize = 128;

/// Replacement text emitted when redacting secret material.
pub const REDACTED_MARKER: &str = "[REDACTED]";

/// Sensitive value in memory, with `Debug` always redacted.
#[derive(Clone)]
pub struct SecretValue(SecretString);

impl SecretValue {
    /// Creates a sensitive value.
    pub fn new(value: impl Into<String>) -> Self {
        Self(SecretString::new(value.into().into()))
    }

    /// Controlled access to the value — use sparingly and never in logs.
    pub fn expose(&self) -> &str {
        self.0.expose_secret()
    }
}

impl fmt::Debug for SecretValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretValue([REDACTED])")
    }
}

/// Validated reference to a secret (`secret://<NAME>`), never holding secret bytes.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, JsonSchema)]
#[schemars(with = "String")]
pub struct SecretRef(String);

impl SecretRef {
    /// Parses and validates a `secret://<NAME>` reference.
    pub fn parse(raw: &str) -> Result<Self, SecretError> {
        let Some(name) = raw.strip_prefix(SECRET_REF_PREFIX) else {
            return Err(SecretError::InvalidReference);
        };
        validate_secret_name(name)?;
        Ok(Self(raw.to_owned()))
    }

    /// Builds a [`SecretRef`] from a bare `<NAME>`.
    pub fn from_name(name: &str) -> Result<Self, SecretError> {
        validate_secret_name(name)?;
        Ok(Self(format!("{SECRET_REF_PREFIX}{name}")))
    }

    /// Returns the full `secret://<NAME>` string.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Returns only the `<NAME>` portion after `secret://`.
    pub fn name(&self) -> &str {
        &self.0[SECRET_REF_PREFIX.len()..]
    }
}

impl fmt::Debug for SecretRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("SecretRef").field(&self.0).finish()
    }
}

impl fmt::Display for SecretRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for SecretRef {
    type Err = SecretError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        Self::parse(raw)
    }
}

impl Serialize for SecretRef {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for SecretRef {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(serde::de::Error::custom)
    }
}

fn validate_secret_name(name: &str) -> Result<(), SecretError> {
    if name.is_empty() || name.len() > MAX_SECRET_NAME_LEN || name == "." || name == ".." {
        return Err(SecretError::InvalidReference);
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    {
        return Err(SecretError::InvalidReference);
    }
    Ok(())
}

/// Redacted error returned by [`SecretRef`] validation and [`SecretStore`] operations.
///
/// No variant embeds secret bytes.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SecretError {
    /// Reference did not match `secret://<NAME>`.
    #[error("invalid secret reference; expected secret://<NAME>")]
    InvalidReference,

    /// No secret exists for the given reference.
    #[error("secret not found: {reference}")]
    NotFound {
        /// Reference name (never secret bytes).
        reference: String,
    },

    /// Secret backend is unavailable (e.g., headless without opt-in).
    #[error("secret store unavailable: {reason}")]
    Unavailable {
        /// Static, non-sensitive explanation.
        reason: &'static str,
    },

    /// Backend operation failed with a sanitized error code.
    #[error("secret store {operation} failed ({code})")]
    Backend {
        /// Operation name (`get`, `set`, `delete`, `list_refs`).
        operation: &'static str,
        /// Sanitized error code or category.
        code: String,
    },
}

/// Port trait for secret storage backends (OS keyring, explicit opt-in env, or test fakes).
pub trait SecretStore: Send + Sync {
    /// Retrieves a secret value by reference.
    fn get(&self, reference: &SecretRef) -> Result<SecretValue, SecretError>;

    /// Stores or updates a secret value for a reference.
    fn set(&self, reference: &SecretRef, value: &SecretValue) -> Result<(), SecretError>;

    /// Deletes a secret value for a reference.
    fn delete(&self, reference: &SecretRef) -> Result<(), SecretError>;

    /// Lists all stored secret references (metadata only, never values).
    fn list_refs(&self) -> Result<Vec<SecretRef>, SecretError>;
}

/// Redacts every non-empty secret in `secrets` from `input`.
pub fn redact_str(input: &str, secrets: &[&SecretValue]) -> String {
    let mut out = input.to_owned();
    for secret in secrets {
        let raw = secret.expose();
        if !raw.is_empty() {
            out = out.replace(raw, REDACTED_MARKER);
        }
    }
    out
}

/// Returns `true` if any non-empty secret in `secrets` appears in `input`.
pub fn contains_secret(input: &str, secrets: &[&SecretValue]) -> bool {
    secrets.iter().any(|secret| {
        let raw = secret.expose();
        !raw.is_empty() && input.contains(raw)
    })
}

/// Redacts every line in `lines` for log or artifact output.
pub fn redact_lines(lines: &[String], secrets: &[&SecretValue]) -> Vec<String> {
    lines.iter().map(|line| redact_str(line, secrets)).collect()
}

/// Recursively redacts string values inside a JSON event or artifact payload.
pub fn redact_json(value: &mut serde_json::Value, secrets: &[&SecretValue]) {
    match value {
        serde_json::Value::String(text) => {
            *text = redact_str(text, secrets);
        }
        serde_json::Value::Array(items) => {
            for item in items {
                redact_json(item, secrets);
            }
        }
        serde_json::Value::Object(map) => {
            for entry in map.values_mut() {
                redact_json(entry, secrets);
            }
        }
        serde_json::Value::Null | serde_json::Value::Bool(_) | serde_json::Value::Number(_) => {}
    }
}

/// Redacts an environment variable value when its key suggests credential material.
pub fn redact_env_value(key: &str, value: &str) -> String {
    let upper = key.to_ascii_uppercase();
    let sensitive_key = ["SECRET", "TOKEN", "KEY", "PASSWORD", "CREDENTIAL", "AUTH"]
        .iter()
        .any(|needle| upper.contains(needle));
    if sensitive_key && !value.is_empty() {
        REDACTED_MARKER.to_owned()
    } else {
        value.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    use super::*;

    #[test]
    fn debug_does_not_leak_secret() {
        let secret = SecretValue::new("hunter2-super-secret");
        let rendered = format!("{secret:?}");
        assert!(!rendered.contains("hunter2-super-secret"));
        assert!(rendered.contains("REDACTED"));
    }

    #[test]
    fn exposure_is_controlled() {
        let secret = SecretValue::new("hunter2-super-secret");
        assert_eq!(secret.expose(), "hunter2-super-secret");
    }

    #[test]
    fn secret_ref_validates_and_roundtrips() {
        let parsed = SecretRef::parse("secret://OPENAI_API_KEY").expect("valid secret ref");
        assert_eq!(parsed.as_str(), "secret://OPENAI_API_KEY");
        assert_eq!(parsed.name(), "OPENAI_API_KEY");
        assert_eq!(parsed.to_string(), "secret://OPENAI_API_KEY");

        let from_name = SecretRef::from_name("stripe_live-1.key").expect("valid name");
        assert_eq!(from_name.as_str(), "secret://stripe_live-1.key");

        let json = serde_json::to_string(&parsed).expect("serializes");
        assert_eq!(json, "\"secret://OPENAI_API_KEY\"");
        let decoded: SecretRef = serde_json::from_str(&json).expect("deserializes");
        assert_eq!(decoded, parsed);
    }

    #[test]
    fn secret_ref_rejects_invalid_inputs() {
        let long_name = format!("secret://{}", "A".repeat(MAX_SECRET_NAME_LEN + 1));
        for invalid in [
            "",
            "OPENAI_API_KEY",
            "http://OPENAI_API_KEY",
            "secret://",
            "secret://.",
            "secret://..",
            "secret://has space",
            "secret://has/slash",
            "secret://has:colon",
            long_name.as_str(),
        ] {
            assert_eq!(
                SecretRef::parse(invalid).unwrap_err(),
                SecretError::InvalidReference,
                "expected InvalidReference for {invalid:?}"
            );
        }
    }

    #[test]
    fn redaction_helpers_scrub_logs_events_and_artifacts() {
        let s1 = SecretValue::new("sk-live-secret-12345");
        let s2 = SecretValue::new("tok-abc-999");
        let empty = SecretValue::new("");
        let secrets = [&s1, &s2, &empty];

        let log = "auth failed with sk-live-secret-12345 and tok-abc-999";
        assert!(contains_secret(log, &secrets));
        let scrubbed = redact_str(log, &secrets);
        assert!(!contains_secret(&scrubbed, &secrets));
        assert_eq!(scrubbed, "auth failed with [REDACTED] and [REDACTED]");

        let lines = vec![
            "line 1 ok".to_owned(),
            "line 2 sk-live-secret-12345".to_owned(),
        ];
        let scrubbed_lines = redact_lines(&lines, &secrets);
        assert_eq!(scrubbed_lines[0], "line 1 ok");
        assert_eq!(scrubbed_lines[1], "line 2 [REDACTED]");

        let mut payload = serde_json::json!({
            "event": "tool_output",
            "nested": ["ok", {"header": "Bearer tok-abc-999"}],
            "count": 2
        });
        redact_json(&mut payload, &secrets);
        assert_eq!(payload["nested"][1]["header"], "Bearer [REDACTED]");
        assert_eq!(payload["count"], 2);

        assert_eq!(
            redact_env_value("OPENAI_API_KEY", "sk-123"),
            REDACTED_MARKER
        );
        assert_eq!(redact_env_value("RUST_LOG", "info"), "info");
    }

    struct InMemorySecretStore {
        entries: Mutex<BTreeMap<SecretRef, SecretValue>>,
    }

    impl InMemorySecretStore {
        fn new() -> Self {
            Self {
                entries: Mutex::new(BTreeMap::new()),
            }
        }
    }

    impl SecretStore for InMemorySecretStore {
        fn get(&self, reference: &SecretRef) -> Result<SecretValue, SecretError> {
            self.entries
                .lock()
                .expect("lock")
                .get(reference)
                .cloned()
                .ok_or_else(|| SecretError::NotFound {
                    reference: reference.to_string(),
                })
        }

        fn set(&self, reference: &SecretRef, value: &SecretValue) -> Result<(), SecretError> {
            self.entries
                .lock()
                .expect("lock")
                .insert(reference.clone(), value.clone());
            Ok(())
        }

        fn delete(&self, reference: &SecretRef) -> Result<(), SecretError> {
            let removed = self.entries.lock().expect("lock").remove(reference);
            if removed.is_none() {
                return Err(SecretError::NotFound {
                    reference: reference.to_string(),
                });
            }
            Ok(())
        }

        fn list_refs(&self) -> Result<Vec<SecretRef>, SecretError> {
            Ok(self.entries.lock().expect("lock").keys().cloned().collect())
        }
    }

    #[test]
    fn secret_store_trait_crud_never_leaks_values_in_errors() {
        let store = InMemorySecretStore::new();
        let ref_a = SecretRef::parse("secret://API_KEY").unwrap();
        let val = SecretValue::new("super-secret-value");

        store.set(&ref_a, &val).unwrap();
        assert_eq!(store.list_refs().unwrap(), vec![ref_a.clone()]);
        assert_eq!(store.get(&ref_a).unwrap().expose(), "super-secret-value");

        store.delete(&ref_a).unwrap();
        let err = store.get(&ref_a).unwrap_err();
        let msg = format!("{err} {err:?}");
        assert!(msg.contains("secret://API_KEY"));
        assert!(!msg.contains("super-secret-value"));
    }
}
