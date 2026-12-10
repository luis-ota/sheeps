//! Durable browser state repository: `browser_profile_auth`, `browser_grants`,
//! and append-only `browser_audit_log`.

use rusqlite::Connection;
use sheeps_core::ids::RunId;
use ulid::Ulid;

use super::{
    find_optional, page_limit, parse_bot_id, parse_run_id, parse_ulid, require_row,
    validate_optional_text,
};
use crate::StoreError;
use crate::browser_model::{
    BrowserApprovalClass, BrowserAuditDecision, BrowserAuditEntryRecord, BrowserDataClass,
    BrowserGrantRecord, BrowserProfileAuthRecord, NewBrowserAuditEntry, NewBrowserGrant,
};
use crate::validation::{Sha256Hash, json_text, parse_json, validate_text, validate_timestamp};
use crate::writer::Store;

fn map_profile_auth(row: &rusqlite::Row<'_>) -> rusqlite::Result<BrowserProfileAuthRecord> {
    let authenticated = match row.get::<_, i64>(2)? {
        0 => false,
        1 => true,
        _ => return Err(crate::error::corrupt_row(StoreError::Corrupt)),
    };
    let data_class = BrowserDataClass::from_word(&row.get::<_, String>(3)?)
        .ok_or_else(|| crate::error::corrupt_row(StoreError::Corrupt))?;
    Ok(BrowserProfileAuthRecord {
        profile_id: row.get(0)?,
        workspace_id: row.get(1)?,
        authenticated,
        data_class,
        auth_origin: row.get(4)?,
        marked_by: row.get(5)?,
        marked_at_ms: row.get(6)?,
        expires_at_ms: row.get(7)?,
        updated_at_ms: row.get(8)?,
    })
}

fn map_browser_grant(row: &rusqlite::Row<'_>) -> rusqlite::Result<BrowserGrantRecord> {
    let grant_id = parse_ulid(&row.get::<_, String>(0)?).map_err(crate::error::corrupt_row)?;
    let bot_id = parse_bot_id(&row.get::<_, String>(2)?).map_err(crate::error::corrupt_row)?;
    let run_id = row
        .get::<_, Option<String>>(3)?
        .map(|raw| parse_run_id(&raw))
        .transpose()
        .map_err(crate::error::corrupt_row)?;
    let tools: Vec<String> = parse_json(&row.get::<_, String>(4)?, "browser tools")
        .map_err(crate::error::corrupt_row)?;
    let max_class = BrowserApprovalClass::from_word(&row.get::<_, String>(5)?)
        .ok_or_else(|| crate::error::corrupt_row(StoreError::Corrupt))?;
    let origins: Vec<String> = parse_json(&row.get::<_, String>(6)?, "browser origins")
        .map_err(crate::error::corrupt_row)?;
    let profiles: Vec<String> = parse_json(&row.get::<_, String>(7)?, "browser profiles")
        .map_err(crate::error::corrupt_row)?;
    let provider_clearance = BrowserDataClass::from_word(&row.get::<_, String>(8)?)
        .ok_or_else(|| crate::error::corrupt_row(StoreError::Corrupt))?;
    let allow_new_origins = row.get::<_, i64>(9)? != 0;
    let upload_clearance = BrowserDataClass::from_word(&row.get::<_, String>(10)?)
        .ok_or_else(|| crate::error::corrupt_row(StoreError::Corrupt))?;
    let upload_destinations = parse_json(&row.get::<_, String>(11)?, "upload destinations")
        .map_err(crate::error::corrupt_row)?;
    let allow_authenticated_sessions = row.get::<_, i64>(12)? != 0;
    let version = u64::try_from(row.get::<_, i64>(13)?)
        .map_err(|_| crate::error::corrupt_row(StoreError::Corrupt))?;

    Ok(BrowserGrantRecord {
        grant_id,
        workspace_id: row.get(1)?,
        bot_id,
        run_id,
        tools,
        max_class,
        origins,
        profiles,
        provider_clearance,
        allow_new_origins,
        upload_clearance,
        upload_destinations,
        allow_authenticated_sessions,
        version,
        issued_by: row.get(14)?,
        issued_at_ms: row.get(15)?,
        expires_at_ms: row.get(16)?,
        revoked_at_ms: row.get(17)?,
    })
}

