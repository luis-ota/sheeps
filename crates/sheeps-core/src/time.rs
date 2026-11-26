//! Tempo lógico do domínio, sempre em milissegundos desde Unix epoch.

use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Instante em milissegundos desde Unix epoch.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct Timestamp(u64);

impl Timestamp {
    /// Cria um instante a partir de milissegundos.
    pub const fn from_millis(value: u64) -> Self {
        Self(value)
    }

    /// Retorna os milissegundos desde Unix epoch.
    pub const fn as_millis(self) -> u64 {
        self.0
    }

    /// Soma milissegundos sem overflow silencioso.
    pub const fn checked_add(self, millis: u64) -> Option<Self> {
        match self.0.checked_add(millis) {
            Some(value) => Some(Self(value)),
            None => None,
        }
    }

    /// Diferença em milissegundos, quando `other` não é posterior.
    pub const fn duration_since(self, other: Self) -> Option<u64> {
        self.0.checked_sub(other.0)
    }
}

impl fmt::Display for Timestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}ms", self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamp_serializa_como_inteiro() {
        let value = Timestamp::from_millis(1_700_000_000_123);
        assert_eq!(serde_json::to_string(&value).unwrap(), "1700000000123");
        assert_eq!(
            serde_json::from_str::<Timestamp>("1700000000123").unwrap(),
            value
        );
    }

    #[test]
    fn operacoes_de_tempo_nao_fazem_overflow() {
        let value = Timestamp::from_millis(10);
        assert_eq!(value.checked_add(5), Some(Timestamp::from_millis(15)));
        assert_eq!(value.duration_since(Timestamp::from_millis(4)), Some(6));
        assert_eq!(value.duration_since(Timestamp::from_millis(11)), None);
        assert_eq!(Timestamp::from_millis(u64::MAX).checked_add(1), None);
    }
}
