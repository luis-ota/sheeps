//! Artifact staging for screenshots, recordings, and uploads.
//!
//! A bot never supplies a path. The gateway derives a staging path from the
//! run and an `artifact_id`, hands it to the adapter, then stores the bytes
//! with a SHA-256 receipt and a persisted data classification. Stored
//! artifacts are write-once. An upload never reads the stored file directly:
//! it is sealed into a private copy whose hash and size are bound into the
//! human approval and re-checked before the page sees the file.
//!
//! Symlink-safe file opens use component-wise `symlink_metadata` checks,
//! canonical root containment verification, and `O_NOFOLLOW` on supported
//! platforms without `unsafe`.
//!
//! Gap (see `GAPS.md`): the core `Artifact` aggregate needs an attempt and a
//! run aggregate; this crate keeps a local receipt until the coordinator
//! wires the two together.

use std::collections::BTreeSet;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime};

use sheeps_core::hash::ContentHash;
use sheeps_core::ids::{BotId, RunId};

use crate::error::{BrowserError, BrowserResult};
use crate::profile::DataClass;

const ALLOWED_EXTENSIONS: [&str; 5] = ["png", "jpg", "jpeg", "webp", "webm"];
const CLASS_FILE: &str = "class";
const CONTENT_FILE: &str = "content";
const HASH_FILE: &str = "sha256";
const SIZE_FILE: &str = "size";

/// How many artifacts one run may store.
pub const DEFAULT_MAX_ARTIFACTS_PER_RUN: usize = 64;
/// How many bytes one run may store.
pub const DEFAULT_MAX_BYTES_PER_RUN: u64 = 256 * 1024 * 1024;
/// How long a finished run's stored artifacts are kept for inspection.
pub const DEFAULT_RETENTION_MS: u64 = 24 * 60 * 60 * 1_000;

/// Per-run artifact retention and quota.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArtifactLimits {
    /// Most stored artifacts one run may keep.
    pub max_artifacts_per_run: usize,
    /// Most stored bytes one run may keep.
    pub max_bytes_per_run: u64,
    /// Age past which stored run data is swept.
    pub retention_ms: u64,
}

impl Default for ArtifactLimits {
    fn default() -> Self {
        Self {
            max_artifacts_per_run: DEFAULT_MAX_ARTIFACTS_PER_RUN,
            max_bytes_per_run: DEFAULT_MAX_BYTES_PER_RUN,
            retention_ms: DEFAULT_RETENTION_MS,
        }
    }
}

/// Receipt returned to the caller after an artifact is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactReceipt {
    /// Gateway artifact id.
    pub artifact_id: String,
    /// SHA-256 of the stored bytes.
    pub content_hash: ContentHash,
    /// Stored size in bytes.
    pub size_bytes: u64,
    /// Data class inherited from the profile.
    pub classification: DataClass,
    /// Live page digest when the artifact was captured from a tab.
    pub page_digest: Option<ContentHash>,
    /// Page digest observed immediately before a recording started.
    pub page_digest_before: Option<ContentHash>,
}

/// Stored metadata bound into an upload approval.
///
/// It is read without loading the artifact bytes, so authorization never
/// touches the content and sealing happens only after a human approves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactMetadata {
    /// SHA-256 recorded when the artifact was committed.
    pub content_hash: ContentHash,
    /// Stored size in bytes.
    pub size_bytes: u64,
    /// Data class recorded at commit time.
    pub classification: DataClass,
}

/// Private, immutable copy of a stored artifact prepared for an upload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SealedUpload {
    /// Path of the sealed copy; never shown to a bot.
    pub path: PathBuf,
    /// SHA-256 of the sealed bytes; bound into the approval.
    pub content_hash: ContentHash,
    /// Size in bytes; bound into the approval.
    pub size_bytes: u64,
    /// Persisted data class of the artifact.
    pub classification: DataClass,
}

/// Staging and storage side, keyed by `(bot, run)`.
pub trait ArtifactSink: Send {
    /// Create the staging directory and return the file path for the adapter.
    fn stage_path(
        &self,
        bot: BotId,
        run: RunId,
        artifact_id: &str,
        extension: &str,
    ) -> BrowserResult<PathBuf>;

