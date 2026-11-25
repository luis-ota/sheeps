//! Artifact staging for screenshots, recordings, uploads, and downloads.
//!
//! A bot never supplies a path. The gateway derives a staging path from the
//! run and an `artifact_id`, hands it to the adapter, then stores the file with
//! a SHA-256 receipt. Uploads resolve the same way.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use sheeps_core::hash::ContentHash;
use sheeps_core::ids::RunId;

use crate::error::{BrowserError, BrowserResult};
use crate::profile::DataClass;

const ALLOWED_EXTENSIONS: [&str; 5] = ["png", "jpg", "jpeg", "webp", "webm"];

/// Receipt for a stored browser artifact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactReceipt {
    /// Caller-supplied opaque artifact id.
    pub artifact_id: String,
    /// SHA-256 of the bytes.
    pub content_hash: ContentHash,
    /// Stored size.
    pub size_bytes: u64,
    /// Classification inherited from the profile.
    pub classification: DataClass,
}

/// Gateway-owned staging and storage.
pub trait ArtifactSink: Send {
    /// Path inside the run staging directory.
    fn stage_path(&self, run: RunId, artifact_id: &str, extension: &str) -> BrowserResult<PathBuf>;

    /// Persist the staged file and return its receipt.
    fn commit(
        &mut self,
        run: RunId,
        artifact_id: &str,
        path: &Path,
        max_bytes: u64,
        classification: DataClass,
    ) -> BrowserResult<ArtifactReceipt>;
}

/// Resolve a previously stored artifact for upload.
pub trait ArtifactSource: Send {
    /// Path of a stored artifact, validated and size-checked.
    fn upload_path(&self, run: RunId, artifact_id: &str, max_bytes: u64) -> BrowserResult<PathBuf>;
}

/// Combined artifact interface used by the gateway.
pub trait ArtifactStore: ArtifactSink + ArtifactSource {}

impl<T: ArtifactSink + ArtifactSource> ArtifactStore for T {}

/// Filesystem implementation with separate staging and store trees.
#[derive(Debug, Clone)]
pub struct LocalArtifacts {
    root: PathBuf,
    extensions: BTreeSet<String>,
}

impl LocalArtifacts {
    /// Build a store rooted at a dedicated directory.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            extensions: ALLOWED_EXTENSIONS
                .iter()
                .map(|ext| (*ext).to_owned())
                .collect(),
        }
    }

    fn staged_file(
        &self,
        run: RunId,
        artifact_id: &str,
        extension: &str,
    ) -> BrowserResult<PathBuf> {
        validate_artifact_id(artifact_id)?;
        let extension = extension.to_ascii_lowercase();
        if !self.extensions.contains(&extension) {
            return Err(BrowserError::ArtifactDenied("extension"));
        }
        Ok(self
            .root
            .join("staging")
            .join(run.to_string())
            .join(format!("{artifact_id}.{extension}")))
    }

    fn stored_file(&self, run: RunId, artifact_id: &str) -> BrowserResult<PathBuf> {
        validate_artifact_id(artifact_id)?;
        Ok(self
            .root
            .join("store")
            .join(run.to_string())
            .join(artifact_id)
            .join("content"))
    }
}

impl ArtifactSink for LocalArtifacts {
    fn stage_path(&self, run: RunId, artifact_id: &str, extension: &str) -> BrowserResult<PathBuf> {
        let path = self.staged_file(run, artifact_id, extension)?;
        let parent = path.parent().ok_or(BrowserError::ArtifactDenied("path"))?;
        fs::create_dir_all(parent).map_err(|_| BrowserError::Unavailable("artifact_staging"))?;
        Ok(path)
    }

