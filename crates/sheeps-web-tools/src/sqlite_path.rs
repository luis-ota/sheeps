//! Validation for SQLite files used as durable production state.

use std::path::{Path, PathBuf};

use crate::error::{ToolError, ToolResult};

/// Require an absolute SQLite file path in an existing private directory.
/// SQLite URI paths are deliberately not accepted: `file:` URIs can select
/// temporary or shared-memory databases despite looking like file names.
pub(crate) fn private_file(path: &Path) -> ToolResult<PathBuf> {
    let raw = path
        .to_str()
        .ok_or(ToolError::InvalidRequest("sqlite_path"))?;
    let lower = raw.to_ascii_lowercase();
    if raw.trim().is_empty()
        || !path.is_absolute()
        || raw == ":memory:"
        || lower.starts_with("file:")
        || lower.contains(":memory:")
        || lower.contains("mode=memory")
    {
        return Err(ToolError::InvalidRequest("sqlite_path"));
    }
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or(ToolError::InvalidRequest("sqlite_path"))?;
    let file_name = path
        .file_name()
        .filter(|name| !name.is_empty() && *name != "." && *name != "..")
        .ok_or(ToolError::InvalidRequest("sqlite_path"))?;
    let parent_meta =
        std::fs::symlink_metadata(parent).map_err(|_| ToolError::InvalidRequest("sqlite_path"))?;
    if !parent_meta.is_dir() || parent_meta.file_type().is_symlink() {
        return Err(ToolError::InvalidRequest("sqlite_path"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if parent_meta.permissions().mode() & 0o077 != 0 {
            return Err(ToolError::InvalidRequest("sqlite_path"));
        }
    }
    #[cfg(not(unix))]
    {
        // This crate cannot prove the directory ACL is private portably.
        return Err(ToolError::InvalidRequest("sqlite_path"));
    }
    let file = parent.join(file_name);
    if let Ok(metadata) = std::fs::symlink_metadata(&file)
        && (metadata.file_type().is_symlink() || !metadata.is_file())
    {
        return Err(ToolError::InvalidRequest("sqlite_path"));
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn accepts_absolute_file_in_private_directory() {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().unwrap();
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = directory.path().join("state.sqlite3");
        assert_eq!(private_file(&path).unwrap(), path);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_memory_uri_and_non_private_paths() {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().unwrap();
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let dir = directory.path().to_string_lossy();
        for raw in [
            ":memory:",
            "",
            "file::memory:",
            "file:state.sqlite?mode=memory&cache=shared",
            "file:///tmp/state.sqlite?mode=memory",
            "relative.sqlite",
        ] {
            assert!(private_file(Path::new(raw)).is_err(), "{raw:?}");
        }
        let public_directory = tempfile::tempdir().unwrap();
        std::fs::set_permissions(
            public_directory.path(),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        assert!(private_file(&public_directory.path().join("db.sqlite")).is_err());
        // Ensure path concatenation does not accidentally change the expected directory.
        assert!(Path::new(dir.as_ref()).is_absolute());
    }
}