fn map_audit_entry(row: &rusqlite::Row<'_>) -> rusqlite::Result<BrowserAuditEntryRecord> {
    let approval_class = BrowserApprovalClass::from_word(&row.get::<_, String>(4)?)
        .ok_or_else(|| crate::error::corrupt_row(StoreError::Corrupt))?;
    let decision = BrowserAuditDecision::from_word(&row.get::<_, String>(5)?)
        .ok_or_else(|| crate::error::corrupt_row(StoreError::Corrupt))?;
    let bot_id = parse_bot_id(&row.get::<_, String>(6)?).map_err(crate::error::corrupt_row)?;
    let run_id = parse_run_id(&row.get::<_, String>(7)?).map_err(crate::error::corrupt_row)?;
    let origin_digest = row
        .get::<_, Option<String>>(11)?
        .map(|raw| Sha256Hash::parse(&raw))
        .transpose()
        .map_err(crate::error::corrupt_row)?;
    let page_digest = row
        .get::<_, Option<String>>(12)?
        .map(|raw| Sha256Hash::parse(&raw))
        .transpose()
        .map_err(crate::error::corrupt_row)?;
    let op_hash = row
        .get::<_, Option<String>>(13)?
        .map(|raw| Sha256Hash::parse(&raw))
        .transpose()
        .map_err(crate::error::corrupt_row)?;
    let bytes_out = u64::try_from(row.get::<_, i64>(16)?)
        .map_err(|_| crate::error::corrupt_row(StoreError::Corrupt))?;

    Ok(BrowserAuditEntryRecord {
        seq: row.get(0)?,
        call_id: row.get(1)?,
        occurred_at_ms: row.get(2)?,
        tool: row.get(3)?,
        approval_class,
        decision,
        bot_id,
        run_id,
        workspace_id: row.get(8)?,
        profile_id: row.get(9)?,
        tab_handle: row.get(10)?,
        origin_digest,
        page_digest,
        op_hash,
        action: row.get(14)?,
        error_code: row.get(15)?,
        bytes_out,
    })
}

fn get_profile_auth_row(
    connection: &Connection,
    profile_id: &str,
) -> Result<BrowserProfileAuthRecord, StoreError> {
    let found = find_optional(
        connection,
        "SELECT profile_id, workspace_id, authenticated, data_class, auth_origin,
             marked_by, marked_at_ms, expires_at_ms, updated_at_ms
         FROM browser_profile_auth WHERE profile_id = ?1",
        &[&profile_id],
        map_profile_auth,
    )?;
    require_row(found, "browser_profile_auth")
}

fn get_browser_grant_row(
    connection: &Connection,
    grant_id: Ulid,
) -> Result<BrowserGrantRecord, StoreError> {
    let found = find_optional(
        connection,
        "SELECT grant_id, workspace_id, bot_id, run_id, tools_json, max_class, origins_json,
             profiles_json, provider_clearance, allow_new_origins, upload_clearance,
             upload_destinations_json, allow_authenticated_sessions, version, issued_by,
             issued_at_ms, expires_at_ms, revoked_at_ms
         FROM browser_grants WHERE grant_id = ?1",
        &[&grant_id.to_string()],
        map_browser_grant,
    )?;
    require_row(found, "browser_grant")
}

impl Store {
    /// Creates or updates durable authentication metadata for a browser profile.
    pub fn upsert_browser_profile_auth(
        &mut self,
        record: BrowserProfileAuthRecord,
    ) -> Result<BrowserProfileAuthRecord, StoreError> {
        validate_text(&record.profile_id, "profile_id", 128)?;
        validate_text(&record.workspace_id, "workspace_id", 128)?;
        validate_optional_text(record.auth_origin.as_deref(), "auth_origin", 1024)?;
        validate_optional_text(record.marked_by.as_deref(), "marked_by", 200)?;
        validate_timestamp(record.updated_at_ms, "updated_at_ms")?;

        let tx = self.transaction()?;
        tx.execute(
            "INSERT INTO browser_profile_auth(
                 profile_id, workspace_id, authenticated, data_class, auth_origin,
                 marked_by, marked_at_ms, expires_at_ms, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(profile_id) DO UPDATE SET
                 workspace_id = excluded.workspace_id,
                 authenticated = excluded.authenticated,
                 data_class = excluded.data_class,
                 auth_origin = excluded.auth_origin,
                 marked_by = excluded.marked_by,
                 marked_at_ms = excluded.marked_at_ms,
                 expires_at_ms = excluded.expires_at_ms,
                 updated_at_ms = excluded.updated_at_ms",
            rusqlite::params![
                record.profile_id,
                record.workspace_id,
                i64::from(record.authenticated),
                record.data_class.word(),
                record.auth_origin,
                record.marked_by,
                record.marked_at_ms,
                record.expires_at_ms,
                record.updated_at_ms
            ],
        )?;
        let out = get_profile_auth_row(&tx, &record.profile_id)?;
        tx.commit()?;
        Ok(out)
    }

    /// Loads durable authentication metadata for a browser profile.
    pub fn get_browser_profile_auth(
        &self,
        profile_id: &str,
    ) -> Result<BrowserProfileAuthRecord, StoreError> {
        get_profile_auth_row(self.connection(), profile_id)
    }

