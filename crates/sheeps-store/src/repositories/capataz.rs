//! Capataz F0–F3 repository CRUD: workspaces, pastures, teams, channels,
//! steward bindings, sheep shares, intent tickets, and frozen plans.

use rusqlite::Connection;

use super::{find_optional, page_limit, require_row, validate_optional_text};
use crate::StoreError;
use crate::capataz_model::{
    CapatazApprovalClass, CapatazChannelKind, CapatazPhase, ChannelRecord, FrozenPlanRecord,
    FrozenPlanState, IntentTicketRecord, IntentTicketState, PastureRecord, SheepShareRecord,
    SheepShareState, StewardBindingKind, StewardBindingRecord, TeamRecord, WorkspaceRecord,
};
use crate::validation::{Sha256Hash, json_text, parse_json, validate_text, validate_timestamp};
use crate::writer::Store;

fn map_workspace(row: &rusqlite::Row<'_>) -> rusqlite::Result<WorkspaceRecord> {
    let phase = CapatazPhase::from_word(&row.get::<_, String>(3)?)
        .ok_or_else(|| crate::error::corrupt_row(StoreError::Corrupt))?;
    let metadata = parse_json(&row.get::<_, String>(4)?, "workspace metadata")
        .map_err(crate::error::corrupt_row)?;
    Ok(WorkspaceRecord {
        id: row.get(0)?,
        name: row.get(1)?,
        root_path: row.get(2)?,
        phase,
        metadata,
        created_at_ms: row.get(5)?,
        updated_at_ms: row.get(6)?,
        archived_at_ms: row.get(7)?,
    })
}

fn map_pasture(row: &rusqlite::Row<'_>) -> rusqlite::Result<PastureRecord> {
    let metadata = parse_json(&row.get::<_, String>(4)?, "pasture metadata")
        .map_err(crate::error::corrupt_row)?;
    Ok(PastureRecord {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        name: row.get(2)?,
        description: row.get(3)?,
        metadata,
        created_at_ms: row.get(5)?,
        updated_at_ms: row.get(6)?,
    })
}

fn map_team(row: &rusqlite::Row<'_>) -> rusqlite::Result<TeamRecord> {
    let metadata = parse_json(&row.get::<_, String>(5)?, "team metadata")
        .map_err(crate::error::corrupt_row)?;
    Ok(TeamRecord {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        pasture_id: row.get(2)?,
        name: row.get(3)?,
        lead_sheep_id: row.get(4)?,
        metadata,
        created_at_ms: row.get(6)?,
        updated_at_ms: row.get(7)?,
    })
}

fn map_channel(row: &rusqlite::Row<'_>) -> rusqlite::Result<ChannelRecord> {
    let kind = CapatazChannelKind::from_word(&row.get::<_, String>(4)?)
        .ok_or_else(|| crate::error::corrupt_row(StoreError::Corrupt))?;
    let metadata = parse_json(&row.get::<_, String>(5)?, "channel metadata")
        .map_err(crate::error::corrupt_row)?;
    Ok(ChannelRecord {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        team_id: row.get(2)?,
        name: row.get(3)?,
        kind,
        metadata,
        created_at_ms: row.get(6)?,
        updated_at_ms: row.get(7)?,
    })
}

fn map_steward_binding(row: &rusqlite::Row<'_>) -> rusqlite::Result<StewardBindingRecord> {
    let kind = StewardBindingKind::from_word(&row.get::<_, String>(3)?)
        .ok_or_else(|| crate::error::corrupt_row(StoreError::Corrupt))?;
    let capabilities = parse_json(&row.get::<_, String>(5)?, "steward capabilities")
        .map_err(crate::error::corrupt_row)?;
    let active = match row.get::<_, i64>(6)? {
        0 => false,
        1 => true,
        _ => return Err(crate::error::corrupt_row(StoreError::Corrupt)),
    };
    Ok(StewardBindingRecord {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        steward_id: row.get(2)?,
        kind,
        target_id: row.get(4)?,
        capabilities,
        active,
        created_at_ms: row.get(7)?,
        updated_at_ms: row.get(8)?,
        revoked_at_ms: row.get(9)?,
    })
}

