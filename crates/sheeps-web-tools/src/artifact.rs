//! Artifact storage for oversized web content. Audit records only receipts.

use std::path::PathBuf;
#[cfg(test)]
use std::sync::Arc;

use async_trait::async_trait;
use serde::Serialize;
use sheeps_core::hash::ContentHash;
use tokio::fs::OpenOptions;
use tokio::io::AsyncWriteExt;

use crate::error::{ToolError, ToolResult};

/// Receipt safe to return to a sheep and record in audit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ArtifactReceipt {
    /// Opaque artifact id.
    pub id: String,
    /// SHA-256 of the full bytes.
    pub sha256: ContentHash,
    /// Full size in bytes.
    pub bytes: u64,
    /// Media type.
    pub media_type: String,
    /// Retention in days.
    pub retention_days: u32,
}

/// Storage port for full page and job artifacts.
#[async_trait]
pub trait ArtifactSink: Send + Sync {
    /// Store bytes inside the caller's workspace/run scope.
    async fn put(
        &self,
        workspace_id: &str,
        run_id: &str,
        media_type: &str,
        bytes: Vec<u8>,
        retention_days: u32,
    ) -> ToolResult<ArtifactReceipt>;
}

/// Filesystem artifact sink used by production composition.
///
/// The coordinator must place the root on the web cell's private volume. Files
/// are created with mode `0600` on Unix and are never exposed by the gateway.
pub struct LocalArtifactStore {
    root: PathBuf,
}

impl LocalArtifactStore {
    /// Create a store under a private root directory.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn destination(&self, workspace_id: &str, run_id: &str, id: &str) -> PathBuf {
        self.root.join(workspace_id).join(run_id).join(id)
    }
}

#[async_trait]
impl ArtifactSink for LocalArtifactStore {
    async fn put(
        &self,
        workspace_id: &str,
        run_id: &str,
        media_type: &str,
        bytes: Vec<u8>,
        retention_days: u32,
    ) -> ToolResult<ArtifactReceipt> {
        if workspace_id.is_empty()
            || workspace_id == "."
            || workspace_id == ".."
            || workspace_id.chars().any(char::is_control)
            || run_id.is_empty()
            || run_id == "."
            || run_id == ".."
            || run_id.chars().any(char::is_control)
            || workspace_id.contains(['/', '\\'])
            || run_id.contains(['/', '\\'])
        {
            return Err(ToolError::Artifact("scope"));
        }
        let id = format!("wa_{}", ulid::Ulid::new());
        let path = self.destination(workspace_id, run_id, &id);
        let parent = path.parent().ok_or(ToolError::Artifact("path"))?;
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|_| ToolError::Artifact("create"))?;
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            options.mode(0o600);
        }
        let mut file = options
            .open(&path)
            .await
            .map_err(|_| ToolError::Artifact("open"))?;
        file.write_all(&bytes)
            .await
            .map_err(|_| ToolError::Artifact("write"))?;
        file.flush()
            .await
            .map_err(|_| ToolError::Artifact("flush"))?;
        Ok(ArtifactReceipt {
            id,
            sha256: ContentHash::compute_bytes(&bytes),
            bytes: bytes.len() as u64,
            media_type: media_type.to_owned(),
            retention_days: retention_days.clamp(1, 90),
        })
    }
}

/// In-memory artifact sink used only by tests.
#[cfg(test)]
type StoredArtifact = (String, String, String, String, Vec<u8>, u32);

#[cfg(test)]
#[derive(Debug, Default)]
pub struct MemoryArtifactSink {
    pub(crate) objects: Arc<tokio::sync::Mutex<Vec<StoredArtifact>>>,
}

#[cfg(test)]
#[async_trait]
impl ArtifactSink for MemoryArtifactSink {
    async fn put(
        &self,
        workspace_id: &str,
        run_id: &str,
        media_type: &str,
        bytes: Vec<u8>,
        retention_days: u32,
    ) -> ToolResult<ArtifactReceipt> {
        let id = format!("wa_{}", ulid::Ulid::new());
        self.objects.lock().await.push((
            workspace_id.to_owned(),
            run_id.to_owned(),
            id.clone(),
            media_type.to_owned(),
            bytes.clone(),
            retention_days,
        ));
        Ok(ArtifactReceipt {
            id,
            sha256: ContentHash::compute_bytes(&bytes),
            bytes: bytes.len() as u64,
            media_type: media_type.to_owned(),
            retention_days: retention_days.clamp(1, 90),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn local_artifacts_are_private_and_hashed() {
        let temp = tempfile::tempdir().unwrap();
        let store = LocalArtifactStore::new(temp.path());
        let receipt = store
            .put("workspace", "run", "text/markdown", b"page".to_vec(), 30)
            .await
            .unwrap();
        assert_eq!(receipt.sha256, ContentHash::compute_bytes(b"page"));
        let path = store.destination("workspace", "run", &receipt.id);
        assert_eq!(tokio::fs::read(path).await.unwrap(), b"page");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let metadata = tokio::fs::metadata(store.destination("workspace", "run", &receipt.id))
                .await
                .unwrap();
            assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
        }
    }

    #[test]
    fn receipt_does_not_expose_storage_path() {
        let receipt = ArtifactReceipt {
            id: "wa_test".into(),
            sha256: ContentHash::compute_bytes(b"x"),
            bytes: 1,
            media_type: "text/markdown".into(),
            retention_days: 30,
        };
        assert!(!format!("{receipt:?}").contains(std::path::Path::new("/").to_str().unwrap()));
    }
}
