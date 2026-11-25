//! Browser profiles: the cookie boundary and the per-run ephemeral default.
//!
//! Tabs inside one profile share cookies, storage, and sessions. A profile is
//! therefore bound to exactly one bot and one workspace, and the default for a
//! run is a fresh ephemeral profile that is erased when the run ends.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use sheeps_core::ids::{BotId, RunId};

use crate::error::{BrowserError, BrowserResult};

/// Stable profile identifier. Lowercase, path-safe, at most 64 bytes.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProfileId(String);

impl ProfileId {
    /// Validate and wrap a profile id.
    pub fn parse(raw: &str) -> BrowserResult<Self> {
        if raw.is_empty() || raw.len() > 64 || raw == "." || raw == ".." {
            return Err(BrowserError::InvalidRequest("profile_id"));
        }
        if !raw.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_' | b'.')
        }) {
            return Err(BrowserError::InvalidRequest("profile_id"));
        }
        Ok(Self(raw.to_owned()))
    }

    /// Profile for a persistent bot; the id is one bot and one workspace.
    pub fn for_bot(bot: BotId) -> Self {
        Self(format!(
            "bot-{}",
            bot.as_ulid().to_string().to_ascii_lowercase()
        ))
    }

    /// Profile for a single ephemeral run.
    pub fn for_run(run: RunId) -> Self {
        Self(format!(
            "ephemeral-{}",
            run.as_ulid().to_string().to_ascii_lowercase()
        ))
    }

    /// Profile for the operator's borrowed browser.
    pub fn pastor() -> Self {
        Self("pastor".to_owned())
    }

    /// Borrow the id as a string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for ProfileId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Why a profile exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileKind {
    /// Deleted when the run ends; the default.
    EphemeralRun,
    /// Short-lived shared reading profile without login.
    WorkspacePublic,
    /// Persistent, encrypted, owned by one bot.
    Bot,
    /// The operator's real browser, lent explicitly.
    Pastor,
}

/// Data classification of a profile and its origins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DataClass {
    /// Public documents.
    Public,
    /// Internal wiki or tracker.
    Internal,
    /// CRM, email, finance.
    Confidential,
    /// Credentials, payment, sensitive PII.
    Restricted,
}

impl DataClass {
    /// Stable name used in audit and policy.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::Internal => "internal",
            Self::Confidential => "confidential",
            Self::Restricted => "restricted",
        }
    }
}

/// Binding of a profile to one bot and one workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileBinding {
    /// Profile identity.
    pub id: ProfileId,
    /// Lifecycle kind.
    pub kind: ProfileKind,
    /// Owning bot; the pastor profile has no bot owner.
    pub bot_id: Option<BotId>,
    /// Workspace that may use the profile.
    pub workspace_id: String,
    /// Data classification.
    pub class: DataClass,
    /// Whether write actions are refused.
    pub read_only: bool,
    /// Whether cookies and storage are encrypted at rest.
    pub encrypted: bool,
}

impl ProfileBinding {
    /// Create a binding and enforce the profile invariants.
    pub fn new(
        id: ProfileId,
        kind: ProfileKind,
        bot_id: Option<BotId>,
        workspace_id: impl Into<String>,
        class: DataClass,
        read_only: bool,
        encrypted: bool,
    ) -> BrowserResult<Self> {
        let workspace_id = workspace_id.into();
        if workspace_id.is_empty() || workspace_id.len() > 128 {
            return Err(BrowserError::InvalidRequest("workspace_id"));
        }
        match kind {
            ProfileKind::Bot => {
                if bot_id.is_none() {
                    return Err(BrowserError::ProfileDenied);
                }
                if !encrypted {
                    return Err(BrowserError::ProfileDenied);
                }
            }
            ProfileKind::EphemeralRun | ProfileKind::WorkspacePublic => {
                if bot_id.is_none() {
                    return Err(BrowserError::ProfileDenied);
                }
                if encrypted {
                    return Err(BrowserError::ProfileDenied);
                }
            }
            ProfileKind::Pastor => {
                if !read_only {
                    return Err(BrowserError::ProfileDenied);
                }
            }
        }
        Ok(Self {
            id,
            kind,
            bot_id,
            workspace_id,
            class,
            read_only,
            encrypted,
        })
    }

