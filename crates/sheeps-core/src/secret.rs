//! Secrets by reference: zeroization and redaction
//! (docs/engineering/foundation.md §10 — no secret in logs, errors
//! or its own persistence; the OS keyring arrives in a later phase).

use secrecy::{ExposeSecret, SecretString};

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

impl std::fmt::Debug for SecretValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SecretValue([REDACTED])")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_does_not_leak_secret() {
        let secret = SecretValue::new("hunter2-super-secreto");
        let rendered = format!("{secret:?}");
        assert!(!rendered.contains("hunter2-super-secreto"));
        assert!(rendered.contains("REDACTED"));
    }

    #[test]
    fn exposicao_e_controlada() {
        let secret = SecretValue::new("hunter2-super-secreto");
        assert_eq!(secret.expose(), "hunter2-super-secreto");
    }
}