    /// Move a staged file into write-once storage.
    fn commit(
        &mut self,
        bot: BotId,
        run: RunId,
        artifact_id: &str,
        path: &Path,
        max_bytes: u64,
        classification: DataClass,
    ) -> BrowserResult<ArtifactReceipt>;

    /// Remove one staging file, leaving every other artifact untouched.
    fn discard_staged(
        &mut self,
        bot: BotId,
        run: RunId,
        artifact_id: &str,
        extension: &str,
    ) -> BrowserResult<()>;

    /// Remove staging and sealed copies for a finished run.
    fn discard_run(&mut self, bot: BotId, run: RunId) -> BrowserResult<()>;
}

/// Read side used by uploads, keyed by `(bot, run)`.
pub trait ArtifactSource: Send {
    /// Read the persisted hash, size, and class without loading the content.
    fn inspect(&self, bot: BotId, run: RunId, artifact_id: &str)
    -> BrowserResult<ArtifactMetadata>;

    /// Seal a stored artifact into an immutable private copy and hash it.
    fn seal_upload(
        &self,
        bot: BotId,
        run: RunId,
        artifact_id: &str,
        max_bytes: u64,
    ) -> BrowserResult<SealedUpload>;
}

/// Combined store handed to the gateway.
pub trait ArtifactStore: ArtifactSink + ArtifactSource {}

impl<T: ArtifactSink + ArtifactSource> ArtifactStore for T {}

/// Filesystem artifact store under one root.
#[derive(Debug, Clone)]
pub struct LocalArtifacts {
    root: PathBuf,
    extensions: BTreeSet<String>,
    limits: ArtifactLimits,
}

impl LocalArtifacts {
    /// Store artifacts under `root`.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            extensions: ALLOWED_EXTENSIONS
                .iter()
                .map(|ext| (*ext).to_owned())
                .collect(),
            limits: ArtifactLimits::default(),
        }
    }

    /// Replace the per-run quota and retention.
    pub const fn with_limits(mut self, limits: ArtifactLimits) -> Self {
        self.limits = limits;
        self
    }

    fn run_usage(&self, bot: BotId, run: RunId) -> (usize, u64) {
        let directory = self
            .root
            .join("store")
            .join(bot.to_string())
            .join(run.to_string());
        let Ok(entries) = fs::read_dir(&directory) else {
            return (0, 0);
        };
        let mut count = 0_usize;
        let mut bytes = 0_u64;
        for entry in entries.flatten() {
            if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            count += 1;
            bytes += fs::metadata(entry.path().join(CONTENT_FILE))
                .map(|metadata| metadata.len())
                .unwrap_or(0);
        }
        (count, bytes)
    }

    /// Remove stored run data older than the retention window.
    ///
    /// `now` is injected so a coordinator can sweep with its own clock and a
    /// test can force expiry without waiting.
    pub fn sweep_expired(&self, retention_ms: u64, now: SystemTime) -> usize {
        let mut removed = 0_usize;
        // Staging is swept too: a crash after the adapter writes but before
        // commit must not leave page bytes forever.
        for area in ["store", "staging", "sealed"] {
            let Ok(bot_entries) = fs::read_dir(self.root.join(area)) else {
                continue;
            };
            for bot_entry in bot_entries.flatten() {
                if !bot_entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    continue;
                }
                let Ok(run_entries) = fs::read_dir(bot_entry.path()) else {
                    continue;
                };
                for entry in run_entries.flatten() {
                    let Ok(metadata) = entry.metadata() else {
                        continue;
                    };
                    let expired = metadata
                        .modified()
                        .ok()
                        .and_then(|modified| now.duration_since(modified).ok())
                        .is_some_and(|age| age > Duration::from_millis(retention_ms));
                    if expired
                        && entry.file_type().is_ok_and(|kind| kind.is_dir())
                        && fs::remove_dir_all(entry.path()).is_ok()
                    {
                        removed += 1;
                    }
                }
                if fs::read_dir(bot_entry.path())
                    .map(|mut entries| entries.next().is_none())
                    .unwrap_or(false)
                {
                    let _ = fs::remove_dir(bot_entry.path());
                }
            }
        }
        removed
    }

    /// Count files currently staged for one `(bot, run)`.
    fn staging_count(&self, bot: BotId, run: RunId) -> usize {
        let directory = self
            .root
            .join("staging")
            .join(bot.to_string())
            .join(run.to_string());
        fs::read_dir(directory)
            .map(|entries| {
                entries
                    .flatten()
                    .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
                    .count()
            })
            .unwrap_or(0)
    }

    fn staged_file(
        &self,
        bot: BotId,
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
            .join(bot.to_string())
            .join(run.to_string())
            .join(format!("{artifact_id}.{extension}")))
    }

    fn stored_dir(&self, bot: BotId, run: RunId, artifact_id: &str) -> BrowserResult<PathBuf> {
        validate_artifact_id(artifact_id)?;
        Ok(self
            .root
            .join("store")
            .join(bot.to_string())
            .join(run.to_string())
            .join(artifact_id))
    }

    fn sealed_dir(&self, bot: BotId, run: RunId) -> PathBuf {
        self.root
            .join("sealed")
            .join(bot.to_string())
            .join(run.to_string())
    }
}

