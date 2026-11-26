//! Operator-supplied provider credentials and cloud policy.
//!
//! A credential comes from exactly one source: an environment variable, or a
//! file that must be a private regular file (mode `0600`, not a symlink).
//! Supplying both is ambiguous and refused. Values are wrapped in
//! [`SecretString`] at load time. Errors name the source, never the value, and
//! nothing here implements `Serialize` or logs.

use std::io::Read;
use std::path::Path;

use secrecy::SecretString;

use crate::error::{ToolError, ToolResult};

/// Environment variable holding the Exa API key.
pub const EXA_API_KEY_ENV: &str = "EXA_API_KEY";
/// Environment variable holding the Firecrawl Local bearer token.
pub const FIRECRAWL_TOKEN_ENV: &str = "FIRECRAWL_LOCAL_TOKEN";
/// Firecrawl Local cloud switch. It must be present and exactly `off`.
pub const FIRECRAWL_CLOUD_ENV: &str = "FIRECRAWL_CLOUD";

const MAX_SECRET_BYTES: usize = 4_096;

/// Load one credential from `env_name` or from `file`, never both.
///
/// `lookup` is the environment reader. Production passes `std::env::var`;
/// tests pass a closure so no process-global state is touched.
pub fn load_secret(
    env_name: &str,
    file: Option<&Path>,
    lookup: impl Fn(&str) -> Option<String>,
) -> ToolResult<SecretString> {
    let from_env = lookup(env_name).filter(|value| !value.is_empty());
    match (from_env, file) {
        (Some(_), Some(_)) => Err(ToolError::SecretUnavailable),
        (Some(value), None) => parse_secret(&value),
        (None, Some(path)) => parse_secret(&read_private_file(path)?),
        (None, None) => Err(ToolError::SecretUnavailable),
    }
}

/// Require the Firecrawl cloud switch to be explicitly `off`.
///
/// An absent setting is refused too: Firecrawl forwards unknown routes to its
/// cloud unless the switch says otherwise, so silence is not a safe default.
pub fn require_firecrawl_cloud_off(setting: Option<&str>) -> ToolResult<()> {
    match setting.map(str::trim) {
        Some(value) if value.eq_ignore_ascii_case("off") => Ok(()),
        _ => Err(ToolError::CloudFallback),
    }
}

fn parse_secret(raw: &str) -> ToolResult<SecretString> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_SECRET_BYTES
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(ToolError::SecretUnavailable);
    }
    Ok(SecretString::from(trimmed.to_owned()))
}

#[cfg(unix)]
fn read_private_file(path: &Path) -> ToolResult<String> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    // `symlink_metadata` does not follow links, so a symlink is never a regular file.
    let before = std::fs::symlink_metadata(path).map_err(|_| ToolError::SecretUnavailable)?;
    if !before.file_type().is_file() || before.permissions().mode() & 0o777 != 0o600 {
        return Err(ToolError::SecretInsecure);
    }
    let file = std::fs::File::open(path).map_err(|_| ToolError::SecretUnavailable)?;
    let opened = file.metadata().map_err(|_| ToolError::SecretUnavailable)?;
    // Re-check the opened handle: it must be the same inode, still private.
    if opened.dev() != before.dev()
        || opened.ino() != before.ino()
        || opened.permissions().mode() & 0o777 != 0o600
    {
        return Err(ToolError::SecretInsecure);
    }
    let mut contents = String::new();
    file.take(MAX_SECRET_BYTES as u64 + 1)
        .read_to_string(&mut contents)
        .map_err(|_| ToolError::SecretUnavailable)?;
    if contents.len() > MAX_SECRET_BYTES {
        return Err(ToolError::SecretUnavailable);
    }
    Ok(contents)
}

#[cfg(not(unix))]
fn read_private_file(_path: &Path) -> ToolResult<String> {
    // Permission bits cannot be verified portably, so file sources fail closed.
    Err(ToolError::SecretInsecure)
}

