//! Validation and canonical serialization at the SQLite boundary.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};

use crate::StoreError;

/// Canonical SHA-256 in lowercase hexadecimal.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Sha256Hash(String);

impl Sha256Hash {
    pub fn parse(raw: &str) -> Result<Self, StoreError> {
        validate_hash(raw, "hash")?;
        Ok(Self(raw.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Sha256Hash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for Sha256Hash {
    type Err = StoreError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        Self::parse(raw)
    }
}

pub fn validate_timestamp(value: i64, field: &str) -> Result<(), StoreError> {
    if value < 0 {
        return Err(StoreError::InvalidValue(format!("{field} must be >= 0")));
    }
    Ok(())
}

pub fn validate_ulid(raw: &str, field: &str) -> Result<(), StoreError> {
    let parsed = ulid::Ulid::from_string(raw)
        .map_err(|_| StoreError::InvalidValue(format!("{field} is not a ULID")))?;
    if parsed.to_string() != raw {
        return Err(StoreError::InvalidValue(format!(
            "{field} must be a canonical ULID in uppercase"
        )));
    }
    Ok(())
}

pub fn validate_hash(raw: &str, field: &str) -> Result<(), StoreError> {
    if raw.len() != 64
        || !raw
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(StoreError::InvalidValue(format!(
            "{field} must be a lowercase hexadecimal SHA-256"
        )));
    }
    Ok(())
}

pub fn validate_text(raw: &str, field: &str, max_len: usize) -> Result<(), StoreError> {
    if raw.is_empty() || raw.len() > max_len || raw.contains('\0') {
        return Err(StoreError::InvalidValue(format!(
            "{field} must be between 1 and {max_len} bytes and contain no NUL"
        )));
    }
    Ok(())
}

pub fn json_text<T: Serialize>(value: &T) -> Result<String, StoreError> {
    serde_json::to_string(value).map_err(|error| StoreError::InvalidJson(error.to_string()))
}

pub fn parse_json<T: DeserializeOwned>(raw: &str, field: &str) -> Result<T, StoreError> {
    serde_json::from_str(raw).map_err(|error| StoreError::InvalidJson(format!("{field}: {error}")))
}

/// Hash of a versioned representation. `serde_json` sorts the keys of the Map
/// by default; typed commands avoid formatting and number differences.
pub fn canonical_hash<T: Serialize>(version: u32, value: &T) -> Result<Sha256Hash, StoreError> {
    #[derive(Serialize)]
    struct Envelope<'a, T> {
        version: u32,
        command: &'a T,
    }

    let bytes = serde_json::to_vec(&Envelope {
        version,
        command: value,
    })
    .map_err(|error| StoreError::InvalidJson(error.to_string()))?;
    Ok(Sha256Hash(format!("{:x}", Sha256::digest(bytes))))
}

pub fn payload_hash<T: Serialize>(value: &T) -> Result<Sha256Hash, StoreError> {
    canonical_hash(1, value)
}

/// Saturated exponential backoff, without randomness. The scheduler may add
/// jitter before calling the store; the store never reads the clock.
pub fn exponential_backoff(attempt: u32, base_ms: i64, max_ms: i64) -> i64 {
    if attempt == 0 || base_ms <= 0 || max_ms <= 0 {
        return 0;
    }
    let exponent = attempt.saturating_sub(1).min(31);
    let multiplier = 1_i64 << exponent;
    base_ms.saturating_mul(multiplier).min(max_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_rejects_invalid_format() {
        assert!(Sha256Hash::parse(&"A".repeat(64)).is_err());
        assert!(Sha256Hash::parse(&"a".repeat(63)).is_err());
        assert!(Sha256Hash::parse(&"a".repeat(64)).is_ok());
    }

    #[test]
    fn ulid_requires_canonical_form() {
        assert!(validate_ulid(&ulid::Ulid::new().to_string(), "id").is_ok());
        assert!(validate_ulid("not-a-ulid", "id").is_err());
    }

    #[test]
    fn backoff_is_limited() {
        assert_eq!(exponential_backoff(1, 100, 1_000), 100);
        assert_eq!(exponential_backoff(3, 100, 1_000), 400);
        assert_eq!(exponential_backoff(20, 100, 1_000), 1_000);
    }
}
