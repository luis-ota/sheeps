//! HMAC-SHA-256, digests and constant-time comparison.
//!
//! The signature authenticates the whole request envelope, not only the body,
//! so a replay with a modified event or idempotency key fails verification.
//! Protocol `v2` frames every field with its length, so no two different
//! envelopes produce the same bytes (a separator-based concatenation would let
//! key `x` with body `1.2` collide with key `x.1` and body `2`):
//!
//! ```text
//! frame(p)       = u64_be(len(p)) || p
//! signed_payload = frame("sheeps-hook-v2") || frame(timestamp) || frame(event)
//!                  || frame(idempotency_key) || frame(raw_request_body_bytes)
//! v2             = lowercase_hex(HMAC-SHA-256(secret, signed_payload))
//! ```
//!
//! The header carries `t=<timestamp>,v2=<hex>`. The `v1` format (separator
//! based) is retired and no longer verifies. The body is always the exact
//! received bytes, never a re-serialization. The secret is never logged,
//! persisted or returned.

use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

use crate::error::{ServerError, ServerResult};

type HmacSha256 = Hmac<Sha256>;

/// Protocol domain separator, the first framed field of every signature.
pub const SIGNATURE_DOMAIN: &str = "sheeps-hook-v2";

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

fn frame(mac: &mut HmacSha256, part: &[u8]) {
    mac.update(&(part.len() as u64).to_be_bytes());
    mac.update(part);
}

/// Keyed MAC over the framed envelope, not yet finalized.
fn envelope_mac(
    secret: &[u8],
    timestamp: i64,
    event: &str,
    idempotency_key: &str,
    body: &[u8],
) -> ServerResult<HmacSha256> {
    let mut mac = HmacSha256::new_from_slice(secret).map_err(|_| ServerError::Internal)?;
    let timestamp = timestamp.to_string();
    frame(&mut mac, SIGNATURE_DOMAIN.as_bytes());
    frame(&mut mac, timestamp.as_bytes());
    frame(&mut mac, event.as_bytes());
    frame(&mut mac, idempotency_key.as_bytes());
    frame(&mut mac, body);
    Ok(mac)
}

/// Signature (`v2` value) over the timestamp, event, idempotency key and body.
pub fn sign(
    secret: &[u8],
    timestamp: i64,
    event: &str,
    idempotency_key: &str,
    body: &[u8],
) -> ServerResult<String> {
    let mac = envelope_mac(secret, timestamp, event, idempotency_key, body)?;
    Ok(hex::encode(mac.finalize().into_bytes()))
}

/// Verifies a list of `v2` values against the envelope.
///
/// Any valid value is accepted (key rotation with two `v2` values in the
/// header). Each candidate is decoded and checked with the MAC's own
/// constant-time `verify_slice`; uppercase hex and whitespace are rejected.
/// An empty list is never valid.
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
    let Ok(mac) = envelope_mac(secret, timestamp, event, idempotency_key, body) else {
        return false;
    };
    candidates.iter().any(|candidate| {
        let candidate = candidate.as_str();
        let is_lowercase_hex = candidate.len() == 64
            && candidate
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
        if !is_lowercase_hex {
            return false;
        }
        match hex::decode(candidate) {
            Ok(expected) => mac.clone().verify_slice(&expected).is_ok(),
            Err(_) => false,
        }
    })
}

/// Computes the hex hash of an opaque token already in clear text (never persisted).
pub fn token_hash(token: &str) -> String {
    sha256_hex(token.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds the `v2` MAC by hand, from the documented framing, so the test
    /// does not depend on `sign` for its expectation.
    fn reference(secret: &[u8], parts: &[&[u8]]) -> String {
        let mut mac = HmacSha256::new_from_slice(secret).unwrap();
        for part in parts {
            mac.update(&(part.len() as u64).to_be_bytes());
            mac.update(part);
        }
        hex::encode(mac.finalize().into_bytes())
    }

    #[test]
    fn signature_matches_the_framed_reference() {
        let body = br#"{"event":"github.push"}"#;
        let signature = sign(
            b"secret",
            1_795_000_000,
            "github.push",
            "github:push:1",
            body,
        )
        .unwrap();
        assert_eq!(
            signature,
            reference(
                b"secret",
                &[
                    SIGNATURE_DOMAIN.as_bytes(),
                    b"1795000000",
                    b"github.push",
                    b"github:push:1",
                    body,
                ],
            )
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

    /// Regression: key `x` with body `1.2` and key `x.1` with body `2` were
    /// the same bytes under the separator-based v1 framing.
    #[test]
    fn signature_of_a_split_pair_does_not_validate_the_altered_one() {
        let original = sign(b"secret", 10, "github.push", "x", b"1.2").unwrap();
        let altered = sign(b"secret", 10, "github.push", "x.1", b"2").unwrap();
        assert_ne!(original, altered);
        let original_only = std::slice::from_ref(&original);
        assert!(verify_any(
            b"secret",
            10,
            "github.push",
            "x",
            b"1.2",
            original_only
        ));
        assert!(!verify_any(
            b"secret",
            10,
            "github.push",
            "x.1",
            b"2",
            original_only
        ));
        // The altered tuple has its own distinct, valid signature: framing
        // binds each field, so the two deliveries cannot share a signature.
        assert!(verify_any(
            b"secret",
            10,
            "github.push",
            "x.1",
            b"2",
            std::slice::from_ref(&altered)
        ));
    }

    /// Same length, one hex digit changed: the production comparison rejects it.
    #[test]
    fn same_length_mismatch_is_rejected() {
        let signature = sign(b"secret", 10, "ev", "key", b"body").unwrap();
        let mut tampered = signature.clone().into_bytes();
        let last = tampered.len() - 1;
        tampered[last] = if tampered[last] == b'0' { b'1' } else { b'0' };
        let tampered = String::from_utf8(tampered).unwrap();
        assert_eq!(tampered.len(), signature.len());
        assert!(!verify_any(
            b"secret",
            10,
            "ev",
            "key",
            b"body",
            &[tampered]
        ));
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