impl ArtifactSink for LocalArtifacts {
    fn stage_path(
        &self,
        bot: BotId,
        run: RunId,
        artifact_id: &str,
        extension: &str,
    ) -> BrowserResult<PathBuf> {
        let path = self.staged_file(bot, run, artifact_id, extension)?;
        let parent = path.parent().ok_or(BrowserError::ArtifactDenied("path"))?;
        let _ = self.sweep_expired(self.limits.retention_ms, SystemTime::now());
        if self.staging_count(bot, run) >= self.limits.max_artifacts_per_run {
            return Err(BrowserError::Quota("staging"));
        }
        create_private_dir(parent).map_err(|_| BrowserError::Unavailable("artifact_staging"))?;
        Ok(path)
    }

    fn commit(
        &mut self,
        bot: BotId,
        run: RunId,
        artifact_id: &str,
        path: &Path,
        max_bytes: u64,
        classification: DataClass,
    ) -> BrowserResult<ArtifactReceipt> {
        let bytes = read_regular(&self.root, path, max_bytes, "artifact")?;
        let (stored, stored_bytes) = self.run_usage(bot, run);
        if stored + 1 > self.limits.max_artifacts_per_run
            || stored_bytes.saturating_add(bytes.len() as u64) > self.limits.max_bytes_per_run
        {
            return Err(BrowserError::Quota("artifacts"));
        }
        let content_hash = ContentHash::compute_bytes(&bytes);
        let directory = self.stored_dir(bot, run, artifact_id)?;
        create_private_dir(&directory).map_err(|_| BrowserError::Unavailable("artifact_store"))?;
        // `create_new` makes storage write-once and atomic against a racing id.
        let mut destination = private_file(&directory.join(CONTENT_FILE)).map_err(|error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                BrowserError::ArtifactDenied("exists")
            } else {
                BrowserError::Unavailable("artifact_store")
            }
        })?;
        destination
            .write_all(&bytes)
            .and_then(|()| destination.flush())
            .map_err(|_| BrowserError::Unavailable("artifact_write"))?;
        let mut class_file = private_file(&directory.join(CLASS_FILE))
            .map_err(|_| BrowserError::Unavailable("artifact_class"))?;
        class_file
            .write_all(classification.as_str().as_bytes())
            .and_then(|()| class_file.flush())
            .map_err(|_| BrowserError::Unavailable("artifact_class"))?;
        let mut hash_file = private_file(&directory.join(HASH_FILE))
            .map_err(|_| BrowserError::Unavailable("artifact_hash"))?;
        hash_file
            .write_all(content_hash.to_string().as_bytes())
            .and_then(|()| hash_file.flush())
            .map_err(|_| BrowserError::Unavailable("artifact_hash"))?;
        let mut size_file = private_file(&directory.join(SIZE_FILE))
            .map_err(|_| BrowserError::Unavailable("artifact_size"))?;
        size_file
            .write_all(bytes.len().to_string().as_bytes())
            .and_then(|()| size_file.flush())
            .map_err(|_| BrowserError::Unavailable("artifact_size"))?;
        for file in [CONTENT_FILE, CLASS_FILE, HASH_FILE, SIZE_FILE] {
            make_read_only(&directory.join(file));
        }
        let _ = fs::remove_file(path);
        Ok(ArtifactReceipt {
            artifact_id: artifact_id.to_owned(),
            content_hash,
            size_bytes: bytes.len() as u64,
            classification,
            page_digest: None,
            page_digest_before: None,
        })
    }

    fn discard_staged(
        &mut self,
        bot: BotId,
        run: RunId,
        artifact_id: &str,
        extension: &str,
    ) -> BrowserResult<()> {
        let path = self.staged_file(bot, run, artifact_id, extension)?;
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err(BrowserError::Unavailable("artifact_staging")),
        }
    }

    fn discard_run(&mut self, bot: BotId, run: RunId) -> BrowserResult<()> {
        for directory in [
            self.root
                .join("staging")
                .join(bot.to_string())
                .join(run.to_string()),
            self.root
                .join("store")
                .join(bot.to_string())
                .join(run.to_string()),
            self.sealed_dir(bot, run),
        ] {
            match fs::remove_dir_all(&directory) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return Err(BrowserError::Unavailable("artifact_discard")),
            }
        }
        Ok(())
    }
}

