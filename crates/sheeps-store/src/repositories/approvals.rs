use rusqlite::Connection;

use super::events::insert_event;
use super::{find_optional, parse_run_id, parse_ulid, require_row};
use crate::StoreError;
use crate::model::{ApprovalRecord, ApprovalState, DecideApprovalCommand, NewApproval};
use crate::outbox::insert_draft;
use crate::repositories::validate_optional_text;
use crate::validation::{json_text, payload_hash, validate_text, validate_timestamp};
use crate::writer::Store;

fn state_text(state: ApprovalState) -> &'static str {
    match state {
        ApprovalState::Pending => "pending",
        ApprovalState::Approved => "approved",
        ApprovalState::Denied => "denied",
        ApprovalState::Consumed => "consumed",
        ApprovalState::Expired => "expired",
    }
}

fn parse_state(raw: &str) -> Result<ApprovalState, StoreError> {
    match raw {
        "pending" => Ok(ApprovalState::Pending),
        "approved" => Ok(ApprovalState::Approved),
        "denied" => Ok(ApprovalState::Denied),
        "consumed" => Ok(ApprovalState::Consumed),
        "expired" => Ok(ApprovalState::Expired),
        _ => Err(StoreError::Corrupt),
    }
}

fn map_approval(row: &rusqlite::Row<'_>) -> rusqlite::Result<ApprovalRecord> {
    Ok(ApprovalRecord {
        approval_id: parse_ulid(&row.get::<_, String>(0)?)
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
        run_id: parse_run_id(&row.get::<_, String>(1)?)
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
        action: row.get(2)?,
        payload: crate::validation::parse_json(&row.get::<_, String>(3)?, "approval payload")
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
        policy_version: row.get(4)?,
        requested_by: row.get(5)?,
        state: parse_state(&row.get::<_, String>(6)?)
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
        requested_at_ms: row.get(7)?,
        expires_at_ms: row.get(8)?,
        decided_by: row.get(9)?,
        decision_reason: row.get(10)?,
        decided_at_ms: row.get(11)?,
        consumed_at_ms: row.get(12)?,
    })
}

pub(crate) fn get_approval(
    connection: &Connection,
    approval_id: ulid::Ulid,
) -> Result<ApprovalRecord, StoreError> {
    let approval = find_optional(
        connection,
        "SELECT approval_id, run_id, action, payload_json, policy_version, requested_by,
             state, requested_at_ms, expires_at_ms, decided_by, decision_reason,
             decided_at_ms, consumed_at_ms FROM approvals WHERE approval_id = ?1",
        &[&approval_id.to_string()],
        map_approval,
    )?;
    require_row(approval, "approval")
}

fn request_tx(
    transaction: &rusqlite::Transaction<'_>,
    command: &NewApproval,
) -> Result<ApprovalRecord, StoreError> {
    validate_timestamp(command.requested_at_ms, "requested_at_ms")?;
    if let Some(expires_at_ms) = command.expires_at_ms {
        if expires_at_ms < command.requested_at_ms {
            return Err(StoreError::InvalidValue(
                "expiração anterior à solicitação".to_owned(),
            ));
        }
    }
    validate_text(&command.action, "action", 200)?;
    validate_text(&command.policy_version, "policy_version", 128)?;
    validate_text(&command.requested_by, "requested_by", 256)?;
    let mut event = command.event.clone();
    if event.run_id.is_none() {
        event.run_id = Some(command.run_id);
    }
    if event.run_id != Some(command.run_id)
        || event.kind != sheeps_core::events::EventKind::ApprovalRequested
    {
        return Err(StoreError::Conflict(
            "evento de aprovação inválido".to_owned(),
        ));
    }
    if let Some(outbox) = &command.outbox {
        if outbox.aggregate_type != "approval"
            || outbox.aggregate_id != command.approval_id.to_string()
        {
            return Err(StoreError::InvalidValue(
                "agregado da outbox difere da aprovação".to_owned(),
            ));
        }
    }
    let hash = payload_hash(&command.payload)?;
    transaction.execute(
        "INSERT INTO approvals(approval_id, run_id, action, payload_json, payload_hash,
             policy_version, requested_by, state, requested_at_ms, expires_at_ms,
             decided_by, decision_reason, decided_at_ms, consumed_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'pending', ?8, ?9, NULL, NULL, NULL, NULL)",
        rusqlite::params![
            command.approval_id.to_string(),
            command.run_id.to_string(),
            command.action,
            json_text(&command.payload)?,
            hash.as_str(),
            command.policy_version,
            command.requested_by,
            command.requested_at_ms,
            command.expires_at_ms
        ],
    )?;
    let recorded = insert_event(transaction, &event)?;
    if !recorded.inserted {
        return Err(StoreError::Conflict(
            "evento de aprovação já existe".to_owned(),
        ));
    }
    if let Some(outbox) = &command.outbox {
        insert_draft(transaction, outbox, recorded.seq, command.requested_at_ms)?;
    }
    get_approval(transaction, command.approval_id)
}