    /// Whether this profile belongs to the caller.
    pub fn belongs_to(&self, bot: BotId, workspace_id: &str) -> bool {
        self.workspace_id == workspace_id
            && match self.kind {
                ProfileKind::Pastor => true,
                _ => self.bot_id == Some(bot),
            }
    }
}

/// Registry of bindings already approved by the coordinator.
#[derive(Debug, Clone, Default)]
pub struct ProfileRegistry {
    profiles: BTreeMap<ProfileId, ProfileBinding>,
}

impl ProfileRegistry {
    /// Register a binding. Duplicate ids are refused, never merged.
    pub fn insert(&mut self, binding: ProfileBinding) -> BrowserResult<()> {
        if self.profiles.contains_key(&binding.id) {
            return Err(BrowserError::ProfileDenied);
        }
        self.profiles.insert(binding.id.clone(), binding);
        Ok(())
    }

    /// Resolve a profile for exactly one bot and workspace.
    pub fn bind(
        &self,
        profile: &ProfileId,
        bot: BotId,
        workspace_id: &str,
    ) -> BrowserResult<ProfileBinding> {
        let binding = self
            .profiles
            .get(profile)
            .ok_or(BrowserError::ProfileDenied)?;
        if !binding.belongs_to(bot, workspace_id) {
            return Err(BrowserError::ProfileDenied);
        }
        Ok(binding.clone())
    }

    /// Read a binding without an ownership check (coordinator-only).
    pub fn get(&self, profile: &ProfileId) -> Option<&ProfileBinding> {
        self.profiles.get(profile)
    }

    /// Number of registered profiles.
    pub fn len(&self) -> usize {
        self.profiles.len()
    }

    /// Whether the registry is empty.
    pub fn is_empty(&self) -> bool {
        self.profiles.is_empty()
    }
}

/// Filesystem layout for ephemeral profiles.
#[derive(Debug, Clone)]
pub struct ProfileFiles {
    root: PathBuf,
}

impl ProfileFiles {
    /// Build a store rooted at a dedicated directory.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Create the profile directory with owner-only permissions.
    pub fn create(&self, id: &ProfileId) -> BrowserResult<PathBuf> {
        let path = self.path_for(id);
        fs::create_dir_all(&path).map_err(|_| BrowserError::Unavailable("profile_create"))?;
        restrict_directory(&path)?;
        Ok(path)
    }

    /// Erase the profile directory. Already absent is success.
    pub fn destroy(&self, id: &ProfileId) -> BrowserResult<()> {
        let path = self.path_for(id);
        match fs::remove_dir_all(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err(BrowserError::Unavailable("profile_destroy")),
        }
    }

    /// Whether the profile directory exists.
    pub fn exists(&self, id: &ProfileId) -> bool {
        self.path_for(id).is_dir()
    }

    /// Root used by this store.
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn path_for(&self, id: &ProfileId) -> PathBuf {
        // `ProfileId::parse` already rejects separators and `..`.
        self.root.join(id.as_str())
    }
}

/// One ephemeral profile created for a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EphemeralProfile {
    /// Binding registered for the run.
    pub binding: ProfileBinding,
    /// Directory created for the browser profile.
    pub directory: PathBuf,
}

/// Create, register, and materialize the default ephemeral profile.
pub fn open_ephemeral(
    files: &ProfileFiles,
    registry: &mut ProfileRegistry,
    bot: BotId,
    run: RunId,
    workspace_id: &str,
    class: DataClass,
) -> BrowserResult<EphemeralProfile> {
    let binding = ProfileBinding::new(
        ProfileId::for_run(run),
        ProfileKind::EphemeralRun,
        Some(bot),
        workspace_id,
        class,
        false,
        false,
    )?;
    let directory = files.create(&binding.id)?;
    if let Err(error) = registry.insert(binding.clone()) {
        let _ = files.destroy(&binding.id);
        return Err(error);
    }
    Ok(EphemeralProfile { binding, directory })
}

