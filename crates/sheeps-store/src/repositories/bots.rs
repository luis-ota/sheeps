use rusqlite::{Connection, OptionalExtension};
use sheeps_core::ids::BotId;

use super::{find_optional, page_limit, parse_bot_id, require_row, validate_optional_text};
use crate::StoreError;
use crate::model::{BotRecord, BotVersionRecord, NewBot, NewBotVersion};
use crate::validation::{json_text, validate_text, validate_timestamp};

fn map_bot(row: &rusqlite::Row<'_>) -> rusqlite::Result<BotRecord> {
    Ok(BotRecord {
        bot_id: parse_bot_id(&row.get::<_, String>(0)?)
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
        name: row.get(1)?,
        role: row.get(2)?,
        provider: row.get(3)?,
        workspace: row.get(4)?,
        policy_version: row.get(5)?,
        archived_at_ms: row.get(6)?,
        created_at_ms: row.get(7)?,
        updated_at_ms: row.get(8)?,
    })
}

fn map_version(row: &rusqlite::Row<'_>) -> rusqlite::Result<BotVersionRecord> {
    Ok(BotVersionRecord {
        bot_id: parse_bot_id(&row.get::<_, String>(0)?)
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
        version: row.get(1)?,
        spec: crate::validation::parse_json(&row.get::<_, String>(2)?, "spec")
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
        spec_hash: crate::validation::Sha256Hash::parse(&row.get::<_, String>(3)?)
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
        policy_snapshot: crate::validation::parse_json(
            &row.get::<_, String>(4)?,
            "policy_snapshot",
        )
        .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
        policy_hash: crate::validation::Sha256Hash::parse(&row.get::<_, String>(5)?)
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
        created_at_ms: row.get(6)?,
    })
}

pub(crate) fn insert_bot(connection: &Connection, bot: &NewBot) -> Result<BotRecord, StoreError> {
    validate_timestamp(bot.created_at_ms, "created_at_ms")?;
    validate_text(&bot.name, "name", 200)?;
    validate_optional_text(bot.role.as_deref(), "role", 200)?;
    validate_optional_text(bot.provider.as_deref(), "provider", 200)?;
    validate_optional_text(bot.workspace.as_deref(), "workspace", 1024)?;
    validate_optional_text(bot.policy_version.as_deref(), "policy_version", 128)?;
    connection.execute(
        "INSERT INTO bots(bot_id, name, role, provider, workspace, policy_version,
             archived_at_ms, created_at_ms, updated_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, ?7, ?7)",
        rusqlite::params![
            bot.bot_id.to_string(),
            bot.name,
            bot.role,
            bot.provider,
            bot.workspace,
            bot.policy_version,
            bot.created_at_ms
        ],
    )?;
    get_bot(connection, bot.bot_id)
}

pub(crate) fn insert_bot_version(
    connection: &Connection,
    version: &NewBotVersion,
) -> Result<BotVersionRecord, StoreError> {
    validate_timestamp(version.created_at_ms, "created_at_ms")?;
    if version.version == 0 {
        return Err(StoreError::InvalidValue("version must be > 0".to_owned()));
    }
    connection.execute(
        "INSERT INTO bot_versions(bot_id, version, spec_json, spec_hash,
             policy_snapshot_json, policy_hash, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        rusqlite::params![
            version.bot_id.to_string(),
            version.version,
            json_text(&version.spec)?,
            version.spec_hash.as_str(),
            json_text(&version.policy_snapshot)?,
            version.policy_hash.as_str(),
            version.created_at_ms
        ],
    )?;
    get_bot_version(connection, version.bot_id, version.version)
}

pub(crate) fn get_bot(connection: &Connection, bot_id: BotId) -> Result<BotRecord, StoreError> {
    let bot = find_optional(
        connection,
        "SELECT bot_id, name, role, provider, workspace, policy_version,
             archived_at_ms, created_at_ms, updated_at_ms
         FROM bots WHERE bot_id = ?1",
        &[&bot_id.to_string()],
        map_bot,
    )?;
    require_row(bot, "bot")
}

pub(crate) fn get_bot_version(
    connection: &Connection,
    bot_id: BotId,
    version: u32,
) -> Result<BotVersionRecord, StoreError> {
    let record = find_optional(
        connection,
        "SELECT bot_id, version, spec_json, spec_hash, policy_snapshot_json,
             policy_hash, created_at_ms
         FROM bot_versions WHERE bot_id = ?1 AND version = ?2",
        &[&bot_id.to_string(), &version],
        map_version,
    )?;
    require_row(record, "bot_version")
}

