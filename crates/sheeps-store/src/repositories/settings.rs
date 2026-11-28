use rusqlite::Connection;

use super::find_optional;
use crate::StoreError;
use crate::model::{SetSetting, SettingRecord};
use crate::validation::{json_text, parse_json, validate_text, validate_timestamp};
use crate::writer::Store;

fn map_setting(row: &rusqlite::Row<'_>) -> rusqlite::Result<SettingRecord> {
    Ok(SettingRecord {
        key: row.get(0)?,
        value: parse_json(&row.get::<_, String>(1)?, "setting")
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
        updated_at_ms: row.get(2)?,
    })
}

pub(crate) fn get_setting(
    connection: &Connection,
    key: &str,
) -> Result<Option<SettingRecord>, StoreError> {
    find_optional(
        connection,
        "SELECT key, value_json, updated_at_ms FROM settings WHERE key = ?1",
        &[&key],
        map_setting,
    )
}

impl Store {
    pub fn get_setting(&self, key: &str) -> Result<Option<SettingRecord>, StoreError> {
        get_setting(self.connection(), key)
    }

    pub fn set_setting(&mut self, setting: SetSetting) -> Result<SettingRecord, StoreError> {
        validate_text(&setting.key, "setting key", 256)?;
        validate_timestamp(setting.updated_at_ms, "updated_at_ms")?;
        let value = json_text(&setting.value)?;
        let transaction = self.transaction()?;
        if let Some(current) = get_setting(&transaction, &setting.key)? {
            if setting.updated_at_ms < current.updated_at_ms {
                return Err(StoreError::InvalidValue(
                    "setting goes back in time".to_owned(),
                ));
            }
        }
        transaction.execute(
            "INSERT INTO settings(key, value_json, updated_at_ms) VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json,
                 updated_at_ms = excluded.updated_at_ms",
            rusqlite::params![setting.key, value, setting.updated_at_ms],
        )?;
        let record =
            get_setting(&transaction, &setting.key)?.ok_or(StoreError::NotFound("setting"))?;
        transaction.commit()?;
        Ok(record)
    }
}
