//! Durable, coordinator-owned session-grant storage.
//!
//! The repository is a file-backed port: every mutation is written to a
//! temporary file, flushed, renamed over the canonical file, and the parent
//! directory is flushed. A crash after rename leaves either the old or the new
//! complete record, never a truncated one. The path is supplied by the
//! coordinator and never comes from a model argument.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sheeps_core::ids::{BotId, RunId};
use sheeps_core::time::Timestamp;

use super::{
    BrowserError, BrowserResult, GrantKey, ProfileId, SessionGrant, SessionGrantRepository,
    SessionVerb, TabHandle,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredGrant {
    grant_id: String,
    bot_id: String,
    run_id: String,
    profile_id: String,
    tab_handle: Option<String>,
    origins: Vec<String>,
    verbs: Vec<String>,
    expires_at: u64,
    revoked_at: Option<u64>,
    approval_id: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct StoredGrants {
    grants: BTreeMap<String, StoredGrant>,
}

fn key_of(bot: BotId, run: RunId, profile: &ProfileId) -> GrantKey {
    (bot, run, profile.clone())
}

fn key_text(key: &GrantKey) -> String {
    format!("{}:{}:{}", key.0.as_ulid(), key.1.as_ulid(), key.2.as_str())
}

fn encode(grant: &SessionGrant) -> StoredGrant {
    StoredGrant {
        grant_id: grant.grant_id.clone(),
        bot_id: grant.bot_id.as_ulid().to_string(),
        run_id: grant.run_id.as_ulid().to_string(),
        profile_id: grant.profile_id.as_str().to_owned(),
        tab_handle: grant
            .tab_handle
            .as_ref()
            .map(|handle| handle.as_str().to_owned()),
        origins: grant.origins.iter().map(ToString::to_string).collect(),
        verbs: grant
            .verbs
            .iter()
            .map(|verb| verb.as_str().to_owned())
            .collect(),
        expires_at: grant.expires_at.as_millis(),
        revoked_at: grant.revoked_at.map(Timestamp::as_millis),
        approval_id: grant.approval_id.clone(),
    }
}

fn decode(raw: StoredGrant) -> BrowserResult<SessionGrant> {
    let bot_id =
        BotId::parse(&raw.bot_id).map_err(|_| BrowserError::InvalidRequest("grant.bot"))?;
    let run_id =
        RunId::parse(&raw.run_id).map_err(|_| BrowserError::InvalidRequest("grant.run"))?;
    let profile_id = ProfileId::parse(&raw.profile_id)?;
    let tab_handle = raw
        .tab_handle
        .as_deref()
        .map(TabHandle::parse)
        .transpose()?;
    let mut origins = BTreeSet::new();
    for origin in &raw.origins {
        origins.insert(crate::origin::Origin::parse(origin)?);
    }
    let mut verbs = BTreeSet::new();
    for verb in &raw.verbs {
        verbs.insert(match verb.as_str() {
            "read" => SessionVerb::Read,
            "act" => SessionVerb::Act,
            _ => return Err(BrowserError::InvalidRequest("grant.verb")),
        });
    }
    Ok(SessionGrant {
        grant_id: raw.grant_id,
        bot_id,
        run_id,
        profile_id,
        tab_handle,
        origins,
        verbs,
        expires_at: Timestamp::from_millis(raw.expires_at),
        revoked_at: raw.revoked_at.map(Timestamp::from_millis),
        approval_id: raw.approval_id,
    })
}

/// A durable session-grant repository backed by one JSON file.
///
/// Construct one per coordinator, pointed at its private grant directory. The
/// clone shares only the path, so rebuilding the repository observes revocations
/// written by a previous instance.
#[derive(Debug, Clone)]
pub struct FileGrantRepository {
    path: PathBuf,
}

impl FileGrantRepository {
    /// Open (or create) the grant file at `path`.
    pub fn open(path: impl Into<PathBuf>) -> BrowserResult<Self> {
        let path = path.into();
        let parent = path
            .parent()
            .ok_or(BrowserError::InvalidRequest("grant.path"))?;
        fs::create_dir_all(parent).map_err(|_| BrowserError::Unavailable("grant_storage"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }
        if !path.exists() {
            Self::write_all(&path, &StoredGrants::default())?;
        }
        Ok(Self { path })
    }

    /// Path of the durable grant file (diagnostics only).
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn read_all(&self) -> BrowserResult<StoredGrants> {
        let mut bytes = Vec::new();
        File::open(&self.path)
            .map_err(|_| BrowserError::Unavailable("grant_storage"))?
            .read_to_end(&mut bytes)
            .map_err(|_| BrowserError::Unavailable("grant_storage"))?;
        serde_json::from_slice(&bytes).map_err(|_| BrowserError::Unavailable("grant_storage"))
    }

    fn write_all(path: &Path, records: &StoredGrants) -> BrowserResult<()> {
        let bytes =
            serde_json::to_vec(records).map_err(|_| BrowserError::Unavailable("grant_storage"))?;
        let temp = path.with_extension("tmp");
        {
            let mut file = OpenOptions::new()
                .create(true)
                .truncate(true)
                .write(true)
                .open(&temp)
                .map_err(|_| BrowserError::Unavailable("grant_storage"))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = file.set_permissions(fs::Permissions::from_mode(0o600));
            }
            file.write_all(&bytes)
                .map_err(|_| BrowserError::Unavailable("grant_storage"))?;
            file.sync_all()
                .map_err(|_| BrowserError::Unavailable("grant_storage"))?;
        }
        fs::rename(&temp, path).map_err(|_| BrowserError::Unavailable("grant_storage"))?;
        #[cfg(unix)]
        {
            if let Some(parent) = path.parent() {
                if let Ok(dir) = File::open(parent) {
                    let _ = dir.sync_all();
                }
            }
        }
        Ok(())
    }

    /// Store or replace one grant, bound to its exact scope.
    pub fn put(&self, grant: SessionGrant) -> BrowserResult<()> {
        let mut records = self.read_all()?;
        records.grants.insert(
            key_text(&key_of(grant.bot_id, grant.run_id, &grant.profile_id)),
            encode(&grant),
        );
        Self::write_all(&self.path, &records)
    }

    /// Revoke a grant. The change is durable before this returns.
    pub fn revoke(
        &self,
        bot: BotId,
        run: RunId,
        profile: &ProfileId,
        at: Timestamp,
    ) -> BrowserResult<bool> {
        let mut records = self.read_all()?;
        let key = key_text(&key_of(bot, run, profile));
        let Some(grant) = records.grants.get_mut(&key) else {
            return Ok(false);
        };
        grant.revoked_at = Some(at.as_millis());
        Self::write_all(&self.path, &records)?;
        Ok(true)
    }

    /// Read the current grant, including revocation, from disk.
    pub fn load_grant(
        &self,
        bot: BotId,
        run: RunId,
        profile: &ProfileId,
    ) -> BrowserResult<Option<SessionGrant>> {
        let records = self.read_all()?;
        let key = key_text(&key_of(bot, run, profile));
        records.grants.get(&key).cloned().map(decode).transpose()
    }
}

impl SessionGrantRepository for FileGrantRepository {
    fn load(
        &self,
        bot: BotId,
        run: RunId,
        profile: &ProfileId,
    ) -> BrowserResult<Option<SessionGrant>> {
        self.load_grant(bot, run, profile)
    }
}
