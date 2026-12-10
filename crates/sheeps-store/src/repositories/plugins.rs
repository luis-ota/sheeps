//! Plugin registry persistence (`plugin_installs`).

use rusqlite::Connection;

use super::{find_optional, require_row};
use crate::StoreError;
use crate::model::{NewPluginInstall, PluginInstallRecord};
use crate::validation::{Sha256Hash, validate_text, validate_timestamp};
use crate::writer::Store;

fn map_plugin(row: &rusqlite::Row<'_>) -> rusqlite::Result<PluginInstallRecord> {
    let protocol_version = u32::try_from(row.get::<_, i64>(2)?)
        .map_err(|_| crate::error::corrupt_row(StoreError::Corrupt))?;
    let digest = Sha256Hash::parse(&row.get::<_, String>(3)?).map_err(crate::error::corrupt_row)?;
    let enabled = match row.get::<_, i64>(5)? {
        0 => false,
        1 => true,
        _ => return Err(crate::error::corrupt_row(StoreError::Corrupt)),
    };
    Ok(PluginInstallRecord {
        name: row.get(0)?,
        version: row.get(1)?,
        protocol_version,
        digest,
        executable_path: row.get(4)?,
        enabled,
        created_at_ms: row.get(6)?,
        updated_at_ms: row.get(7)?,
    })
}

fn get_plugin_row(
    connection: &Connection,
    name: &str,
    version: &str,
) -> Result<PluginInstallRecord, StoreError> {
    let found = find_optional(
        connection,
        "SELECT name, version, protocol_version, digest, executable_path, enabled,
             created_at_ms, updated_at_ms
         FROM plugin_installs
         WHERE name = ?1 AND version = ?2",
        &[&name, &version],
        map_plugin,
    )?;
    require_row(found, "plugin")
}

impl Store {
    /// Registers a plugin install. If `enabled` is true, any previously enabled
    /// version of the same plugin is disabled in the same transaction.
    pub fn install_plugin(
        &mut self,
        install: NewPluginInstall,
    ) -> Result<PluginInstallRecord, StoreError> {
        validate_text(&install.name, "plugin name", 200)?;
        validate_text(&install.version, "plugin version", 128)?;
        validate_text(&install.executable_path, "executable_path", 4096)?;
        validate_timestamp(install.created_at_ms, "created_at_ms")?;
        if install.protocol_version == 0 {
            return Err(StoreError::InvalidValue(
                "protocol_version must be positive".to_owned(),
            ));
        }

        let transaction = self.transaction()?;
        if install.enabled {
            transaction.execute(
                "UPDATE plugin_installs SET enabled = 0, updated_at_ms = ?2
                 WHERE name = ?1 AND enabled = 1",
                rusqlite::params![install.name, install.created_at_ms],
            )?;
        }
        transaction.execute(
            "INSERT INTO plugin_installs(
                 name, version, protocol_version, digest, executable_path, enabled,
                 created_at_ms, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
            rusqlite::params![
                install.name,
                install.version,
                i64::from(install.protocol_version),
                install.digest.as_str(),
                install.executable_path,
                i64::from(install.enabled),
                install.created_at_ms
            ],
        )?;
        let record = get_plugin_row(&transaction, &install.name, &install.version)?;
        transaction.commit()?;
        Ok(record)
    }

    /// Loads a specific plugin version.
    pub fn get_plugin(&self, name: &str, version: &str) -> Result<PluginInstallRecord, StoreError> {
        get_plugin_row(self.connection(), name, version)
    }

    /// Returns the currently enabled version of `name`, if any.
    pub fn get_enabled_plugin(
        &self,
        name: &str,
    ) -> Result<Option<PluginInstallRecord>, StoreError> {
        find_optional(
            self.connection(),
            "SELECT name, version, protocol_version, digest, executable_path, enabled,
                 created_at_ms, updated_at_ms
             FROM plugin_installs
             WHERE name = ?1 AND enabled = 1",
            &[&name],
            map_plugin,
        )
    }

    /// Lists plugin installs, optionally filtered by plugin name.
    pub fn list_plugins(
        &self,
        name_filter: Option<&str>,
    ) -> Result<Vec<PluginInstallRecord>, StoreError> {
        match name_filter {
            Some(name) => {
                let mut statement = self.connection().prepare(
                    "SELECT name, version, protocol_version, digest, executable_path, enabled,
                         created_at_ms, updated_at_ms
                     FROM plugin_installs
                     WHERE name = ?1
                     ORDER BY created_at_ms DESC, version DESC",
                )?;
                statement
                    .query_map([name], map_plugin)?
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(StoreError::from_sqlite)
            }
            None => {
                let mut statement = self.connection().prepare(
                    "SELECT name, version, protocol_version, digest, executable_path, enabled,
                         created_at_ms, updated_at_ms
                     FROM plugin_installs
                     ORDER BY name ASC, created_at_ms DESC, version DESC",
                )?;
                statement
                    .query_map([], map_plugin)?
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(StoreError::from_sqlite)
            }
        }
    }

    /// Enables or disables a plugin version. Enabling a version disables any
    /// other enabled version of the same plugin in the same transaction.
    pub fn set_plugin_enabled(
        &mut self,
        name: &str,
        version: &str,
        enabled: bool,
        updated_at_ms: i64,
    ) -> Result<PluginInstallRecord, StoreError> {
        validate_timestamp(updated_at_ms, "updated_at_ms")?;
        let transaction = self.transaction()?;
        let current = get_plugin_row(&transaction, name, version)?;
        if updated_at_ms < current.updated_at_ms {
            return Err(StoreError::InvalidValue(
                "update goes back in time".to_owned(),
            ));
        }
        if enabled {
            transaction.execute(
                "UPDATE plugin_installs SET enabled = 0, updated_at_ms = ?2
                 WHERE name = ?1 AND enabled = 1 AND version <> ?3",
                rusqlite::params![name, updated_at_ms, version],
            )?;
        }
        transaction.execute(
            "UPDATE plugin_installs SET enabled = ?3, updated_at_ms = ?4
             WHERE name = ?1 AND version = ?2",
            rusqlite::params![name, version, i64::from(enabled), updated_at_ms],
        )?;
        let record = get_plugin_row(&transaction, name, version)?;
        transaction.commit()?;
        Ok(record)
    }

    /// Checks whether the persisted digest for `(name, version)` matches `actual_digest`.
    pub fn verify_plugin_digest(
        &self,
        name: &str,
        version: &str,
        actual_digest: &Sha256Hash,
    ) -> Result<bool, StoreError> {
        let record = self.get_plugin(name, version)?;
        Ok(&record.digest == actual_digest)
    }
}