/// Retire an ephemeral profile and erase its cookies, storage, and cache.
pub fn close_ephemeral(
    files: &ProfileFiles,
    registry: &mut ProfileRegistry,
    profile: &ProfileId,
) -> BrowserResult<()> {
    let Some(binding) = registry.get(profile) else {
        return files.destroy(profile);
    };
    if binding.kind != ProfileKind::EphemeralRun {
        return Err(BrowserError::ProfileDenied);
    }
    files.destroy(profile)?;
    let _ = registry.profiles.remove(profile);
    Ok(())
}

#[cfg(unix)]
fn restrict_directory(path: &Path) -> BrowserResult<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
        .map_err(|_| BrowserError::Unavailable("profile_permissions"))
}

#[cfg(not(unix))]
fn restrict_directory(_path: &Path) -> BrowserResult<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ulid::Ulid;

    fn unique_root() -> PathBuf {
        std::env::temp_dir().join(format!("sheeps-browser-profiles-{}", Ulid::new()))
    }

    fn ids() -> (BotId, RunId) {
        (BotId::from_ulid(Ulid::new()), RunId::from_ulid(Ulid::new()))
    }

    #[test]
    fn profile_id_is_path_safe() {
        let (bot, _) = ids();
        let id = ProfileId::for_bot(bot);
        assert!(id.as_str().starts_with("bot-"));
        assert!(ProfileId::parse(id.as_str()).is_ok());
        for raw in ["", "..", "a/b", "UPPER", "with space", &"x".repeat(65)] {
            assert!(ProfileId::parse(raw).is_err(), "accepted {raw}");
        }
    }

    #[test]
    fn persistent_profile_must_be_encrypted_and_owned() {
        let (bot, _) = ids();
        let id = ProfileId::for_bot(bot);
        assert!(
            ProfileBinding::new(
                id.clone(),
                ProfileKind::Bot,
                Some(bot),
                "ws",
                DataClass::Confidential,
                false,
                false,
            )
            .is_err()
        );
        assert!(
            ProfileBinding::new(
                id,
                ProfileKind::Bot,
                Some(bot),
                "ws",
                DataClass::Confidential,
                false,
                true,
            )
            .is_ok()
        );
    }

    #[test]
    fn registry_refuses_cross_bot_and_cross_workspace_binds() {
        let (bot, run) = ids();
        let other = BotId::from_ulid(Ulid::new());
        let id = ProfileId::for_run(run);
        let binding = ProfileBinding::new(
            id.clone(),
            ProfileKind::EphemeralRun,
            Some(bot),
            "ws",
            DataClass::Public,
            false,
            false,
        )
        .unwrap();
        let mut registry = ProfileRegistry::default();
        registry.insert(binding).unwrap();
        assert!(registry.bind(&id, bot, "ws").is_ok());
        assert_eq!(
            registry.bind(&id, other, "ws"),
            Err(BrowserError::ProfileDenied)
        );
        assert_eq!(
            registry.bind(&id, bot, "other"),
            Err(BrowserError::ProfileDenied)
        );
    }

    #[test]
    fn ephemeral_profile_is_created_and_erased() {
        let (bot, run) = ids();
        let root = unique_root();
        let files = ProfileFiles::new(root.clone());
        let mut registry = ProfileRegistry::default();
        let profile =
            open_ephemeral(&files, &mut registry, bot, run, "ws", DataClass::Public).unwrap();
        assert!(profile.directory.is_dir());
        assert_eq!(registry.len(), 1);
        close_ephemeral(&files, &mut registry, &profile.binding.id).unwrap();
        assert!(!profile.directory.exists());
        assert!(registry.is_empty());
        // Closing twice is idempotent.
        close_ephemeral(&files, &mut registry, &profile.binding.id).unwrap();
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn pastor_profile_is_never_writable() {
        let (bot, _) = ids();
        assert!(
            ProfileBinding::new(
                ProfileId::pastor(),
                ProfileKind::Pastor,
                None,
                "ws",
                DataClass::Restricted,
                false,
                false,
            )
            .is_err()
        );
        let binding = ProfileBinding::new(
            ProfileId::pastor(),
            ProfileKind::Pastor,
            None,
            "ws",
            DataClass::Restricted,
            true,
            false,
        )
        .unwrap();
        assert!(binding.belongs_to(bot, "ws"));
    }
}