impl ArtifactSource for LocalArtifacts {
    fn inspect(
        &self,
        bot: BotId,
        run: RunId,
        artifact_id: &str,
    ) -> BrowserResult<ArtifactMetadata> {
        let directory = self.stored_dir(bot, run, artifact_id)?;
        // The content must exist; its bytes are never loaded here.
        let content = directory.join(CONTENT_FILE);
        let metadata =
            fs::symlink_metadata(&content).map_err(|_| BrowserError::ArtifactDenied("missing"))?;
        if metadata.file_type().is_symlink() {
            return Err(BrowserError::ArtifactDenied("symlink"));
        }
        if !metadata.file_type().is_file() {
            return Err(BrowserError::ArtifactDenied("file"));
        }
        let hash_raw = read_regular(&self.root, &directory.join(HASH_FILE), 128, "hash")?;
        let content_hash = std::str::from_utf8(&hash_raw)
            .ok()
            .and_then(|raw| ContentHash::from_hex(raw.trim()).ok())
            .ok_or(BrowserError::ArtifactDenied("hash"))?;
        let size_raw = read_regular(&self.root, &directory.join(SIZE_FILE), 32, "size")?;
        let size_bytes = std::str::from_utf8(&size_raw)
            .ok()
            .and_then(|raw| raw.trim().parse::<u64>().ok())
            .ok_or(BrowserError::ArtifactDenied("size"))?;
        if size_bytes != metadata.len() {
            return Err(BrowserError::ArtifactDenied("size"));
        }
        let classification = read_regular(&self.root, &directory.join(CLASS_FILE), 32, "class")
            .ok()
            .and_then(|raw| String::from_utf8(raw).ok())
            .and_then(|raw| DataClass::parse(raw.trim()))
            .unwrap_or(DataClass::Restricted);
        Ok(ArtifactMetadata {
            content_hash,
            size_bytes,
            classification,
        })
    }

    fn seal_upload(
        &self,
        bot: BotId,
        run: RunId,
        artifact_id: &str,
        max_bytes: u64,
    ) -> BrowserResult<SealedUpload> {
        let metadata = self.inspect(bot, run, artifact_id)?;
        let directory = self.stored_dir(bot, run, artifact_id)?;
        let bytes = read_regular(
            &self.root,
            &directory.join(CONTENT_FILE),
            max_bytes,
            "upload",
        )?;
        let content_hash = ContentHash::compute_bytes(&bytes);
        // The persisted receipt is authoritative: bytes that no longer match
        // the hash or size the human approved are refused.
        if content_hash != metadata.content_hash || bytes.len() as u64 != metadata.size_bytes {
            return Err(BrowserError::ArtifactDenied("hash"));
        }
        let classification = metadata.classification;
        let sealed_dir = self.sealed_dir(bot, run);
        create_private_dir(&sealed_dir).map_err(|_| BrowserError::Unavailable("artifact_seal"))?;
        let path = sealed_dir.join(content_hash.to_string());
        match private_file(&path) {
            Ok(mut file) => {
                file.write_all(&bytes)
                    .and_then(|()| file.flush())
                    .map_err(|_| BrowserError::Unavailable("artifact_seal"))?;
                make_read_only(&path);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                // The sealed name is its own hash; verify it was not replaced.
                let existing = read_regular(&self.root, &path, max_bytes, "upload")?;
                if ContentHash::compute_bytes(&existing) != content_hash {
                    return Err(BrowserError::ArtifactDenied("sealed_mismatch"));
                }
            }
            Err(_) => return Err(BrowserError::Unavailable("artifact_seal")),
        }
        Ok(SealedUpload {
            path,
            content_hash,
            size_bytes: bytes.len() as u64,
            classification,
        })
    }
}

