//! HMAC-SHA-256, digests and constant-time comparison.
//!
//! The signature authenticates the whole request envelope, not only the body,
//! so a replay with a modified event or idempotency key fails verification:
//!
//! ```text
//! signed_payload = timestamp + "." + event + "." + idempotency_key + "." + raw_request_body_bytes
//! v1             = lowercase_hex(HMAC-SHA-256(secret, signed_payload))
//! ```
//!
//! The body is always the exact received bytes, never a re-serialization. The
//! secret is never logged, persisted or returned.

use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

use crate::error::{ServerError, ServerResult};

type HmacSha256 = Hmac<Sha256>;

/// SHA-256 digest as lowercase hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    hex::encode(digest)
}

/// Compares two byte strings independently of their content.
pub fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut difference = 0_u8;
    for (a, b) in left.iter().zip(right.iter()) {
        difference |= a ^ b;
    }
    difference == 0
}

/// Signature computed over the timestamp, event, idempotency key and raw body.
pub fn sign(
    secret: &[u8],
    timestamp: i64,
    event: &str,
    idempotency_key: &str,
    body: &[u8],
) -> ServerResult<String> {
    let mut mac = HmacSha256::new_from_slice(secret).map_err(|_| ServerError::Internal)?;
    mac.update(timestamp.to_string().as_bytes());
    for part in [event.as_bytes(), idempotency_key.as_bytes(), body] {
        mac.update(b".");
        mac.update(part);
    }
    Ok(hex::encode(mac.finalize().into_bytes()))
}

/// Verifies a list of `v1` values against the expected HMAC.
///
/// Any valid value is accepted (key rotation with two `v1` values in the
/// header); the comparison is constant-time and an empty header is never
/// valid.
pub fn verify_any(
    secret: &[u8],
    timestamp: i64,
    event: &str,
    idempotency_key: &str,
    body: &[u8],
    candidates: &[String],
) -> bool {
    if candidates.is_empty() {
        return false;
    }
    let Ok(expected) = sign(secret, timestamp, event, idempotency_key, body) else {
        return false;
    };
    let expected = expected.as_bytes();
    candidates.iter().any(|candidate| {
        let candidate = candidate.trim();
        // The contract requires lowercase hex; reject uppercase and whitespace.
        candidate.len() == expected.len()
            && !candidate.is_empty()
            && candidate
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
            && constant_time_eq(candidate.as_bytes(), expected)
    })
}

/// Computes the hex hash of an opaque token already in clear text (never persisted).
pub fn token_hash(token: &str) -> String {
    sha256_hex(token.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signature_matches_the_contract_vector() {
        // Independent vector: HMAC-SHA256(secret, "ts.event.key.body").
        let signature = sign(
            b"secret",
            1_795_000_000,
            "github.push",
            "github:push:1",
            br#"{"event":"github.push"}"#,
        )
        .unwrap();
        assert_eq!(signature.len(), 64);
        assert!(signature.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_eq!(
            signature, "01df9dc8e96faa1ef959ad402db0b95beea483ec55b721bdecade32083c03c01",
            "independent vector: HMAC-SHA256(secret, timestamp.event.key.body)"
        );
    }

    #[test]
    fn changed_body_timestamp_event_or_key_fails() {
        let signature = sign(b"secret", 10, "ev", "key", b"body").unwrap();
        let reference = std::slice::from_ref(&signature);
        assert!(verify_any(b"secret", 10, "ev", "key", b"body", reference));
        assert!(!verify_any(b"secret", 10, "ev", "key", b"body!", reference));
        assert!(!verify_any(b"secret", 11, "ev", "key", b"body", reference));
        assert!(!verify_any(
            b"secret", 10, "other", "key", b"body", reference
        ));
        assert!(!verify_any(
            b"secret", 10, "ev", "other", b"body", reference
        ));
        assert!(!verify_any(b"other", 10, "ev", "key", b"body", reference));
    }

    #[test]
    fn accepts_rotation_and_rejects_uppercase() {
        let old = sign(b"old", 10, "ev", "key", b"body").unwrap();
        let new = sign(b"new", 10, "ev", "key", b"body").unwrap();
        assert!(verify_any(
            b"new",
            10,
            "ev",
            "key",
            b"body",
            &[old, new.clone()]
        ));
        assert!(!verify_any(
            b"new",
            10,
            "ev",
            "key",
            b"body",
            &[new.to_uppercase(), "deadbeef".into()]
        ));
    }

    #[test]
    fn constant_comparison_rejects_different_lengths() {
        assert!(!constant_time_eq(b"abc", b"ab"));
        assert!(constant_time_eq(b"abc", b"abc"));
    }
}
