//! Gates e grants: pedido, decisão humana, expiração e revogação.
//!
//! A decisão reutiliza a máquina de estados do domínio. `enter` não tem
//! caminho aqui: só `approve`/`deny` com comando visível e ator humano.

use sheeps_core::chat::{
    ChatApproval, ChatApprovalId, GateState, Grant, GrantId, HumanActor, SessionId,
};
use sheeps_core::time::Timestamp;
use ulid::Ulid;

use super::chat_sessions::get_session;
use super::chat_support::{
    APPROVAL_COLUMNS, GRANT_COLUMNS, append_audit, gate_error, insert_event, map_approval,
    map_grant, ms, next_seq, parse_approval, parse_session, refresh_session_state,
};
use crate::StoreError;
use crate::chat_model::{
    ChatDecisionOutcome, DecideChatApproval, DenyChatApproval, NewChatApproval,
};
use crate::validation::{json_text, validate_text};
use crate::writer::Store;

fn load_approval(
    connection: &rusqlite::Connection,
    approval: ChatApprovalId,
) -> Result<ChatApproval, StoreError> {
    let sql = format!("SELECT {APPROVAL_COLUMNS} FROM chat_approvals WHERE id = ?1");
    let record = super::find_optional(connection, &sql, &[&approval.to_string()], map_approval)?;
    record.ok_or(StoreError::NotFound("chat approval"))
}

fn load_grant(connection: &rusqlite::Connection, grant: GrantId) -> Result<Grant, StoreError> {
    let sql = format!("SELECT {GRANT_COLUMNS} FROM grants WHERE id = ?1");
    let record = super::find_optional(connection, &sql, &[&grant.to_string()], map_grant)?;
    record.ok_or(StoreError::NotFound("grant"))
}

fn persist_decision(
    transaction: &rusqlite::Transaction<'_>,
    approval: &ChatApproval,
) -> Result<(), StoreError> {
    transaction.execute(
        "UPDATE chat_approvals SET state = ?2, scope = ?3, decided_at_ms = ?4, decided_by = ?5,
             decision_note = ?6 WHERE id = ?1",
        rusqlite::params![
            approval.id.to_string(),
            approval.state.word(),
            approval.scope.map(|scope| scope.word()),
            approval.decided_at.map(ms),
            approval.decided_by,
            approval.decision_note
        ],
    )?;
    Ok(())
}