    /// Lists browser profile auth records for a workspace.
    pub fn list_browser_profile_auth(
        &self,
        workspace_id: &str,
    ) -> Result<Vec<BrowserProfileAuthRecord>, StoreError> {
        let mut stmt = self.connection().prepare(
            "SELECT profile_id, workspace_id, authenticated, data_class, auth_origin,
                 marked_by, marked_at_ms, expires_at_ms, updated_at_ms
             FROM browser_profile_auth WHERE workspace_id = ?1 ORDER BY profile_id ASC",
        )?;
        stmt.query_map([workspace_id], map_profile_auth)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(StoreError::from_sqlite)
    }

    /// Persists a typed browser capability grant.
    pub fn create_browser_grant(
        &mut self,
        grant: NewBrowserGrant,
    ) -> Result<BrowserGrantRecord, StoreError> {
        validate_text(&grant.workspace_id, "workspace_id", 128)?;
        validate_text(&grant.issued_by, "issued_by", 200)?;
        validate_timestamp(grant.issued_at_ms, "issued_at_ms")?;
        if grant.version == 0 {
            return Err(StoreError::InvalidValue(
                "browser grant version must be positive".to_owned(),
            ));
        }
        let tools_json = serde_json::to_string(&grant.tools)
            .map_err(|e| StoreError::InvalidValue(e.to_string()))?;
        let origins_json = serde_json::to_string(&grant.origins)
            .map_err(|e| StoreError::InvalidValue(e.to_string()))?;
        let profiles_json = serde_json::to_string(&grant.profiles)
            .map_err(|e| StoreError::InvalidValue(e.to_string()))?;
        let upload_dest_json = json_text(&grant.upload_destinations)?;
        let version_i64 = i64::try_from(grant.version)
            .map_err(|_| StoreError::InvalidValue("version out of range".to_owned()))?;

        let tx = self.transaction()?;
        tx.execute(
            "INSERT INTO browser_grants(
                 grant_id, workspace_id, bot_id, run_id, tools_json, max_class, origins_json,
                 profiles_json, provider_clearance, allow_new_origins, upload_clearance,
                 upload_destinations_json, allow_authenticated_sessions, version, issued_by,
                 issued_at_ms, expires_at_ms, revoked_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, NULL)",
            rusqlite::params![
                grant.grant_id.to_string(),
                grant.workspace_id,
                grant.bot_id.to_string(),
                grant.run_id.map(|id| id.to_string()),
                tools_json,
                grant.max_class.word(),
                origins_json,
                profiles_json,
                grant.provider_clearance.word(),
                i64::from(grant.allow_new_origins),
                grant.upload_clearance.word(),
                upload_dest_json,
                i64::from(grant.allow_authenticated_sessions),
                version_i64,
                grant.issued_by,
                grant.issued_at_ms,
                grant.expires_at_ms
            ],
        )?;
        let out = get_browser_grant_row(&tx, grant.grant_id)?;
        tx.commit()?;
        Ok(out)
    }

    /// Loads a typed browser grant by id.
    pub fn get_browser_grant(&self, grant_id: Ulid) -> Result<BrowserGrantRecord, StoreError> {
        get_browser_grant_row(self.connection(), grant_id)
    }

    /// Lists non-revoked, non-expired browser grants for `(workspace_id, bot_id)`.
    pub fn list_active_browser_grants(
        &self,
        workspace_id: &str,
        bot_id: sheeps_core::ids::BotId,
        now_ms: i64,
    ) -> Result<Vec<BrowserGrantRecord>, StoreError> {
        validate_timestamp(now_ms, "now_ms")?;
        let mut stmt = self.connection().prepare(
            "SELECT grant_id, workspace_id, bot_id, run_id, tools_json, max_class, origins_json,
                 profiles_json, provider_clearance, allow_new_origins, upload_clearance,
                 upload_destinations_json, allow_authenticated_sessions, version, issued_by,
                 issued_at_ms, expires_at_ms, revoked_at_ms
             FROM browser_grants
             WHERE workspace_id = ?1 AND bot_id = ?2
               AND revoked_at_ms IS NULL
               AND (expires_at_ms IS NULL OR expires_at_ms > ?3)
             ORDER BY issued_at_ms DESC, grant_id DESC",
        )?;
        stmt.query_map(
            rusqlite::params![workspace_id, bot_id.to_string(), now_ms],
            map_browser_grant,
        )?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(StoreError::from_sqlite)
    }

    /// Revokes a browser grant.
    pub fn revoke_browser_grant(
        &mut self,
        grant_id: Ulid,
        revoked_at_ms: i64,
    ) -> Result<BrowserGrantRecord, StoreError> {
        validate_timestamp(revoked_at_ms, "revoked_at_ms")?;
        let tx = self.transaction()?;
        let changed = tx.execute(
            "UPDATE browser_grants SET revoked_at_ms = ?2 WHERE grant_id = ?1 AND revoked_at_ms IS NULL",
            rusqlite::params![grant_id.to_string(), revoked_at_ms],
        )?;
        if changed == 0 {
            let existing = get_browser_grant_row(&tx, grant_id)?;
            tx.commit()?;
            return Ok(existing);
        }
        let out = get_browser_grant_row(&tx, grant_id)?;
        tx.commit()?;
        Ok(out)
    }

    /// Appends one entry to the durable, append-only `browser_audit_log`.
    pub fn append_browser_audit(
        &mut self,
        entry: NewBrowserAuditEntry,
    ) -> Result<BrowserAuditEntryRecord, StoreError> {
        validate_text(&entry.call_id, "call_id", 128)?;
        validate_text(&entry.tool, "tool", 128)?;
        validate_text(&entry.workspace_id, "workspace_id", 128)?;
        validate_optional_text(entry.profile_id.as_deref(), "profile_id", 128)?;
        validate_optional_text(entry.tab_handle.as_deref(), "tab_handle", 128)?;
        validate_optional_text(entry.action.as_deref(), "action", 256)?;
        validate_optional_text(entry.error_code.as_deref(), "error_code", 128)?;
        validate_timestamp(entry.occurred_at_ms, "occurred_at_ms")?;
        let bytes_out = i64::try_from(entry.bytes_out)
            .map_err(|_| StoreError::InvalidValue("bytes_out out of range".to_owned()))?;

        let tx = self.transaction()?;
        tx.execute(
            "INSERT INTO browser_audit_log(
                 call_id, occurred_at_ms, tool, approval_class, decision, bot_id, run_id,
                 workspace_id, profile_id, tab_handle, origin_digest, page_digest, op_hash,
                 action, error_code, bytes_out
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
            rusqlite::params![
                entry.call_id,
                entry.occurred_at_ms,
                entry.tool,
                entry.approval_class.word(),
                entry.decision.word(),
                entry.bot_id.to_string(),
                entry.run_id.to_string(),
                entry.workspace_id,
                entry.profile_id,
                entry.tab_handle,
                entry.origin_digest.as_ref().map(Sha256Hash::as_str),
                entry.page_digest.as_ref().map(Sha256Hash::as_str),
                entry.op_hash.as_ref().map(Sha256Hash::as_str),
                entry.action,
                entry.error_code,
                bytes_out
            ],
        )?;
        let seq = tx.last_insert_rowid();
        let out = tx
            .query_row(
                "SELECT seq, call_id, occurred_at_ms, tool, approval_class, decision, bot_id, run_id,
                     workspace_id, profile_id, tab_handle, origin_digest, page_digest, op_hash,
                     action, error_code, bytes_out
                 FROM browser_audit_log WHERE seq = ?1",
                [seq],
                map_audit_entry,
            )
            .map_err(StoreError::from_sqlite)?;
        tx.commit()?;
        Ok(out)
    }

    /// Lists browser audit entries for a run in sequence order.
    pub fn list_browser_audit_for_run(
        &self,
        run_id: RunId,
        limit: u32,
    ) -> Result<Vec<BrowserAuditEntryRecord>, StoreError> {
        let limit = page_limit(limit)?;
        let mut stmt = self.connection().prepare(
            "SELECT seq, call_id, occurred_at_ms, tool, approval_class, decision, bot_id, run_id,
                 workspace_id, profile_id, tab_handle, origin_digest, page_digest, op_hash,
                 action, error_code, bytes_out
             FROM browser_audit_log WHERE run_id = ?1 ORDER BY seq ASC LIMIT ?2",
        )?;
        stmt.query_map(
            rusqlite::params![run_id.to_string(), limit],
            map_audit_entry,
        )?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(StoreError::from_sqlite)
    }

    /// Returns durable `Pending` intents that have no terminal event with the same `call_id`.
    pub fn pending_browser_audit_intents(
        &self,
    ) -> Result<Vec<BrowserAuditEntryRecord>, StoreError> {
        let mut stmt = self.connection().prepare(
            "SELECT seq, call_id, occurred_at_ms, tool, approval_class, decision, bot_id, run_id,
                 workspace_id, profile_id, tab_handle, origin_digest, page_digest, op_hash,
                 action, error_code, bytes_out
             FROM browser_audit_log AS p
             WHERE p.decision = 'pending'
               AND NOT EXISTS (
                   SELECT 1 FROM browser_audit_log AS t
                   WHERE t.call_id = p.call_id AND t.decision <> 'pending'
               )
             ORDER BY p.seq ASC",
        )?;
        stmt.query_map([], map_audit_entry)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(StoreError::from_sqlite)
    }
}