fn map_sheep_share(row: &rusqlite::Row<'_>) -> rusqlite::Result<SheepShareRecord> {
    let scope = parse_json(&row.get::<_, String>(5)?, "sheep share scope")
        .map_err(crate::error::corrupt_row)?;
    let approval_class = CapatazApprovalClass::from_word(&row.get::<_, String>(6)?)
        .ok_or_else(|| crate::error::corrupt_row(StoreError::Corrupt))?;
    let state = SheepShareState::from_word(&row.get::<_, String>(7)?)
        .ok_or_else(|| crate::error::corrupt_row(StoreError::Corrupt))?;
    Ok(SheepShareRecord {
        id: row.get(0)?,
        source_workspace_id: row.get(1)?,
        target_workspace_id: row.get(2)?,
        sheep_id: row.get(3)?,
        granted_by: row.get(4)?,
        scope,
        approval_class,
        state,
        created_at_ms: row.get(8)?,
        expires_at_ms: row.get(9)?,
        revoked_at_ms: row.get(10)?,
    })
}

fn map_intent_ticket(row: &rusqlite::Row<'_>) -> rusqlite::Result<IntentTicketRecord> {
    let confirmation_class = CapatazApprovalClass::from_word(&row.get::<_, String>(4)?)
        .ok_or_else(|| crate::error::corrupt_row(StoreError::Corrupt))?;
    let state = IntentTicketState::from_word(&row.get::<_, String>(5)?)
        .ok_or_else(|| crate::error::corrupt_row(StoreError::Corrupt))?;
    let payload = parse_json(&row.get::<_, String>(6)?, "ticket payload")
        .map_err(crate::error::corrupt_row)?;
    Ok(IntentTicketRecord {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        requester: row.get(2)?,
        intent: row.get(3)?,
        confirmation_class,
        state,
        payload,
        created_at_ms: row.get(7)?,
        updated_at_ms: row.get(8)?,
        expires_at_ms: row.get(9)?,
    })
}

fn map_frozen_plan(row: &rusqlite::Row<'_>) -> rusqlite::Result<FrozenPlanRecord> {
    let plan_hash =
        Sha256Hash::parse(&row.get::<_, String>(3)?).map_err(crate::error::corrupt_row)?;
    let steps =
        parse_json(&row.get::<_, String>(4)?, "plan steps").map_err(crate::error::corrupt_row)?;
    let confirmation_class = CapatazApprovalClass::from_word(&row.get::<_, String>(5)?)
        .ok_or_else(|| crate::error::corrupt_row(StoreError::Corrupt))?;
    let state = FrozenPlanState::from_word(&row.get::<_, String>(6)?)
        .ok_or_else(|| crate::error::corrupt_row(StoreError::Corrupt))?;
    Ok(FrozenPlanRecord {
        id: row.get(0)?,
        ticket_id: row.get(1)?,
        workspace_id: row.get(2)?,
        plan_hash,
        steps,
        confirmation_class,
        state,
        approved_by: row.get(7)?,
        approved_at_ms: row.get(8)?,
        created_at_ms: row.get(9)?,
        updated_at_ms: row.get(10)?,
    })
}

fn get_workspace_row(connection: &Connection, id: &str) -> Result<WorkspaceRecord, StoreError> {
    let found = find_optional(
        connection,
        "SELECT id, name, root_path, phase, metadata_json, created_at_ms, updated_at_ms, archived_at_ms
         FROM workspaces WHERE id = ?1",
        &[&id],
        map_workspace,
    )?;
    require_row(found, "workspace")
}

