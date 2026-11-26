//! Local identity helpers. No provider token or auth file is read here.

use sha2::{Digest, Sha256};
use ulid::Ulid;

pub fn random_key() -> [u8; 32] {
    let first = Ulid::new().to_bytes();
    let second = Ulid::new().to_bytes();
    let mut key = [0_u8; 32];
    key[..16].copy_from_slice(&first);
    key[16..].copy_from_slice(&second);
    key
}

pub fn email_fingerprint(email: &str, key: &[u8; 32]) -> String {
    let normalized = email.trim().to_ascii_lowercase();
    let mut block = [0_u8; 64];
    block[..32].copy_from_slice(key);
    let mut inner = Sha256::new();
    for byte in block {
        inner.update([byte ^ 0x36]);
    }
    inner.update(b"sheeps-account-subject-v1");
    inner.update(normalized.as_bytes());
    let inner = inner.finalize();
    let mut outer = Sha256::new();
    for byte in block {
        outer.update([byte ^ 0x5c]);
    }
    outer.update(inner);
    format!("{:x}", outer.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_is_stable_case_insensitive_and_keyed() {
        let key = random_key();
        assert_eq!(
            email_fingerprint("User@Example.com", &key),
            email_fingerprint(" user@example.com ", &key)
        );
        assert_ne!(
            email_fingerprint("user@example.com", &key),
            email_fingerprint("user@example.com", &random_key())
        );
        assert!(!email_fingerprint("user@example.com", &key).contains("example.com"));
    }
}