#[cfg(test)]
mod tests {
    use super::*;
    use secrecy::ExposeSecret;

    fn none(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn env_source_loads_and_trims() {
        let secret = load_secret(EXA_API_KEY_ENV, None, |name| {
            (name == EXA_API_KEY_ENV).then(|| " exa-test-key\n".to_owned())
        })
        .unwrap();
        assert_eq!(secret.expose_secret(), "exa-test-key");
    }

    #[test]
    fn empty_missing_or_malformed_values_are_refused() {
        assert_eq!(
            load_secret(EXA_API_KEY_ENV, None, none).unwrap_err(),
            ToolError::SecretUnavailable
        );
        assert_eq!(
            load_secret(EXA_API_KEY_ENV, None, |_| Some(String::new())).unwrap_err(),
            ToolError::SecretUnavailable
        );
        assert_eq!(
            load_secret(EXA_API_KEY_ENV, None, |_| Some("two words".into())).unwrap_err(),
            ToolError::SecretUnavailable
        );
    }

    #[test]
    fn debug_output_never_contains_the_value() {
        let secret = load_secret(FIRECRAWL_TOKEN_ENV, None, |_| {
            Some("firecrawl-super-secret".into())
        })
        .unwrap();
        assert!(!format!("{secret:?}").contains("firecrawl-super-secret"));
    }

    #[test]
    fn env_and_file_together_are_ambiguous() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("key");
        std::fs::write(&path, "file-key").unwrap();
        let ambiguous = load_secret(EXA_API_KEY_ENV, Some(path.as_path()), |_| {
            Some("env-key".into())
        });
        assert_eq!(ambiguous.unwrap_err(), ToolError::SecretUnavailable);
    }

    #[test]
    fn firecrawl_cloud_must_be_explicitly_off() {
        assert!(require_firecrawl_cloud_off(Some("off")).is_ok());
        assert!(require_firecrawl_cloud_off(Some(" OFF ")).is_ok());
        for setting in [None, Some("on"), Some(""), Some("auto")] {
            assert_eq!(
                require_firecrawl_cloud_off(setting).unwrap_err(),
                ToolError::CloudFallback,
                "{setting:?}"
            );
        }
    }

    #[cfg(unix)]
    mod file_source {
        use std::os::unix::fs::{PermissionsExt, symlink};

        use super::*;

        fn write_with_mode(path: &Path, mode: u32) {
            std::fs::write(path, "file-key\n").unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        }

        #[test]
        fn private_0600_file_is_accepted() {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("exa.key");
            write_with_mode(&path, 0o600);
            let secret = load_secret(EXA_API_KEY_ENV, Some(path.as_path()), none).unwrap();
            assert_eq!(secret.expose_secret(), "file-key");
        }

        #[test]
        fn group_or_world_readable_file_is_refused_without_reading_it() {
            let directory = tempfile::tempdir().unwrap();
            for mode in [0o640, 0o604, 0o644, 0o666] {
                let path = directory.path().join(format!("key-{mode:o}"));
                write_with_mode(&path, mode);
                assert_eq!(
                    load_secret(EXA_API_KEY_ENV, Some(path.as_path()), none).unwrap_err(),
                    ToolError::SecretInsecure,
                    "{mode:o}"
                );
            }
        }

        #[test]
        fn symlink_to_a_private_file_is_refused() {
            let directory = tempfile::tempdir().unwrap();
            let target = directory.path().join("real.key");
            write_with_mode(&target, 0o600);
            let link = directory.path().join("link.key");
            symlink(&target, &link).unwrap();
            assert_eq!(
                load_secret(EXA_API_KEY_ENV, Some(link.as_path()), none).unwrap_err(),
                ToolError::SecretInsecure
            );
        }

        #[test]
        fn missing_file_reports_unavailable_without_its_path() {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("absent.key");
            assert_eq!(
                load_secret(EXA_API_KEY_ENV, Some(path.as_path()), none).unwrap_err(),
                ToolError::SecretUnavailable
            );
        }
    }
}