fn get_pasture_row(connection: &Connection, id: &str) -> Result<PastureRecord, StoreError> {
    let found = find_optional(
        connection,
        "SELECT id, workspace_id, name, description, metadata_json, created_at_ms, updated_at_ms
         FROM pastures WHERE id = ?1",
        &[&id],
        map_pasture,
    )?;
    require_row(found, "pasture")
}

fn get_team_row(connection: &Connection, id: &str) -> Result<TeamRecord, StoreError> {
    let found = find_optional(
        connection,
        "SELECT id, workspace_id, pasture_id, name, lead_sheep_id, metadata_json, created_at_ms, updated_at_ms
         FROM teams WHERE id = ?1",
        &[&id],
        map_team,
    )?;
    require_row(found, "team")
}

fn get_channel_row(connection: &Connection, id: &str) -> Result<ChannelRecord, StoreError> {
    let found = find_optional(
        connection,
        "SELECT id, workspace_id, team_id, name, kind, metadata_json, created_at_ms, updated_at_ms
         FROM channels WHERE id = ?1",
        &[&id],
        map_channel,
    )?;
    require_row(found, "channel")
}

fn get_steward_binding_row(
    connection: &Connection,
    id: &str,
) -> Result<StewardBindingRecord, StoreError> {
    let found = find_optional(
        connection,
        "SELECT id, workspace_id, steward_id, kind, target_id, capabilities_json, active,
             created_at_ms, updated_at_ms, revoked_at_ms
         FROM steward_bindings WHERE id = ?1",
        &[&id],
        map_steward_binding,
    )?;
    require_row(found, "steward_binding")
}

fn get_sheep_share_row(connection: &Connection, id: &str) -> Result<SheepShareRecord, StoreError> {
    let found = find_optional(
        connection,
        "SELECT id, source_workspace_id, target_workspace_id, sheep_id, granted_by, scope_json,
             approval_class, state, created_at_ms, expires_at_ms, revoked_at_ms
         FROM sheep_shares WHERE id = ?1",
        &[&id],
        map_sheep_share,
    )?;
    require_row(found, "sheep_share")
}

fn get_intent_ticket_row(
    connection: &Connection,
    id: &str,
) -> Result<IntentTicketRecord, StoreError> {
    let found = find_optional(
        connection,
        "SELECT id, workspace_id, requester, intent, confirmation_class, state, payload_json,
             created_at_ms, updated_at_ms, expires_at_ms
         FROM intent_tickets WHERE id = ?1",
        &[&id],
        map_intent_ticket,
    )?;
    require_row(found, "intent_ticket")
}

fn get_frozen_plan_row(connection: &Connection, id: &str) -> Result<FrozenPlanRecord, StoreError> {
    let found = find_optional(
        connection,
        "SELECT id, ticket_id, workspace_id, plan_hash, steps_json, confirmation_class, state,
             approved_by, approved_at_ms, created_at_ms, updated_at_ms
         FROM frozen_plans WHERE id = ?1",
        &[&id],
        map_frozen_plan,
    )?;
    require_row(found, "frozen_plan")
}

impl Store {
    // --- Workspaces ---

    pub fn create_workspace(&mut self, ws: WorkspaceRecord) -> Result<WorkspaceRecord, StoreError> {
        validate_text(&ws.id, "workspace id", 128)?;
        validate_text(&ws.name, "workspace name", 200)?;
        validate_text(&ws.root_path, "root_path", 4096)?;
        validate_timestamp(ws.created_at_ms, "created_at_ms")?;
        validate_timestamp(ws.updated_at_ms, "updated_at_ms")?;
        let meta = json_text(&ws.metadata)?;
        let tx = self.transaction()?;
        tx.execute(
            "INSERT INTO workspaces(
                 id, name, root_path, phase, metadata_json, created_at_ms, updated_at_ms, archived_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            rusqlite::params![
                ws.id,
                ws.name,
                ws.root_path,
                ws.phase.word(),
                meta,
                ws.created_at_ms,
                ws.updated_at_ms,
                ws.archived_at_ms
            ],
        )?;
        let out = get_workspace_row(&tx, &ws.id)?;
        tx.commit()?;
        Ok(out)
    }