impl Store {
    pub fn request_approval(&mut self, command: NewApproval) -> Result<ApprovalRecord, StoreError> {
        let transaction = self.transaction()?;
        let approval = request_tx(&transaction, &command)?;
        transaction.commit()?;
        Ok(approval)
    }

    pub fn get_approval(&self, approval_id: ulid::Ulid) -> Result<ApprovalRecord, StoreError> {
        get_approval(self.connection(), approval_id)
    }

    pub fn decide_approval(
        &mut self,
        command: DecideApprovalCommand,
    ) -> Result<ApprovalRecord, StoreError> {
        validate_timestamp(command.decided_at_ms, "decided_at_ms")?;
        validate_text(&command.decided_by, "decided_by", 256)?;
        validate_optional_text(command.decision_reason.as_deref(), "decision_reason", 4096)?;
        if command.expected_state != ApprovalState::Pending {
            return Err(StoreError::InvalidValue(
                "decisão exige estado pending".to_owned(),
            ));
        }
        let transaction = self.transaction()?;
        let current = get_approval(&transaction, command.approval_id)?;
        if current.state != command.expected_state {
            return Err(StoreError::Conflict("aprovação mudou de estado".to_owned()));
        }
        if command.decided_at_ms < current.requested_at_ms {
            return Err(StoreError::InvalidValue(
                "decisão anterior à solicitação".to_owned(),
            ));
        }
        if current
            .expires_at_ms
            .is_some_and(|expires| command.decided_at_ms > expires)
        {
            return Err(StoreError::Conflict("aprovação expirada".to_owned()));
        }
        let state = if command.approved {
            ApprovalState::Approved
        } else {
            ApprovalState::Denied
        };
        transaction.execute(
            "UPDATE approvals SET state = ?2, decided_by = ?3, decision_reason = ?4,
                 decided_at_ms = ?5 WHERE approval_id = ?1",
            rusqlite::params![
                command.approval_id.to_string(),
                state_text(state),
                command.decided_by,
                command.decision_reason,
                command.decided_at_ms
            ],
        )?;
        let approval = get_approval(&transaction, command.approval_id)?;
        transaction.commit()?;
        Ok(approval)
    }

    pub fn consume_approval(
        &mut self,
        approval_id: ulid::Ulid,
        consumed_at_ms: i64,
    ) -> Result<ApprovalRecord, StoreError> {
        validate_timestamp(consumed_at_ms, "consumed_at_ms")?;
        let transaction = self.transaction()?;
        let current = get_approval(&transaction, approval_id)?;
        if current.state != ApprovalState::Approved {
            return Err(StoreError::Conflict(
                "aprovação não está approved".to_owned(),
            ));
        }
        if current
            .decided_at_ms
            .is_some_and(|decided| consumed_at_ms < decided)
        {
            return Err(StoreError::InvalidValue(
                "consumo anterior à decisão".to_owned(),
            ));
        }
        transaction.execute(
            "UPDATE approvals SET state = 'consumed', consumed_at_ms = ?2 WHERE approval_id = ?1",
            rusqlite::params![approval_id.to_string(), consumed_at_ms],
        )?;
        let approval = get_approval(&transaction, approval_id)?;
        transaction.commit()?;
        Ok(approval)
    }

    pub fn expire_approval(
        &mut self,
        approval_id: ulid::Ulid,
        now_ms: i64,
    ) -> Result<ApprovalRecord, StoreError> {
        validate_timestamp(now_ms, "now_ms")?;
        let transaction = self.transaction()?;
        let current = get_approval(&transaction, approval_id)?;
        if current.state != ApprovalState::Pending {
            return Err(StoreError::Conflict(
                "aprovação não está pending".to_owned(),
            ));
        }
        if current.expires_at_ms.is_none_or(|expires| now_ms < expires) {
            return Err(StoreError::Conflict(
                "aprovação ainda não expirou".to_owned(),
            ));
        }
        transaction.execute(
            "UPDATE approvals SET state = 'expired' WHERE approval_id = ?1",
            [approval_id.to_string()],
        )?;
        let approval = get_approval(&transaction, approval_id)?;
        transaction.commit()?;
        Ok(approval)
    }
}
