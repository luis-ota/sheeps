//! Flock identity derived from the canonical working directory.
//!
//! A bare directory name is not an identity: two checkouts called `sheeps`
//! would collide. The default id is a hash of the canonical path, so the same
//! directory always maps to the same flock and different directories never
//! share one. Callers may pass an explicit id, but it is validated strictly.

use std::path::Path;

use crate::error::{DomainError, DomainResult};
use crate::hash::ContentHash;

/// Maximum accepted length, matching the database constraint.
pub const MAX_FLOCK_ID: usize = 128;

/// Validates an explicit flock id.
pub fn validate_flock_id(raw: &str) -> DomainResult<()> {
    if raw.is_empty()
        || raw.len() > MAX_FLOCK_ID
        || !raw
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    {
        return Err(DomainError::invalid_value("flock_id"));
    }
    Ok(())
}

/// Derives the default flock id from the canonical path.
pub fn flock_id_for_path(path: &Path) -> DomainResult<String> {
    let canonical = path
        .canonicalize()
        .map_err(|_| DomainError::invalid_value("flock path"))?;
    let rendered = canonical.to_string_lossy();
    if rendered.is_empty() {
        return Err(DomainError::invalid_value("flock path"));
    }
    let hash = ContentHash::compute_bytes(rendered.as_bytes()).to_string();
    let id = format!("flock_{}", &hash[..16]);
    validate_flock_id(&id)?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_ids_are_strict() {
        assert!(validate_flock_id("flock_0123456789abcdef").is_ok());
        for raw in [
            "",
            "with space",
            "slash/inside",
            "../escape",
            &"x".repeat(MAX_FLOCK_ID + 1),
        ] {
            assert!(validate_flock_id(raw).is_err(), "{raw:?}");
        }
    }

    #[test]
    fn derived_id_is_stable_and_path_based() {
        let first = flock_id_for_path(Path::new("/")).unwrap();
        let second = flock_id_for_path(Path::new("/")).unwrap();
        assert_eq!(first, second);
        assert!(first.starts_with("flock_"));
        assert_eq!(first.len(), "flock_".len() + 16);
        validate_flock_id(&first).unwrap();
        let other = flock_id_for_path(Path::new("/tmp")).unwrap();
        assert_ne!(first, other, "different directories get different flocks");
    }
}