    fn commit(
        &mut self,
        run: RunId,
        artifact_id: &str,
        path: &Path,
        max_bytes: u64,
        classification: DataClass,
    ) -> BrowserResult<ArtifactReceipt> {
        if !path.starts_with(&self.root) {
            return Err(BrowserError::ArtifactDenied("path"));
        }
        let metadata = fs::metadata(path).map_err(|_| BrowserError::ArtifactDenied("missing"))?;
        if !metadata.is_file() {
            return Err(BrowserError::ArtifactDenied("file"));
        }
        if metadata.len() > max_bytes {
            return Err(BrowserError::Quota("artifact"));
        }
        let bytes = fs::read(path).map_err(|_| BrowserError::Unavailable("artifact_read"))?;
        let content_hash = ContentHash::compute_bytes(&bytes);
        let destination = self.stored_file(run, artifact_id)?;
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent).map_err(|_| BrowserError::Unavailable("artifact_store"))?;
        }
        if destination.exists() {
            fs::remove_file(&destination)
                .map_err(|_| BrowserError::Unavailable("artifact_replace"))?;
        }
        fs::rename(path, &destination).map_err(|_| BrowserError::Unavailable("artifact_commit"))?;
        Ok(ArtifactReceipt {
            artifact_id: artifact_id.to_owned(),
            content_hash,
            size_bytes: bytes.len() as u64,
            classification,
        })
    }
}

impl ArtifactSource for LocalArtifacts {
    fn upload_path(&self, run: RunId, artifact_id: &str, max_bytes: u64) -> BrowserResult<PathBuf> {
        let path = self.stored_file(run, artifact_id)?;
        let metadata = fs::metadata(&path).map_err(|_| BrowserError::ArtifactDenied("missing"))?;
        if !metadata.is_file() {
            return Err(BrowserError::ArtifactDenied("file"));
        }
        if metadata.len() > max_bytes {
            return Err(BrowserError::Quota("upload"));
        }
        Ok(path)
    }
}

fn validate_artifact_id(raw: &str) -> BrowserResult<()> {
    if raw.is_empty() || raw.len() > 128 {
        return Err(BrowserError::ArtifactDenied("id"));
    }
    if !raw
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        || raw == "."
        || raw == ".."
    {
        return Err(BrowserError::ArtifactDenied("id"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ulid::Ulid;

    fn root() -> PathBuf {
        std::env::temp_dir().join(format!("sheeps-browser-artifacts-{}", Ulid::new()))
    }

    #[test]
    fn screenshot_is_staged_hashed_and_stored() {
        let root = root();
        let mut store = LocalArtifacts::new(root.clone());
        let run = RunId::from_ulid(Ulid::new());
        let path = store.stage_path(run, "shot-1", "png").unwrap();
        fs::write(&path, b"png-bytes").unwrap();
        let receipt = store
            .commit(run, "shot-1", &path, 1_024, DataClass::Public)
            .unwrap();
        assert_eq!(receipt.size_bytes, 9);
        assert_eq!(
            receipt.content_hash,
            ContentHash::compute_bytes(b"png-bytes")
        );
        assert!(!path.exists());
        assert!(store.upload_path(run, "shot-1", 1_024).is_ok());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn path_traversal_and_unknown_extensions_are_refused() {
        let root = root();
        let store = LocalArtifacts::new(root.clone());
        let run = RunId::from_ulid(Ulid::new());
        for id in ["../x", "a/b", "..", ""] {
            assert!(store.stage_path(run, id, "png").is_err(), "accepted {id}");
        }
        assert!(store.stage_path(run, "ok", "exe").is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn oversized_artifact_is_refused_before_storage() {
        let root = root();
        let mut store = LocalArtifacts::new(root.clone());
        let run = RunId::from_ulid(Ulid::new());
        let path = store.stage_path(run, "big", "webp").unwrap();
        fs::write(&path, vec![0_u8; 64]).unwrap();
        assert_eq!(
            store
                .commit(run, "big", &path, 10, DataClass::Public)
                .unwrap_err(),
            BrowserError::Quota("artifact")
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn artifact_outside_the_root_is_refused() {
        let root = root();
        let mut store = LocalArtifacts::new(root.clone());
        let run = RunId::from_ulid(Ulid::new());
        let outer = std::env::temp_dir().join(format!("outside-{}", Ulid::new()));
        fs::write(&outer, b"x").unwrap();
        assert_eq!(
            store
                .commit(run, "x", &outer, 100, DataClass::Public)
                .unwrap_err(),
            BrowserError::ArtifactDenied("path")
        );
        let _ = fs::remove_file(outer);
        let _ = fs::remove_dir_all(&root);
    }
}