impl Store {
    /// Registra um pedido de gate pendente.
    pub fn request_chat_approval(
        &mut self,
        request: NewChatApproval,
        now: Timestamp,
    ) -> Result<ChatApproval, StoreError> {
        let approval = &request.approval;
        if approval.state != GateState::Pending {
            return Err(StoreError::InvalidValue(
                "a new approval must be pending".to_owned(),
            ));
        }
        validate_text(&request.flock_id, "flock_id", 128)?;
        validate_text(&approval.policy_version, "policy_version", 128)?;
        let session = get_session(self.connection(), approval.session_id)?;
        if session.flock_id != request.flock_id {
            return Err(StoreError::InvalidValue(
                "approval flock differs from session".to_owned(),
            ));
        }
        let transaction = self.transaction()?;
        transaction.execute(
            "INSERT INTO chat_approvals(id, session_id, turn_id, action_kind, command_json,
                 command_hash, risk_class, affected_paths_json, reason, policy_version, state,
                 scope, requested_at_ms, expires_at_ms, decided_at_ms, decided_by, decision_note)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'pending', NULL, ?11, ?12,
                 NULL, NULL, NULL)",
            rusqlite::params![
                approval.id.to_string(),
                approval.session_id.to_string(),
                approval.turn_id.map(|turn| turn.to_string()),
                approval.command.kind.as_str(),
                json_text(&approval.command)?,
                approval.command_hash.to_string(),
                approval.risk_class.word(),
                json_text(&approval.command.paths)?,
                approval.reason,
                approval.policy_version,
                ms(approval.requested_at),
                ms(approval.expires_at)
            ],
        )?;
        let seq = next_seq(&transaction, approval.session_id, now)?;
        insert_event(
            &transaction,
            sheeps_core::chat::ChatEventId::from_ulid(Ulid::new()),
            approval.session_id,
            seq,
            "approval.requested",
            &serde_json::json!({
                "approval_id": approval.id.to_string(),
                "risk": approval.risk_class.word(),
            }),
            now,
        )?;
        append_audit(
            &transaction,
            format!("aud_{}", Ulid::new()),
            now,
            "adapter",
            None,
            "approval.requested",
            &serde_json::json!({
                "session_id": approval.session_id.to_string(),
                "approval_id": approval.id.to_string(),
                "action_kind": approval.command.kind.as_str(),
                "command_hash": approval.command_hash.to_string(),
                "risk_class": approval.risk_class.word(),
                "policy_version": &approval.policy_version,
                "expires_at_ms": ms(approval.expires_at),
            }),
        )?;
        refresh_session_state(&transaction, approval.session_id, now)?;
        transaction.commit()?;
        load_approval(self.connection(), approval.id)
    }

    /// Aprova e emite um grant dentro da mesma transação.
    pub fn approve_chat_gate(
        &mut self,
        decision: DecideChatApproval,
        flock_id: &str,
    ) -> Result<ChatDecisionOutcome, StoreError> {
        validate_text(&decision.decided_by, "decided_by", 200)?;
        validate_text(flock_id, "flock_id", 128)?;
        let transaction = self.transaction()?;
        let mut approval = load_approval(&transaction, decision.approval_id)?;
        let grant_id = GrantId::from_ulid(Ulid::new());
        let actor = HumanActor::new(decision.decided_by.clone());
        let grant = approval
            .approve(
                grant_id,
                decision.scope,
                &actor,
                decision.command_visible,
                decision.decided_at,
            )
            .map_err(gate_error)?;
        persist_decision(&transaction, &approval)?;
        transaction.execute(
            "INSERT INTO grants(id, flock_id, session_id, approval_id, scope, command_hash,
                 paths_json, issued_by, issued_at_ms, expires_at_ms, revoked_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, NULL)",
            rusqlite::params![
                grant.id.to_string(),
                flock_id,
                approval.session_id.to_string(),
                approval.id.to_string(),
                grant.scope.word(),
                grant.command_hash.to_string(),
                json_text(&grant.paths)?,
                grant.issued_by,
                ms(grant.issued_at),
                ms(grant.expires_at)
            ],
        )?;
        let seq = next_seq(&transaction, approval.session_id, decision.decided_at)?;
        insert_event(
            &transaction,
            sheeps_core::chat::ChatEventId::from_ulid(Ulid::new()),
            approval.session_id,
            seq,
            "approval.decided",
            &serde_json::json!({
                "approval_id": approval.id.to_string(),
                "decision": "approved",
                "scope": decision.scope.word(),
                "grant_id": grant.id.to_string(),
            }),
            decision.decided_at,
        )?;
        append_audit(
            &transaction,
            format!("aud_{}", Ulid::new()),
            decision.decided_at,
            "human",
            Some(&decision.decided_by),
            "approval.decided",
            &serde_json::json!({
                "session_id": approval.session_id.to_string(),
                "approval_id": approval.id.to_string(),
                "decision": "approved",
                "scope": decision.scope.word(),
                "command_hash": approval.command_hash.to_string(),
                "policy_version": &approval.policy_version,
                "grant_id": grant.id.to_string(),
            }),
        )?;
        refresh_session_state(&transaction, approval.session_id, decision.decided_at)?;
        transaction.commit()?;
        Ok(ChatDecisionOutcome {
            approval,
            grant: Some(grant),
        })
    }

    /// Nega com motivo opcional. Nenhum grant é emitido.
    pub fn deny_chat_gate(
        &mut self,
        decision: DenyChatApproval,
    ) -> Result<ChatDecisionOutcome, StoreError> {
        validate_text(&decision.decided_by, "decided_by", 200)?;
        if decision
            .note
            .as_deref()
            .is_some_and(|note| note.len() > 4_096)
        {
            return Err(StoreError::InvalidValue(
                "decision note exceeds 4096 bytes".to_owned(),
            ));
        }
        let transaction = self.transaction()?;
        let mut approval = load_approval(&transaction, decision.approval_id)?;
        let actor = HumanActor::new(decision.decided_by.clone());
        approval
            .deny(
                &actor,
                decision.note.clone(),
                decision.command_visible,
                decision.decided_at,
            )
            .map_err(gate_error)?;
        persist_decision(&transaction, &approval)?;
        let seq = next_seq(&transaction, approval.session_id, decision.decided_at)?;
        insert_event(
            &transaction,
            sheeps_core::chat::ChatEventId::from_ulid(Ulid::new()),
            approval.session_id,
            seq,
            "approval.decided",
            &serde_json::json!({
                "approval_id": approval.id.to_string(),
                "decision": "denied",
            }),
            decision.decided_at,
        )?;
        append_audit(
            &transaction,
            format!("aud_{}", Ulid::new()),
            decision.decided_at,
            "human",
            Some(&decision.decided_by),
            "approval.decided",
            &serde_json::json!({
                "session_id": approval.session_id.to_string(),
                "approval_id": approval.id.to_string(),
                "decision": "denied",
                "command_hash": approval.command_hash.to_string(),
                "policy_version": &approval.policy_version,
            }),
        )?;
        refresh_session_state(&transaction, approval.session_id, decision.decided_at)?;
        transaction.commit()?;
        Ok(ChatDecisionOutcome {
            approval,
            grant: None,
        })
    }

    /// Lê um gate por id.
    pub fn chat_approval(&mut self, approval: ChatApprovalId) -> Result<ChatApproval, StoreError> {
        load_approval(self.connection(), approval)
    }

    /// Gates pendentes de uma sessão, em ordem de pedido.
    pub fn pending_chat_approvals(
        &mut self,
        session: SessionId,
    ) -> Result<Vec<ChatApproval>, StoreError> {
        let sql = format!(
            "SELECT {APPROVAL_COLUMNS} FROM chat_approvals
             WHERE session_id = ?1 AND state = 'pending' ORDER BY requested_at_ms, id"
        );
        let mut statement = self
            .connection()
            .prepare(&sql)
            .map_err(StoreError::from_sqlite)?;
        let rows = statement
            .query_map([session.to_string()], map_approval)
            .map_err(StoreError::from_sqlite)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(StoreError::from_sqlite)
    }

    /// Grants ativos de uma sessão ou flock.
    pub fn active_grants(
        &mut self,
        flock_id: &str,
        session: Option<SessionId>,
        now: Timestamp,
    ) -> Result<Vec<Grant>, StoreError> {
        validate_text(flock_id, "flock_id", 128)?;
        let sql = format!(
            "SELECT {GRANT_COLUMNS} FROM grants WHERE flock_id = ?1 AND revoked_at_ms IS NULL
             AND expires_at_ms > ?2 AND (?3 IS NULL OR session_id = ?3 OR scope = 'flock')
             ORDER BY issued_at_ms"
        );
        let session_raw = session.map(|session| session.to_string());
        let mut statement = self
            .connection()
            .prepare(&sql)
            .map_err(StoreError::from_sqlite)?;
        let rows = statement
            .query_map(rusqlite::params![flock_id, ms(now), session_raw], map_grant)
            .map_err(StoreError::from_sqlite)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(StoreError::from_sqlite)
    }

    /// Expira gates pendentes cujo prazo venceu. Idempotente.
    pub fn expire_chat_approvals(&mut self, now: Timestamp) -> Result<u32, StoreError> {
        let transaction = self.transaction()?;
        let mut expired: Vec<(String, String)> = Vec::new();
        {
            let mut statement = transaction
                .prepare(
                    "SELECT id, session_id FROM chat_approvals
                 WHERE state = 'pending' AND expires_at_ms <= ?1",
                )
                .map_err(StoreError::from_sqlite)?;
            let mut rows = statement
                .query([ms(now)])
                .map_err(StoreError::from_sqlite)?;
            while let Some(row) = rows.next().map_err(StoreError::from_sqlite)? {
                expired.push((row.get(0)?, row.get(1)?));
            }
        }
        let mut count = 0;
        for (raw_approval, raw_session) in expired {
            let approval = parse_approval(&raw_approval)?;
            let session = parse_session(&raw_session)?;
            transaction.execute(
                "UPDATE chat_approvals SET state = 'expired', decided_at_ms = expires_at_ms,
                     decision_note = 'denied by expiry'
                 WHERE id = ?1 AND state = 'pending'",
                [approval.to_string()],
            )?;
            let seq = next_seq(&transaction, session, now)?;
            insert_event(
                &transaction,
                sheeps_core::chat::ChatEventId::from_ulid(Ulid::new()),
                session,
                seq,
                "approval.expired",
                &serde_json::json!({
                    "approval_id": approval.to_string(),
                    "decision": "denied by expiry",
                }),
                now,
            )?;
            append_audit(
                &transaction,
                format!("aud_{}", Ulid::new()),
                now,
                "system",
                None,
                "approval.expired",
                &serde_json::json!({
                    "session_id": session.to_string(),
                    "approval_id": approval.to_string(),
                }),
            )?;
            refresh_session_state(&transaction, session, now)?;
            count += 1;
        }
        transaction.commit()?;
        Ok(count)
    }

    /// Revoga um grant para ações futuras.
    pub fn revoke_grant(
        &mut self,
        grant: GrantId,
        actor_id: &str,
        now: Timestamp,
    ) -> Result<Grant, StoreError> {
        validate_text(actor_id, "actor_id", 200)?;
        let transaction = self.transaction()?;
        let mut record = load_grant(&transaction, grant)?;
        if !record.revoke(now) {
            return Err(StoreError::Conflict("grant is already revoked".to_owned()));
        }
        transaction.execute(
            "UPDATE grants SET revoked_at_ms = ?2 WHERE id = ?1",
            rusqlite::params![grant.to_string(), ms(now)],
        )?;
        append_audit(
            &transaction,
            format!("aud_{}", Ulid::new()),
            now,
            "human",
            Some(actor_id),
            "grant.revoked",
            &serde_json::json!({
                "grant_id": grant.to_string(),
                "approval_id": record.approval_id.to_string(),
            }),
        )?;
        transaction.commit()?;
        Ok(record)
    }

    /// Supersede gates pendentes após mudança de política.
    pub fn supersede_chat_approvals(
        &mut self,
        session: SessionId,
        policy_version: &str,
        now: Timestamp,
    ) -> Result<u32, StoreError> {
        validate_text(policy_version, "policy_version", 128)?;
        let transaction = self.transaction()?;
        let changed = transaction.execute(
            "UPDATE chat_approvals SET state = 'superseded', decided_at_ms = ?2,
                 decision_note = 'policy changed'
             WHERE session_id = ?1 AND state = 'pending' AND policy_version <> ?3",
            rusqlite::params![session.to_string(), ms(now), policy_version],
        )?;
        if changed > 0 {
            append_audit(
                &transaction,
                format!("aud_{}", Ulid::new()),
                now,
                "system",
                None,
                "approval.superseded",
                &serde_json::json!({
                    "session_id": session.to_string(),
                    "policy_version": policy_version,
                }),
            )?;
            refresh_session_state(&transaction, session, now)?;
        }
        transaction.commit()?;
        Ok(changed as u32)
    }

    /// Gate visível no topo da sessão: o primeiro pendente por prazo.
    pub fn visible_chat_gate(
        &mut self,
        session: SessionId,
    ) -> Result<Option<ChatApproval>, StoreError> {
        let sql = format!(
            "SELECT {APPROVAL_COLUMNS} FROM chat_approvals
             WHERE session_id = ?1 AND state = 'pending'
             ORDER BY expires_at_ms, requested_at_ms LIMIT 1"
        );
        super::find_optional(
            self.connection(),
            &sql,
            &[&session.to_string()],
            map_approval,
        )
    }

    /// Registra uma negação da política sem criar gate.
    pub fn record_chat_policy_denial(
        &mut self,
        session: SessionId,
        command: &sheeps_core::chat::ActionCommand,
        risk: sheeps_core::chat::RiskClass,
        reason: &str,
        policy_version: &str,
        now: Timestamp,
    ) -> Result<(), StoreError> {
        validate_text(policy_version, "policy_version", 128)?;
        let hash = command
            .hash()
            .map_err(|_| StoreError::InvalidValue("command hash".to_owned()))?;
        let transaction = self.transaction()?;
        append_audit(
            &transaction,
            format!("aud_{}", Ulid::new()),
            now,
            "system",
            None,
            "policy.denied",
            &serde_json::json!({
                "session_id": session.to_string(),
                "action_kind": command.kind.as_str(),
                "command_hash": hash.to_string(),
                "risk_class": risk.word(),
                "policy_version": policy_version,
                "reason": reason,
            }),
        )?;
        transaction.commit()?;
        Ok(())
    }
}
