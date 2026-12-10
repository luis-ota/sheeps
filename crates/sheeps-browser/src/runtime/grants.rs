//! Session grants stored in the canonical SQLite store's settings table.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use sheeps_core::ids::{BotId, RunId};
use sheeps_core::time::Timestamp;
use sheeps_store::{SetSetting, Store};

use super::{
    BrowserError, BrowserResult, ProfileId, SessionGrant, SessionGrantRepository, SessionVerb,
    TabHandle,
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

/// Repository sharing the coordinator's canonical single-writer store.
/// All operations hold its mutex; no parallel grant file is used.
pub struct StoreGrantRepository {
    store: Arc<Mutex<Store>>,
}

impl StoreGrantRepository {
    /// Use the same store instance as the coordinator.
    pub fn new(store: Arc<Mutex<Store>>) -> Self {
        Self { store }
    }

    /// Borrow the underlying canonical store handle.
    pub fn store(&self) -> &Arc<Mutex<Store>> {
        &self.store
    }

    fn key(bot: BotId, run: RunId, profile: &ProfileId) -> String {
        format!(
            "browser.grant.{}.{}.{}",
            bot.as_ulid(),
            run.as_ulid(),
            profile.as_str()
        )
    }

    /// Store or replace a grant in the canonical database.
    pub fn put(&self, grant: SessionGrant) -> BrowserResult<()> {
        let mut store = self
            .store
            .lock()
            .map_err(|_| BrowserError::Unavailable("grant_storage"))?;
        let key = Self::key(grant.bot_id, grant.run_id, &grant.profile_id);
        let value = serde_json::to_value(encode(&grant))
            .map_err(|_| BrowserError::Unavailable("grant_storage"))?;
        store
            .set_setting(SetSetting {
                key,
                value,
                updated_at_ms: 0,
            })
            .map_err(|_| BrowserError::Unavailable("grant_storage"))?;
        Ok(())
    }

    /// Revoke the current grant atomically with respect to other repository operations.
    pub fn revoke(
        &self,
        bot: BotId,
        run: RunId,
        profile: &ProfileId,
        at: Timestamp,
    ) -> BrowserResult<bool> {
        let mut store = self
            .store
            .lock()
            .map_err(|_| BrowserError::Unavailable("grant_storage"))?;
        let key = Self::key(bot, run, profile);
        let Some(record) = store
            .get_setting(&key)
            .map_err(|_| BrowserError::Unavailable("grant_storage"))?
        else {
            return Ok(false);
        };
        let mut raw: StoredGrant = serde_json::from_value(record.value)
            .map_err(|_| BrowserError::Unavailable("grant_storage"))?;
        let decoded = decode(raw.clone())?;
        if decoded.bot_id != bot || decoded.run_id != run || decoded.profile_id != *profile {
            return Err(BrowserError::Unavailable("grant_storage"));
        }
        raw.revoked_at = Some(at.as_millis());
        let value =
            serde_json::to_value(raw).map_err(|_| BrowserError::Unavailable("grant_storage"))?;
        store
            .set_setting(SetSetting {
                key,
                value,
                updated_at_ms: record.updated_at_ms,
            })
            .map_err(|_| BrowserError::Unavailable("grant_storage"))?;
        Ok(true)
    }
}

impl SessionGrantRepository for StoreGrantRepository {
    fn load(
        &self,
        bot: BotId,
        run: RunId,
        profile: &ProfileId,
    ) -> BrowserResult<Option<SessionGrant>> {
        let store = self
            .store
            .lock()
            .map_err(|_| BrowserError::Unavailable("grant_storage"))?;
        let Some(record) = store
            .get_setting(&Self::key(bot, run, profile))
            .map_err(|_| BrowserError::Unavailable("grant_storage"))?
        else {
            return Ok(None);
        };
        let raw = serde_json::from_value(record.value)
            .map_err(|_| BrowserError::Unavailable("grant_storage"))?;
        let grant = decode(raw)?;
        if grant.bot_id != bot || grant.run_id != run || grant.profile_id != *profile {
            return Err(BrowserError::Unavailable("grant_storage"));
        }
        Ok(Some(grant))
    }
}