/// Open a regular file under `root` without following symlinks and read at
/// most `max_bytes`.
fn read_regular(
    root: &Path,
    path: &Path,
    max_bytes: u64,
    quota: &'static str,
) -> BrowserResult<Vec<u8>> {
    let mut file = open_regular(root, path)?;
    let size = file
        .metadata()
        .map_err(|_| BrowserError::ArtifactDenied("file"))?
        .len();
    if size > max_bytes {
        return Err(BrowserError::Quota(quota));
    }
    let mut bytes = Vec::new();
    std::io::Read::by_ref(&mut file)
        .take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|_| BrowserError::Unavailable("artifact_read"))?;
    if bytes.len() as u64 > max_bytes {
        return Err(BrowserError::Quota(quota));
    }
    Ok(bytes)
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
const O_NOFOLLOW_FLAG: i32 = 0o400000;
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
const O_NOFOLLOW_FLAG: i32 = 0o100000;
#[cfg(target_os = "macos")]
const O_NOFOLLOW_FLAG: i32 = 0x0100;
#[cfg(all(
    unix,
    not(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )),
    not(target_os = "macos")
))]
const O_NOFOLLOW_FLAG: i32 = 0;

fn open_regular(root: &Path, path: &Path) -> BrowserResult<File> {
    let denied = || BrowserError::ArtifactDenied("path");
    let canonical_root = root
        .canonicalize()
        .map_err(|_| BrowserError::ArtifactDenied("missing"))?;
    let relative = path
        .strip_prefix(root)
        .or_else(|_| path.strip_prefix(&canonical_root))
        .map_err(|_| denied())?;
    let mut walked = canonical_root.clone();
    for component in relative.components() {
        let Component::Normal(part) = component else {
            return Err(denied());
        };
        walked.push(part);
        let metadata =
            fs::symlink_metadata(&walked).map_err(|_| BrowserError::ArtifactDenied("missing"))?;
        if metadata.file_type().is_symlink() {
            return Err(BrowserError::ArtifactDenied("symlink"));
        }
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        if O_NOFOLLOW_FLAG != 0 {
            options.custom_flags(O_NOFOLLOW_FLAG);
        }
    }
    let file = options.open(&walked).map_err(|error| {
        if fs::symlink_metadata(&walked).is_ok_and(|meta| meta.file_type().is_symlink()) {
            BrowserError::ArtifactDenied("symlink")
        } else if error.kind() == std::io::ErrorKind::NotFound {
            BrowserError::ArtifactDenied("missing")
        } else {
            BrowserError::ArtifactDenied("file")
        }
    })?;
    let opened = file.metadata().map_err(|_| denied())?;
    if !opened.is_file() {
        return Err(BrowserError::ArtifactDenied("file"));
    }
    let canonical_leaf = walked.canonicalize().map_err(|_| denied())?;
    if !canonical_leaf.starts_with(&canonical_root) {
        return Err(denied());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let checked = fs::symlink_metadata(&walked).map_err(|_| denied())?;
        if checked.dev() != opened.dev() || checked.ino() != opened.ino() {
            return Err(denied());
        }
    }
    Ok(file)
}

fn make_read_only(path: &Path) {
    if let Ok(metadata) = fs::metadata(path) {
        let mut permissions = metadata.permissions();
        permissions.set_readonly(true);
        let _ = fs::set_permissions(path, permissions);
    }
}