    pub fn get_workspace(&self, id: &str) -> Result<WorkspaceRecord, StoreError> {
        get_workspace_row(self.connection(), id)
    }

    pub fn list_workspaces(&self, limit: u32) -> Result<Vec<WorkspaceRecord>, StoreError> {
        let limit = page_limit(limit)?;
        let mut stmt = self.connection().prepare(
            "SELECT id, name, root_path, phase, metadata_json, created_at_ms, updated_at_ms, archived_at_ms
             FROM workspaces ORDER BY created_at_ms ASC, id ASC LIMIT ?1",
        )?;
        stmt.query_map([limit], map_workspace)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(StoreError::from_sqlite)
    }

    pub fn update_workspace_phase(
        &mut self,
        id: &str,
        phase: CapatazPhase,
        updated_at_ms: i64,
    ) -> Result<WorkspaceRecord, StoreError> {
        validate_timestamp(updated_at_ms, "updated_at_ms")?;
        let tx = self.transaction()?;
        let changed = tx.execute(
            "UPDATE workspaces SET phase = ?2, updated_at_ms = ?3 WHERE id = ?1",
            rusqlite::params![id, phase.word(), updated_at_ms],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound("workspace"));
        }
        let out = get_workspace_row(&tx, id)?;
        tx.commit()?;
        Ok(out)
    }

    // --- Pastures ---

    pub fn create_pasture(&mut self, pasture: PastureRecord) -> Result<PastureRecord, StoreError> {
        validate_text(&pasture.id, "pasture id", 128)?;
        validate_text(&pasture.workspace_id, "workspace_id", 128)?;
        validate_text(&pasture.name, "pasture name", 200)?;
        validate_optional_text(pasture.description.as_deref(), "description", 2000)?;
        validate_timestamp(pasture.created_at_ms, "created_at_ms")?;
        validate_timestamp(pasture.updated_at_ms, "updated_at_ms")?;
        let meta = json_text(&pasture.metadata)?;
        let tx = self.transaction()?;
        tx.execute(
            "INSERT INTO pastures(id, workspace_id, name, description, metadata_json, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            rusqlite::params![
                pasture.id,
                pasture.workspace_id,
                pasture.name,
                pasture.description,
                meta,
                pasture.created_at_ms,
                pasture.updated_at_ms
            ],
        )?;
        let out = get_pasture_row(&tx, &pasture.id)?;
        tx.commit()?;
        Ok(out)
    }

    pub fn get_pasture(&self, id: &str) -> Result<PastureRecord, StoreError> {
        get_pasture_row(self.connection(), id)
    }

    pub fn list_pastures(&self, workspace_id: &str) -> Result<Vec<PastureRecord>, StoreError> {
        let mut stmt = self.connection().prepare(
            "SELECT id, workspace_id, name, description, metadata_json, created_at_ms, updated_at_ms
             FROM pastures WHERE workspace_id = ?1 ORDER BY name ASC",
        )?;
        stmt.query_map([workspace_id], map_pasture)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(StoreError::from_sqlite)
    }

    // --- Teams ---

    pub fn create_team(&mut self, team: TeamRecord) -> Result<TeamRecord, StoreError> {
        validate_text(&team.id, "team id", 128)?;
        validate_text(&team.workspace_id, "workspace_id", 128)?;
        validate_text(&team.name, "team name", 200)?;
        validate_optional_text(team.lead_sheep_id.as_deref(), "lead_sheep_id", 128)?;
        validate_timestamp(team.created_at_ms, "created_at_ms")?;
        validate_timestamp(team.updated_at_ms, "updated_at_ms")?;
        let meta = json_text(&team.metadata)?;
        let tx = self.transaction()?;
        tx.execute(
            "INSERT INTO teams(id, workspace_id, pasture_id, name, lead_sheep_id, metadata_json, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            rusqlite::params![
                team.id,
                team.workspace_id,
                team.pasture_id,
                team.name,
                team.lead_sheep_id,
                meta,
                team.created_at_ms,
                team.updated_at_ms
            ],
        )?;
        let out = get_team_row(&tx, &team.id)?;
        tx.commit()?;
        Ok(out)
    }

    pub fn get_team(&self, id: &str) -> Result<TeamRecord, StoreError> {
        get_team_row(self.connection(), id)
    }

    pub fn list_teams(&self, workspace_id: &str) -> Result<Vec<TeamRecord>, StoreError> {
        let mut stmt = self.connection().prepare(
            "SELECT id, workspace_id, pasture_id, name, lead_sheep_id, metadata_json, created_at_ms, updated_at_ms
             FROM teams WHERE workspace_id = ?1 ORDER BY name ASC",
        )?;
        stmt.query_map([workspace_id], map_team)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(StoreError::from_sqlite)
    }

    // --- Channels ---

    pub fn create_channel(&mut self, channel: ChannelRecord) -> Result<ChannelRecord, StoreError> {
        validate_text(&channel.id, "channel id", 128)?;
        validate_text(&channel.workspace_id, "workspace_id", 128)?;
        validate_text(&channel.name, "channel name", 200)?;
        validate_timestamp(channel.created_at_ms, "created_at_ms")?;
        validate_timestamp(channel.updated_at_ms, "updated_at_ms")?;
        let meta = json_text(&channel.metadata)?;
        let tx = self.transaction()?;
        tx.execute(
            "INSERT INTO channels(id, workspace_id, team_id, name, kind, metadata_json, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            rusqlite::params![
                channel.id,
                channel.workspace_id,
                channel.team_id,
                channel.name,
                channel.kind.word(),
                meta,
                channel.created_at_ms,
                channel.updated_at_ms
            ],
        )?;
        let out = get_channel_row(&tx, &channel.id)?;
        tx.commit()?;
        Ok(out)
    }

    pub fn get_channel(&self, id: &str) -> Result<ChannelRecord, StoreError> {
        get_channel_row(self.connection(), id)
    }

    pub fn list_channels(&self, workspace_id: &str) -> Result<Vec<ChannelRecord>, StoreError> {
        let mut stmt = self.connection().prepare(
            "SELECT id, workspace_id, team_id, name, kind, metadata_json, created_at_ms, updated_at_ms
             FROM channels WHERE workspace_id = ?1 ORDER BY name ASC",
        )?;
        stmt.query_map([workspace_id], map_channel)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(StoreError::from_sqlite)
    }

    // --- Steward Bindings ---

    pub fn create_steward_binding(
        &mut self,
        binding: StewardBindingRecord,
    ) -> Result<StewardBindingRecord, StoreError> {
        validate_text(&binding.id, "steward_binding id", 128)?;
        validate_text(&binding.workspace_id, "workspace_id", 128)?;
        validate_text(&binding.steward_id, "steward_id", 128)?;
        validate_text(&binding.target_id, "target_id", 128)?;
        validate_timestamp(binding.created_at_ms, "created_at_ms")?;
        validate_timestamp(binding.updated_at_ms, "updated_at_ms")?;
        let caps = json_text(&binding.capabilities)?;
        let tx = self.transaction()?;
        tx.execute(
            "INSERT INTO steward_bindings(
                 id, workspace_id, steward_id, kind, target_id, capabilities_json, active,
                 created_at_ms, updated_at_ms, revoked_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            rusqlite::params![
                binding.id,
                binding.workspace_id,
                binding.steward_id,
                binding.kind.word(),
                binding.target_id,
                caps,
                i64::from(binding.active),
                binding.created_at_ms,
                binding.updated_at_ms,
                binding.revoked_at_ms
            ],
        )?;
        let out = get_steward_binding_row(&tx, &binding.id)?;
        tx.commit()?;
        Ok(out)
    }

    pub fn get_steward_binding(&self, id: &str) -> Result<StewardBindingRecord, StoreError> {
        get_steward_binding_row(self.connection(), id)
    }

    pub fn list_steward_bindings(
        &self,
        workspace_id: &str,
    ) -> Result<Vec<StewardBindingRecord>, StoreError> {
        let mut stmt = self.connection().prepare(
            "SELECT id, workspace_id, steward_id, kind, target_id, capabilities_json, active,
                 created_at_ms, updated_at_ms, revoked_at_ms
             FROM steward_bindings WHERE workspace_id = ?1 ORDER BY created_at_ms ASC, id ASC",
        )?;
        stmt.query_map([workspace_id], map_steward_binding)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(StoreError::from_sqlite)
    }

    pub fn revoke_steward_binding(
        &mut self,
        id: &str,
        revoked_at_ms: i64,
    ) -> Result<StewardBindingRecord, StoreError> {
        validate_timestamp(revoked_at_ms, "revoked_at_ms")?;
        let tx = self.transaction()?;
        let changed = tx.execute(
            "UPDATE steward_bindings SET active = 0, revoked_at_ms = ?2, updated_at_ms = ?2
             WHERE id = ?1",
            rusqlite::params![id, revoked_at_ms],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound("steward_binding"));
        }
        let out = get_steward_binding_row(&tx, id)?;
        tx.commit()?;
        Ok(out)
    }

    // --- Sheep Shares (F3) ---

    pub fn create_sheep_share(
        &mut self,
        share: SheepShareRecord,
    ) -> Result<SheepShareRecord, StoreError> {
        validate_text(&share.id, "sheep_share id", 128)?;
        validate_text(&share.source_workspace_id, "source_workspace_id", 128)?;
        validate_text(&share.target_workspace_id, "target_workspace_id", 128)?;
        validate_text(&share.sheep_id, "sheep_id", 128)?;
        validate_text(&share.granted_by, "granted_by", 200)?;
        validate_timestamp(share.created_at_ms, "created_at_ms")?;
        if share.source_workspace_id == share.target_workspace_id {
            return Err(StoreError::InvalidValue(
                "sheep_share cannot target the same workspace".to_owned(),
            ));
        }
        let scope = json_text(&share.scope)?;
        let tx = self.transaction()?;
        tx.execute(
            "INSERT INTO sheep_shares(
                 id, source_workspace_id, target_workspace_id, sheep_id, granted_by, scope_json,
                 approval_class, state, created_at_ms, expires_at_ms, revoked_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            rusqlite::params![
                share.id,
                share.source_workspace_id,
                share.target_workspace_id,
                share.sheep_id,
                share.granted_by,
                scope,
                share.approval_class.word(),
                share.state.word(),
                share.created_at_ms,
                share.expires_at_ms,
                share.revoked_at_ms
            ],
        )?;
        let out = get_sheep_share_row(&tx, &share.id)?;
        tx.commit()?;
        Ok(out)
    }

    pub fn get_sheep_share(&self, id: &str) -> Result<SheepShareRecord, StoreError> {
        get_sheep_share_row(self.connection(), id)
    }

    pub fn list_sheep_shares_for_target(
        &self,
        target_workspace_id: &str,
        sheep_id: Option<&str>,
    ) -> Result<Vec<SheepShareRecord>, StoreError> {
        let mut stmt = self.connection().prepare(
            "SELECT id, source_workspace_id, target_workspace_id, sheep_id, granted_by, scope_json,
                 approval_class, state, created_at_ms, expires_at_ms, revoked_at_ms
             FROM sheep_shares
             WHERE target_workspace_id = ?1 AND (?2 IS NULL OR sheep_id = ?2)
             ORDER BY created_at_ms DESC, id DESC",
        )?;
        stmt.query_map(
            rusqlite::params![target_workspace_id, sheep_id],
            map_sheep_share,
        )?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(StoreError::from_sqlite)
    }

    pub fn set_sheep_share_state(
        &mut self,
        id: &str,
        state: SheepShareState,
        revoked_at_ms: Option<i64>,
    ) -> Result<SheepShareRecord, StoreError> {
        if let Some(ts) = revoked_at_ms {
            validate_timestamp(ts, "revoked_at_ms")?;
        }
        let tx = self.transaction()?;
        let changed = tx.execute(
            "UPDATE sheep_shares SET state = ?2, revoked_at_ms = COALESCE(?3, revoked_at_ms) WHERE id = ?1",
            rusqlite::params![id, state.word(), revoked_at_ms],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound("sheep_share"));
        }
        let out = get_sheep_share_row(&tx, id)?;
        tx.commit()?;
        Ok(out)
    }

    // --- Intent Tickets ---

    pub fn create_intent_ticket(
        &mut self,
        ticket: IntentTicketRecord,
    ) -> Result<IntentTicketRecord, StoreError> {
        validate_text(&ticket.id, "intent_ticket id", 128)?;
        validate_text(&ticket.workspace_id, "workspace_id", 128)?;
        validate_text(&ticket.requester, "requester", 200)?;
        validate_text(&ticket.intent, "intent", 4096)?;
        validate_timestamp(ticket.created_at_ms, "created_at_ms")?;
        validate_timestamp(ticket.updated_at_ms, "updated_at_ms")?;
        let payload = json_text(&ticket.payload)?;
        let tx = self.transaction()?;
        tx.execute(
            "INSERT INTO intent_tickets(
                 id, workspace_id, requester, intent, confirmation_class, state, payload_json,
                 created_at_ms, updated_at_ms, expires_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            rusqlite::params![
                ticket.id,
                ticket.workspace_id,
                ticket.requester,
                ticket.intent,
                ticket.confirmation_class.word(),
                ticket.state.word(),
                payload,
                ticket.created_at_ms,
                ticket.updated_at_ms,
                ticket.expires_at_ms
            ],
        )?;
        let out = get_intent_ticket_row(&tx, &ticket.id)?;
        tx.commit()?;
        Ok(out)
    }

    pub fn get_intent_ticket(&self, id: &str) -> Result<IntentTicketRecord, StoreError> {
        get_intent_ticket_row(self.connection(), id)
    }

    pub fn list_intent_tickets(
        &self,
        workspace_id: &str,
        state: Option<IntentTicketState>,
        limit: u32,
    ) -> Result<Vec<IntentTicketRecord>, StoreError> {
        let limit = page_limit(limit)?;
        let mut stmt = self.connection().prepare(
            "SELECT id, workspace_id, requester, intent, confirmation_class, state, payload_json,
                 created_at_ms, updated_at_ms, expires_at_ms
             FROM intent_tickets
             WHERE workspace_id = ?1 AND (?2 IS NULL OR state = ?2)
             ORDER BY created_at_ms DESC, id DESC LIMIT ?3",
        )?;
        stmt.query_map(
            rusqlite::params![workspace_id, state.map(IntentTicketState::word), limit],
            map_intent_ticket,
        )?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(StoreError::from_sqlite)
    }

    pub fn set_intent_ticket_state(
        &mut self,
        id: &str,
        state: IntentTicketState,
        updated_at_ms: i64,
    ) -> Result<IntentTicketRecord, StoreError> {
        validate_timestamp(updated_at_ms, "updated_at_ms")?;
        let tx = self.transaction()?;
        let changed = tx.execute(
            "UPDATE intent_tickets SET state = ?2, updated_at_ms = ?3 WHERE id = ?1",
            rusqlite::params![id, state.word(), updated_at_ms],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound("intent_ticket"));
        }
        let out = get_intent_ticket_row(&tx, id)?;
        tx.commit()?;
        Ok(out)
    }

    // --- Frozen Plans ---

    pub fn create_frozen_plan(
        &mut self,
        plan: FrozenPlanRecord,
    ) -> Result<FrozenPlanRecord, StoreError> {
        validate_text(&plan.id, "frozen_plan id", 128)?;
        validate_text(&plan.ticket_id, "ticket_id", 128)?;
        validate_text(&plan.workspace_id, "workspace_id", 128)?;
        validate_timestamp(plan.created_at_ms, "created_at_ms")?;
        validate_timestamp(plan.updated_at_ms, "updated_at_ms")?;
        let steps = json_text(&plan.steps)?;
        let tx = self.transaction()?;
        tx.execute(
            "INSERT INTO frozen_plans(
                 id, ticket_id, workspace_id, plan_hash, steps_json, confirmation_class, state,
                 approved_by, approved_at_ms, created_at_ms, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            rusqlite::params![
                plan.id,
                plan.ticket_id,
                plan.workspace_id,
                plan.plan_hash.as_str(),
                steps,
                plan.confirmation_class.word(),
                plan.state.word(),
                plan.approved_by,
                plan.approved_at_ms,
                plan.created_at_ms,
                plan.updated_at_ms
            ],
        )?;
        let out = get_frozen_plan_row(&tx, &plan.id)?;
        tx.commit()?;
        Ok(out)
    }

    pub fn get_frozen_plan(&self, id: &str) -> Result<FrozenPlanRecord, StoreError> {
        get_frozen_plan_row(self.connection(), id)
    }

    pub fn list_frozen_plans_for_ticket(
        &self,
        ticket_id: &str,
    ) -> Result<Vec<FrozenPlanRecord>, StoreError> {
        let mut stmt = self.connection().prepare(
            "SELECT id, ticket_id, workspace_id, plan_hash, steps_json, confirmation_class, state,
                 approved_by, approved_at_ms, created_at_ms, updated_at_ms
             FROM frozen_plans WHERE ticket_id = ?1 ORDER BY created_at_ms DESC, id DESC",
        )?;
        stmt.query_map([ticket_id], map_frozen_plan)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(StoreError::from_sqlite)
    }

    pub fn approve_frozen_plan(
        &mut self,
        id: &str,
        approved_by: &str,
        approved_at_ms: i64,
    ) -> Result<FrozenPlanRecord, StoreError> {
        validate_text(approved_by, "approved_by", 200)?;
        validate_timestamp(approved_at_ms, "approved_at_ms")?;
        let tx = self.transaction()?;
        let changed = tx.execute(
            "UPDATE frozen_plans
             SET state = 'approved', approved_by = ?2, approved_at_ms = ?3, updated_at_ms = ?3
             WHERE id = ?1",
            rusqlite::params![id, approved_by, approved_at_ms],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound("frozen_plan"));
        }
        let out = get_frozen_plan_row(&tx, id)?;
        tx.commit()?;
        Ok(out)
    }

    pub fn set_frozen_plan_state(
        &mut self,
        id: &str,
        state: FrozenPlanState,
        updated_at_ms: i64,
    ) -> Result<FrozenPlanRecord, StoreError> {
        validate_timestamp(updated_at_ms, "updated_at_ms")?;
        let tx = self.transaction()?;
        let changed = tx.execute(
            "UPDATE frozen_plans SET state = ?2, updated_at_ms = ?3 WHERE id = ?1",
            rusqlite::params![id, state.word(), updated_at_ms],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound("frozen_plan"));
        }
        let out = get_frozen_plan_row(&tx, id)?;
        tx.commit()?;
        Ok(out)
    }
}
