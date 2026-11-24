//! Segredos por referência: zeroização e redação
//! (docs/engineering/foundation.md §10 — nenhum segredo em logs, erros
//! ou persistência própria; o keyring do SO chega em fase seguinte).

use secrecy::{ExposeSecret, SecretString};

/// Valor sensível em memória, com `Debug` sempre redigido.
#[derive(Clone)]
pub struct SecretValue(SecretString);

impl SecretValue {
    /// Cria um valor sensível.
    pub fn new(value: impl Into<String>) -> Self {
        Self(SecretString::new(value.into().into()))
    }

    /// Acesso controlado ao valor — use com parcimônia e nunca em logs.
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
    fn debug_nao_vaza_segredo() {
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