pub(crate) fn list_bots(
    connection: &Connection,
    limit: u32,
    offset: u32,
) -> Result<Vec<BotRecord>, StoreError> {
    let limit = page_limit(limit)?;
    let mut statement = connection.prepare(
        "SELECT bot_id, name, role, provider, workspace, policy_version,
             archived_at_ms, created_at_ms, updated_at_ms
         FROM bots ORDER BY created_at_ms DESC, bot_id DESC LIMIT ?1 OFFSET ?2",
    )?;
    statement
        .query_map([limit, i64::from(offset)], map_bot)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(StoreError::from_sqlite)
}

pub(crate) fn find_bot_by_name(
    connection: &Connection,
    name: &str,
) -> Result<Option<BotRecord>, StoreError> {
    find_optional(
        connection,
        "SELECT bot_id, name, role, provider, workspace, policy_version,
             archived_at_ms, created_at_ms, updated_at_ms
         FROM bots WHERE name = ?1",
        &[&name],
        map_bot,
    )
}

pub(crate) fn list_all_bots(
    connection: &Connection,
    include_archived: bool,
) -> Result<Vec<BotRecord>, StoreError> {
    let mut statement = connection.prepare(
        "SELECT bot_id, name, role, provider, workspace, policy_version,
             archived_at_ms, created_at_ms, updated_at_ms
         FROM bots WHERE ?1 OR archived_at_ms IS NULL
         ORDER BY created_at_ms ASC, bot_id ASC",
    )?;
    statement
        .query_map([include_archived], map_bot)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(StoreError::from_sqlite)
}

/// Archives a bot. Archiving is a one-way flag that deletes nothing, and it is
/// idempotent: an already archived bot keeps its first archive time.
pub(crate) fn archive_bot(
    connection: &Connection,
    bot_id: BotId,
    now_ms: i64,
) -> Result<BotRecord, StoreError> {
    validate_timestamp(now_ms, "now_ms")?;
    connection.execute(
        "UPDATE bots SET archived_at_ms = ?2, updated_at_ms = ?2
         WHERE bot_id = ?1 AND archived_at_ms IS NULL",
        rusqlite::params![bot_id.to_string(), now_ms],
    )?;
    get_bot(connection, bot_id)
}

impl crate::writer::Store {
    pub fn create_bot(&mut self, bot: NewBot) -> Result<BotRecord, StoreError> {
        let transaction = self.transaction()?;
        let record = insert_bot(&transaction, &bot)?;
        transaction.commit()?;
        Ok(record)
    }

    pub fn get_bot(&self, bot_id: BotId) -> Result<BotRecord, StoreError> {
        get_bot(self.connection(), bot_id)
    }

    /// Identity of the active (not archived) bot with this name, if any.
    /// Never creates a bot: an unknown or archived name yields `None`.
    ///
    /// The match is exact and case-sensitive, the same rule as the `UNIQUE`
    /// constraint on `bots.name`, which stores names as given. The onboarding
    /// normalizer (`normalize_display_name`) is deliberately not applied: it
    /// would match names that the store never stored in that form.
    pub fn active_bot_id_by_name(&self, name: &str) -> Result<Option<BotId>, StoreError> {
        validate_text(name, "name", 200)?;
        let raw = self
            .connection()
            .query_row(
                "SELECT bot_id FROM bots WHERE name = ?1 AND archived_at_ms IS NULL",
                [name],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(StoreError::from_sqlite)?;
        raw.map(|raw| parse_bot_id(&raw)).transpose()
    }

    /// The bot registered under this exact name, active or archived. Names are
    /// unique across both states, so this is the one place a name is checked.
    pub fn bot_by_name(&self, name: &str) -> Result<Option<BotRecord>, StoreError> {
        validate_text(name, "name", 200)?;
        find_bot_by_name(self.connection(), name)
    }

    pub fn list_bots(&self, limit: u32, offset: u32) -> Result<Vec<BotRecord>, StoreError> {
        list_bots(self.connection(), limit, offset)
    }

    /// Every bot, oldest first. Archived bots only when `include_archived`.
    pub fn list_all_bots(&self, include_archived: bool) -> Result<Vec<BotRecord>, StoreError> {
        list_all_bots(self.connection(), include_archived)
    }

    pub fn archive_bot(&mut self, bot_id: BotId, now_ms: i64) -> Result<BotRecord, StoreError> {
        let transaction = self.transaction()?;
        let bot = archive_bot(&transaction, bot_id, now_ms)?;
        transaction.commit()?;
        Ok(bot)
    }

    pub fn create_bot_version(
        &mut self,
        version: NewBotVersion,
    ) -> Result<BotVersionRecord, StoreError> {
        let transaction = self.transaction()?;
        let record = insert_bot_version(&transaction, &version)?;
        transaction.commit()?;
        Ok(record)
    }

    pub fn get_bot_version(
        &self,
        bot_id: BotId,
        version: u32,
    ) -> Result<BotVersionRecord, StoreError> {
        get_bot_version(self.connection(), bot_id, version)
    }
}
