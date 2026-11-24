//! Hash SHA-256 canônico para specs e payloads de aprovação.

use std::fmt;
use std::str::FromStr;

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest, Sha256};

use crate::error::{DomainError, DomainResult};

/// SHA-256 de um conteúdo canônico, representado em hexadecimal minúsculo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, JsonSchema)]
#[schemars(with = "String")]
pub struct ContentHash([u8; 32]);

impl ContentHash {
    /// Cria um hash a partir de seus 32 bytes.
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// Retorna os bytes do hash.
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Interpreta exatamente 64 caracteres hexadecimais minúsculos.
    pub fn from_hex(raw: &str) -> DomainResult<Self> {
        if raw.len() != 64
            || !raw
                .bytes()
                .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
        {
            return Err(DomainError::invalid_value("content_hash"));
        }
        let mut bytes = [0_u8; 32];
        for (index, byte) in bytes.iter_mut().enumerate() {
            let start = index * 2;
            *byte = u8::from_str_radix(&raw[start..start + 2], 16)
                .map_err(|_| DomainError::invalid_value("content_hash"))?;
        }
        Ok(Self(bytes))
    }

    /// Calcula o SHA-256 da serialização JSON canônica de um valor tipado.
    ///
    /// O workspace não habilita `preserve_order`; objetos são ordenados por
    /// chave e a ordem dos campos de structs é fixada pelo tipo.
    pub fn compute_json<T: Serialize>(value: &T) -> DomainResult<Self> {
        let bytes = serde_json::to_vec(value)
            .map_err(|_| DomainError::invariant("payload deve ser serializável"))?;
        Ok(Self(Sha256::digest(&bytes).into()))
    }

    /// Calcula o SHA-256 de bytes já materializados por um adapter.
    pub fn compute_bytes(bytes: &[u8]) -> Self {
        Self(Sha256::digest(bytes).into())
    }
}

impl FromStr for ContentHash {
    type Err = DomainError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        Self::from_hex(raw)
    }
}

impl fmt::Display for ContentHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for byte in &self.0 {
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}

impl Serialize for ContentHash {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for ContentHash {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::from_hex(&raw).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_tem_serializacao_hex_canonica() {
        let hash = ContentHash::compute_bytes(b"sheeps");
        let encoded = serde_json::to_string(&hash).unwrap();
        assert_eq!(encoded, format!("\"{hash}\""));
        assert_eq!(serde_json::from_str::<ContentHash>(&encoded).unwrap(), hash);
        assert_eq!(ContentHash::from_hex(&hash.to_string()).unwrap(), hash);
    }

    #[test]
    fn hash_rejeita_formato_nao_canonico() {
        for raw in ["", "00", &"A".repeat(64), &"g".repeat(64)] {
            assert!(ContentHash::from_hex(raw).is_err());
        }
    }

    #[test]
    fn json_de_objetos_ordena_chaves() {
        let left = serde_json::json!({"b": 2, "a": 1});
        let right = serde_json::json!({"a": 1, "b": 2});
        assert_eq!(
            ContentHash::compute_json(&left).unwrap(),
            ContentHash::compute_json(&right).unwrap()
        );
    }
}