/// Create a directory tree readable only by the current user.
fn create_private_dir(path: &Path) -> std::io::Result<()> {
    let mut builder = DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

/// Create a new file readable only by the current user, without following symlinks.
fn private_file(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
        if O_NOFOLLOW_FLAG != 0 {
            options.custom_flags(O_NOFOLLOW_FLAG);
        }
    }
    options.open(path)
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

    fn bot() -> BotId {
        BotId::from_ulid(Ulid::new())
    }

    fn run() -> RunId {
        RunId::from_ulid(Ulid::new())
    }

    fn commit(
        store: &mut LocalArtifacts,
        bot: BotId,
        run: RunId,
        id: &str,
        bytes: &[u8],
        class: DataClass,
    ) -> BrowserResult<ArtifactReceipt> {
        let path = store.stage_path(bot, run, id, "png")?;
        fs::write(&path, bytes).unwrap();
        store.commit(bot, run, id, &path, 1_024, class)
    }

    #[test]
    fn screenshot_is_staged_hashed_and_stored() {
        let root = root();
        let mut store = LocalArtifacts::new(root.clone());
        let bot = bot();
        let run = run();
        let path = store.stage_path(bot, run, "shot-1", "png").unwrap();
        fs::write(&path, b"png-bytes").unwrap();
        let receipt = store
            .commit(bot, run, "shot-1", &path, 1_024, DataClass::Public)
            .unwrap();
        assert_eq!(receipt.size_bytes, 9);
        assert_eq!(
            receipt.content_hash,
            ContentHash::compute_bytes(b"png-bytes")
        );
        assert!(!path.exists());
        let sealed = store.seal_upload(bot, run, "shot-1", 1_024).unwrap();
        assert_eq!(sealed.content_hash, receipt.content_hash);
        assert_eq!(sealed.size_bytes, 9);
        assert_eq!(sealed.classification, DataClass::Public);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn path_traversal_and_unknown_extensions_are_refused() {
        let root = root();
        let store = LocalArtifacts::new(root.clone());
        let bot = bot();
        let run = run();
        for id in ["../x", "a/b", "..", ""] {
            assert!(
                store.stage_path(bot, run, id, "png").is_err(),
                "accepted {id}"
            );
        }
        assert!(store.stage_path(bot, run, "ok", "exe").is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn oversized_artifact_is_refused_before_storage() {
        let root = root();
        let mut store = LocalArtifacts::new(root.clone());
        let bot = bot();
        let run = run();
        let path = store.stage_path(bot, run, "big", "webp").unwrap();
        fs::write(&path, vec![0_u8; 64]).unwrap();
        assert_eq!(
            store
                .commit(bot, run, "big", &path, 10, DataClass::Public)
                .unwrap_err(),
            BrowserError::Quota("artifact")
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn artifact_outside_the_root_is_refused() {
        let root = root();
        let mut store = LocalArtifacts::new(root.clone());
        let bot = bot();
        let run = run();
        let _ = store.stage_path(bot, run, "seed", "png").unwrap();
        let outer = std::env::temp_dir().join(format!("outside-{}", Ulid::new()));
        fs::write(&outer, b"x").unwrap();
        assert_eq!(
            store
                .commit(bot, run, "x", &outer, 100, DataClass::Public)
                .unwrap_err(),
            BrowserError::ArtifactDenied("path")
        );
        let _ = fs::remove_file(outer);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn stored_artifacts_are_write_once() {
        let root = root();
        let mut store = LocalArtifacts::new(root.clone());
        let bot = bot();
        let run = run();
        commit(&mut store, bot, run, "same", b"first", DataClass::Public).unwrap();
        assert_eq!(
            commit(&mut store, bot, run, "same", b"second", DataClass::Public).unwrap_err(),
            BrowserError::ArtifactDenied("exists")
        );
        let sealed = store.seal_upload(bot, run, "same", 1_024).unwrap();
        assert_eq!(sealed.content_hash, ContentHash::compute_bytes(b"first"));
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_staging_file_is_refused() {
        let root = root();
        let mut store = LocalArtifacts::new(root.clone());
        let bot = bot();
        let run = run();
        let target = std::env::temp_dir().join(format!("secret-{}", Ulid::new()));
        fs::write(&target, b"secret").unwrap();
        let staged = store.stage_path(bot, run, "link", "png").unwrap();
        std::os::unix::fs::symlink(&target, &staged).unwrap();
        assert_eq!(
            store
                .commit(bot, run, "link", &staged, 1_024, DataClass::Public)
                .unwrap_err(),
            BrowserError::ArtifactDenied("symlink")
        );
        let _ = fs::remove_file(target);
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_stored_artifact_is_refused_for_upload() {
        let root = root();
        let mut store = LocalArtifacts::new(root.clone());
        let bot = bot();
        let run = run();
        commit(&mut store, bot, run, "real", b"data", DataClass::Public).unwrap();
        let directory = store.stored_dir(bot, run, "evil").unwrap();
        fs::create_dir_all(&directory).unwrap();
        let target = std::env::temp_dir().join(format!("secret-{}", Ulid::new()));
        fs::write(&target, b"secret").unwrap();
        std::os::unix::fs::symlink(&target, directory.join(CONTENT_FILE)).unwrap();
        assert_eq!(
            store.seal_upload(bot, run, "evil", 1_024).unwrap_err(),
            BrowserError::ArtifactDenied("symlink")
        );
        let _ = fs::remove_file(target);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn classification_is_persisted_and_missing_class_is_restricted() {
        let root = root();
        let mut store = LocalArtifacts::new(root.clone());
        let bot = bot();
        let run = run();
        commit(&mut store, bot, run, "conf", b"x", DataClass::Confidential).unwrap();
        assert_eq!(
            store
                .seal_upload(bot, run, "conf", 1_024)
                .unwrap()
                .classification,
            DataClass::Confidential
        );
        let directory = store.stored_dir(bot, run, "conf").unwrap();
        fs::remove_file(directory.join(CLASS_FILE)).unwrap();
        assert_eq!(
            store
                .seal_upload(bot, run, "conf", 1_024)
                .unwrap()
                .classification,
            DataClass::Restricted
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn discard_run_removes_staging_and_sealed_copies() {
        let root = root();
        let mut store = LocalArtifacts::new(root.clone());
        let bot = bot();
        let run = run();
        commit(&mut store, bot, run, "gone", b"data", DataClass::Public).unwrap();
        let sealed = store.seal_upload(bot, run, "gone", 1_024).unwrap();
        let staged = store.stage_path(bot, run, "pending", "png").unwrap();
        fs::write(&staged, b"x").unwrap();
        store.discard_run(bot, run).unwrap();
        assert!(!sealed.path.exists());
        assert!(!staged.exists());
        // Retention also drops the stored artifact, not only staging and seals.
        assert!(
            !root
                .join("store")
                .join(bot.to_string())
                .join(run.to_string())
                .exists()
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn staging_is_swept_and_capped() {
        let root = root();
        let store = LocalArtifacts::new(root.clone()).with_limits(ArtifactLimits {
            max_artifacts_per_run: 1,
            max_bytes_per_run: 1_024,
            retention_ms: DEFAULT_RETENTION_MS,
        });
        let bot = bot();
        let run = run();
        let first = store.stage_path(bot, run, "a", "png").unwrap();
        fs::write(&first, b"x").unwrap();
        // One staged file already consumes the staging cap.
        assert_eq!(
            store.stage_path(bot, run, "b", "png").unwrap_err(),
            BrowserError::Quota("staging")
        );
        // Retention sweeps staging too, so an abandoned write cannot stay.
        let removed = store.sweep_expired(0, SystemTime::now() + Duration::from_secs(5));
        assert!(removed >= 1);
        assert!(!first.exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_run_has_an_artifact_quota() {
        let root = root();
        let mut store = LocalArtifacts::new(root.clone()).with_limits(ArtifactLimits {
            max_artifacts_per_run: 1,
            max_bytes_per_run: 8,
            retention_ms: DEFAULT_RETENTION_MS,
        });
        let bot = bot();
        let run = run();
        commit(&mut store, bot, run, "one", b"1234", DataClass::Public).unwrap();
        assert_eq!(
            commit(&mut store, bot, run, "two", b"1234", DataClass::Public).unwrap_err(),
            BrowserError::Quota("artifacts")
        );
        let tight_root = root.join("tight");
        let mut tight = LocalArtifacts::new(tight_root.clone()).with_limits(ArtifactLimits {
            max_artifacts_per_run: 4,
            max_bytes_per_run: 4,
            retention_ms: DEFAULT_RETENTION_MS,
        });
        assert_eq!(
            commit(&mut tight, bot, run, "three", b"12345", DataClass::Public).unwrap_err(),
            BrowserError::Quota("artifacts")
        );
        let _ = fs::remove_dir_all(&tight_root);
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn artifact_directories_and_files_are_private() {
        use std::os::unix::fs::MetadataExt;

        let root = root();
        let mut store = LocalArtifacts::new(root.clone());
        let bot = bot();
        let run = run();
        let path = store.stage_path(bot, run, "shot", "png").unwrap();
        fs::write(&path, b"bytes").unwrap();
        let staging = path.parent().unwrap();
        assert_eq!(fs::metadata(staging).unwrap().mode() & 0o077, 0);
        store
            .commit(bot, run, "shot", &path, 1_024, DataClass::Public)
            .unwrap();
        let stored = root
            .join("store")
            .join(bot.to_string())
            .join(run.to_string())
            .join("shot");
        assert_eq!(fs::metadata(&stored).unwrap().mode() & 0o077, 0);
        for file in ["content", "class"] {
            let mode = fs::metadata(stored.join(file)).unwrap().mode() & 0o077;
            assert_eq!(mode, 0, "{file} is group/world accessible");
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn expired_run_data_is_swept() {
        let root = root();
        let mut store = LocalArtifacts::new(root.clone());
        let bot = bot();
        let run = run();
        commit(&mut store, bot, run, "old", b"data", DataClass::Public).unwrap();
        let later = SystemTime::now() + Duration::from_secs(3_600);
        // Both the stored run directory and the (now empty) staging directory
        // for the run are past retention.
        assert!(store.sweep_expired(1, later) >= 1);
        assert!(
            !root
                .join("store")
                .join(bot.to_string())
                .join(run.to_string())
                .exists()
        );
        assert!(
            !root
                .join("staging")
                .join(bot.to_string())
                .join(run.to_string())
                .exists()
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn intermediate_symlink_directory_is_refused() {
        let root = root();
        let mut store = LocalArtifacts::new(root.clone());
        let bot = bot();
        let run = run();
        let outside = std::env::temp_dir().join(format!("sheeps-outside-dir-{}", Ulid::new()));
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("shot.png"), b"hijacked").unwrap();
        let bot_dir = root.join("staging").join(bot.to_string());
        fs::create_dir_all(&bot_dir).unwrap();
        std::os::unix::fs::symlink(&outside, bot_dir.join(run.to_string())).unwrap();

        let forged = bot_dir.join(run.to_string()).join("shot.png");
        assert_eq!(
            store
                .commit(bot, run, "shot", &forged, 1_024, DataClass::Public)
                .unwrap_err(),
            BrowserError::ArtifactDenied("symlink")
        );
        let _ = fs::remove_dir_all(&outside);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn bot_and_run_keying_isolates_same_artifact_id() {
        let root = root();
        let mut store = LocalArtifacts::new(root.clone());
        let bot_a = bot();
        let bot_b = bot();
        let run_1 = run();
        let run_2 = run();

        let rec_a = commit(
            &mut store,
            bot_a,
            run_1,
            "shared",
            b"alpha",
            DataClass::Public,
        )
        .unwrap();
        let rec_b = commit(
            &mut store,
            bot_b,
            run_2,
            "shared",
            b"beta",
            DataClass::Public,
        )
        .unwrap();
        assert_ne!(rec_a.content_hash, rec_b.content_hash);

        store.discard_run(bot_a, run_1).unwrap();
        assert!(store.inspect(bot_a, run_1, "shared").is_err());
        assert_eq!(
            store.inspect(bot_b, run_2, "shared").unwrap().content_hash,
            rec_b.content_hash
        );
        let _ = fs::remove_dir_all(&root);
    }
}
