//! Gates and grants: request, human decision, expiry, consumption and
//! revocation.
//!
//! The decision reuses the domain state machine. `enter` has no path here: only
//! `approve`/`deny` with the proof that the exact command was fully shown and a
//! human actor. A grant is single-use, so approving is a real barrier.

use sheeps_core::chat::{
    ActionCommand, ChatApproval, ChatApprovalId, GateState, Grant, GrantId, HumanActor, SessionId,
    TurnId,
};
use sheeps_core::time::Timestamp;
use ulid::Ulid;

use super::chat_sessions::get_session;
use super::chat_support::{
    APPROVAL_COLUMNS, GRANT_COLUMNS, append_audit, gate_error, insert_event, map_approval,
    map_grant, ms, next_seq, parse_approval, parse_session, parse_turn, refresh_session_state,
};
use crate::StoreError;
use crate::chat_model::{
    ChatDecisionOutcome, DecideChatApproval, DenyChatApproval, NewChatApproval,
};
use crate::validation::{json_text, validate_text};
use crate::writer::Store;

/// Verifies that the caller-supplied actor id is the authenticated local actor:
/// the effective uid of this process, read from a non-spoofable syscall. A
/// caller cannot decide a gate under a typed-in name or a synthetic identity.
/// On platforms without an effective uid, decisions fail closed.
#[cfg(unix)]
fn authenticate_actor(decided_by: &str) -> Result<(), StoreError> {
    let authenticated = format!("uid:{}", rustix::process::geteuid().as_raw());
    if decided_by == authenticated {
        Ok(())
    } else {
        Err(StoreError::InvalidValue(
            "decision actor is not the authenticated local user".to_owned(),
        ))
    }
}

#[cfg(not(unix))]
fn authenticate_actor(_decided_by: &str) -> Result<(), StoreError> {
    Err(StoreError::InvalidValue(
        "no authenticated local actor on this platform".to_owned(),
    ))
}

/// Reads the display binding of a pending gate: the nonce issued by the
/// coordinator and the time the in-process TUI render path marked it displayed.
fn display_binding(
    connection: &rusqlite::Connection,
    approval: ChatApprovalId,
) -> Result<(Option<String>, Option<i64>), StoreError> {
    connection
        .query_row(
            "SELECT display_nonce, displayed_at_ms FROM chat_approvals WHERE id = ?1",
            [approval.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(StoreError::from_sqlite)
}

/// Verifies that the evidence's nonce is the one issued for this gate and that
/// the trusted TUI render path marked the gate displayed with that same nonce.
/// A draw made outside that path (for example with a `TestBackend`) can produce
/// an evidence value, but its nonce never matches a pending gate here.
fn ensure_gate_displayed(
    connection: &rusqlite::Connection,
    approval: ChatApprovalId,
    evidence_nonce: &str,
) -> Result<(), StoreError> {
    let (issued, displayed_at) = display_binding(connection, approval)?;
    let issued = issued
        .ok_or_else(|| StoreError::InvalidValue("gate has no issued display nonce".to_owned()))?;
    if issued != evidence_nonce {
        return Err(StoreError::InvalidValue(
            "the display nonce does not match this gate".to_owned(),
        ));
    }
    if displayed_at.is_none() {
        return Err(StoreError::InvalidValue(
            "the gate was not displayed by the trusted TUI".to_owned(),
        ));
    }
    Ok(())
}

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

/// Fails unless the approval's session belongs to the flock the caller is
/// acting in. A decision is never accepted across flocks.
fn ensure_same_flock(
    connection: &rusqlite::Connection,
    approval: &ChatApproval,
    flock_id: &str,
) -> Result<(), StoreError> {
    let session = get_session(connection, approval.session_id)?;
    if session.flock_id != flock_id {
        return Err(StoreError::InvalidValue(
            "approval flock differs from caller flock".to_owned(),
        ));
    }
    Ok(())
}

/// A pending gate selected for cancellation.
struct PendingGate {
    approval: ChatApprovalId,
    session: SessionId,
    turn: Option<TurnId>,
}

/// Pending gates selected by the given query, with the data needed to emit the
/// cancellation event and audit record.
fn pending_gates(
    transaction: &rusqlite::Transaction<'_>,
    sql: &str,
    params: &[&dyn rusqlite::ToSql],
) -> Result<Vec<PendingGate>, StoreError> {
    let mut statement = transaction.prepare(sql).map_err(StoreError::from_sqlite)?;
    let rows = statement
        .query_map(params, |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })
        .map_err(StoreError::from_sqlite)?;
    let mut gates = Vec::new();
    for row in rows {
        let (raw_approval, raw_session, raw_turn) = row.map_err(StoreError::from_sqlite)?;
        gates.push(PendingGate {
            approval: parse_approval(&raw_approval)?,
            session: parse_session(&raw_session)?,
            turn: raw_turn.map(|raw| parse_turn(&raw)).transpose()?,
        });
    }
    Ok(gates)
}

/// Cancels pending gates and emits one event and one audit record per gate.
/// The note explains why the human can no longer decide them.
fn cancel_pending_gates(
    transaction: &rusqlite::Transaction<'_>,
    gates: Vec<PendingGate>,
    note: &str,
    now: Timestamp,
) -> Result<u32, StoreError> {
    let mut count = 0;
    for PendingGate {
        approval,
        session,
        turn,
    } in gates
    {
        let changed = transaction.execute(
            "UPDATE chat_approvals SET state = 'cancelled', decided_at_ms = ?2,
                 decision_note = ?3
             WHERE id = ?1 AND state = 'pending'",
            rusqlite::params![approval.to_string(), ms(now), note],
        )?;
        if changed == 0 {
            continue;
        }
        let seq = next_seq(transaction, session, now)?;
        insert_event(
            transaction,
            sheeps_core::chat::ChatEventId::from_ulid(Ulid::new()),
            session,
            seq,
            "approval.cancelled",
            &serde_json::json!({
                "approval_id": approval.to_string(),
                "turn_id": turn.map(|turn| turn.to_string()),
                "reason": note,
            }),
            now,
        )?;
        append_audit(
            transaction,
            format!("aud_{}", Ulid::new()),
            now,
            "system",
            None,
            "approval.cancelled",
            &serde_json::json!({
                "session_id": session.to_string(),
                "approval_id": approval.to_string(),
                "turn_id": turn.map(|turn| turn.to_string()),
                "reason": note,
            }),
        )?;
        refresh_session_state(transaction, session, now)?;
        count += 1;
    }
    Ok(count)
}

/// Cancels the pending gates a turn is waiting on. Called when that turn ends,
/// so a gate never outlives the action window it belongs to.
pub(crate) fn cancel_pending_gates_for_turn(
    transaction: &rusqlite::Transaction<'_>,
    turn: TurnId,
    now: Timestamp,
) -> Result<u32, StoreError> {
    let gates = pending_gates(
        transaction,
        "SELECT id, session_id, turn_id FROM chat_approvals
         WHERE state = 'pending' AND turn_id = ?1",
        &[&turn.to_string()],
    )?;
    cancel_pending_gates(transaction, gates, "turn ended before decision", now)
}

/// Revokes unused `once` and `turn` grants when their authorizing turn closes.
/// Flock grants deliberately survive the turn and are not touched here.
pub(crate) fn revoke_turn_grants(
    transaction: &rusqlite::Transaction<'_>,
    turn: TurnId,
    now: Timestamp,
) -> Result<u32, StoreError> {
    let mut statement = transaction
        .prepare(
            "SELECT id, approval_id, session_id FROM grants
             WHERE turn_id = ?1 AND scope IN ('once', 'turn')
             AND revoked_at_ms IS NULL AND used_at_ms IS NULL",
        )
        .map_err(StoreError::from_sqlite)?;
    let rows = statement
        .query_map([turn.to_string()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .map_err(StoreError::from_sqlite)?;
    let mut grants = Vec::new();
    for row in rows {
        let (raw_grant, raw_approval, raw_session) = row.map_err(StoreError::from_sqlite)?;
        grants.push((
            GrantId::parse(&raw_grant).map_err(|_| StoreError::Corrupt)?,
            parse_approval(&raw_approval)?,
            parse_session(&raw_session)?,
        ));
    }
    drop(statement);

    let mut count = 0;
    for (grant, approval, session) in grants {
        let changed = transaction.execute(
            "UPDATE grants SET revoked_at_ms = ?2
             WHERE id = ?1 AND scope IN ('once', 'turn')
             AND revoked_at_ms IS NULL AND used_at_ms IS NULL",
            rusqlite::params![grant.to_string(), ms(now)],
        )?;
        if changed == 0 {
            continue;
        }
        append_audit(
            transaction,
            format!("aud_{}", Ulid::new()),
            now,
            "system",
            None,
            "grant.revoked_turn_end",
            &serde_json::json!({
                "session_id": session.to_string(),
                "grant_id": grant.to_string(),
                "approval_id": approval.to_string(),
                "turn_id": turn.to_string(),
                "reason": "turn ended",
            }),
        )?;
        count += 1;
    }
    Ok(count)
}

/// Cancels pending gates whose turn is already closed. Covers rows written
/// before the turn-end cancellation existed as well as a crash between the two
/// updates.
pub(crate) fn cancel_orphaned_turn_gates(
    transaction: &rusqlite::Transaction<'_>,
    now: Timestamp,
) -> Result<u32, StoreError> {
    let gates = pending_gates(
        transaction,
        "SELECT id, session_id, turn_id FROM chat_approvals
         WHERE state = 'pending' AND turn_id IS NOT NULL
         AND turn_id IN (
             SELECT id FROM turns
             WHERE state NOT IN ('pending', 'running', 'waiting_human')
         )",
        &[],
    )?;
    cancel_pending_gates(transaction, gates, "turn already closed", now)
}

impl Store {
    /// Records a pending gate request.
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
                approval.command.kind.word(),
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
                "action_kind": approval.command.kind.word(),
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

    /// Approves and issues exactly one single-use grant in the same
    /// transaction. The flock check happens before the decision mutates state.
    pub fn approve_chat_gate(
        &mut self,
        decision: DecideChatApproval,
        flock_id: &str,
    ) -> Result<ChatDecisionOutcome, StoreError> {
        validate_text(&decision.decided_by, "decided_by", 200)?;
        validate_text(flock_id, "flock_id", 128)?;
        // The store authenticates the actor itself: a caller-supplied name is
        // never enough to issue a grant. Only the effective uid of this process
        // can decide, and no placeholder identity is accepted.
        authenticate_actor(&decision.decided_by)?;
        let transaction = self.transaction()?;
        let mut approval = load_approval(&transaction, decision.approval_id)?;
        ensure_same_flock(&transaction, &approval, flock_id)?;
        let grant_id = GrantId::from_ulid(Ulid::new());
        let actor = HumanActor::new(decision.decided_by.clone());
        if !decision.evidence.matches(&approval) {
            return Err(StoreError::InvalidValue(
                "the exact command is not visible".to_owned(),
            ));
        }
        // A proof is accepted only when the nonce it carries was issued for
        // this pending gate and the trusted in-process TUI render path marked
        // the gate displayed with that same nonce. A draw made outside that
        // path cannot manufacture the store-side display record.
        ensure_gate_displayed(&transaction, approval.id, decision.evidence.nonce())?;
        let grant = approval
            .approve(grant_id, decision.scope, &actor, decision.decided_at)
            .map_err(gate_error)?;
        persist_decision(&transaction, &approval)?;
        transaction.execute(
            "INSERT INTO grants(id, flock_id, session_id, approval_id, scope, command_hash,
                 paths_json, issued_by, issued_at_ms, expires_at_ms, revoked_at_ms,
                 used_at_ms, used_turn_id, turn_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, NULL, NULL, NULL, ?11)",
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
                ms(grant.expires_at),
                grant.turn_id.map(|turn| turn.to_string())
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

    /// Denies with an optional reason. No grant is issued.
    pub fn deny_chat_gate(
        &mut self,
        decision: DenyChatApproval,
        flock_id: &str,
    ) -> Result<ChatDecisionOutcome, StoreError> {
        validate_text(&decision.decided_by, "decided_by", 200)?;
        validate_text(flock_id, "flock_id", 128)?;
        // The store authenticates the actor itself: a typed-in name is never
        // enough to deny a gate. Only the effective uid of this process counts.
        authenticate_actor(&decision.decided_by)?;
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
        ensure_same_flock(&transaction, &approval, flock_id)?;
        let actor = HumanActor::new(decision.decided_by.clone());
        if !decision.evidence.matches(&approval) {
            return Err(StoreError::InvalidValue(
                "the exact command is not visible".to_owned(),
            ));
        }
        ensure_gate_displayed(&transaction, approval.id, decision.evidence.nonce())?;
        approval
            .deny(&actor, decision.note.clone(), decision.decided_at)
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

    /// Reads one gate by id.
    pub fn chat_approval(&mut self, approval: ChatApprovalId) -> Result<ChatApproval, StoreError> {
        load_approval(self.connection(), approval)
    }

    /// Pending gates of a session, in request order.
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

    /// Active grants applicable to one specific turn. Mediation must use this
    /// query rather than the broader diagnostics list.
    pub fn active_grants_for_turn(
        &mut self,
        flock_id: &str,
        session: SessionId,
        turn: TurnId,
        now: Timestamp,
    ) -> Result<Vec<Grant>, StoreError> {
        validate_text(flock_id, "flock_id", 128)?;
        // A grant can only be used when the turn belongs to the session and the
        // session belongs to the flock. Without these joins a caller could pass
        // a turn from another session (or a session from another flock) and
        // authorize work in a context the human never saw.
        let sql = format!(
            "SELECT {GRANT_COLUMNS} FROM grants WHERE flock_id = ?1 AND revoked_at_ms IS NULL
             AND used_at_ms IS NULL AND expires_at_ms > ?2
             AND (session_id = ?3 OR scope = 'flock')
             AND (scope = 'flock' OR turn_id = ?4)
             AND EXISTS (
                 SELECT 1 FROM turns t JOIN chat_sessions s ON s.id = t.session_id
                 WHERE t.id = ?4 AND t.session_id = ?3 AND s.flock_id = ?1
                 AND t.state IN ('pending', 'running', 'waiting_human')
             )
             ORDER BY issued_at_ms"
        );
        let mut statement = self
            .connection()
            .prepare(&sql)
            .map_err(StoreError::from_sqlite)?;
        let rows = statement
            .query_map(
                rusqlite::params![flock_id, ms(now), session.to_string(), turn.to_string()],
                map_grant,
            )
            .map_err(StoreError::from_sqlite)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(StoreError::from_sqlite)
    }

    /// Active (unused, unrevoked, unexpired) grants of a session or flock.
    pub fn active_grants(
        &mut self,
        flock_id: &str,
        session: Option<SessionId>,
        now: Timestamp,
    ) -> Result<Vec<Grant>, StoreError> {
        validate_text(flock_id, "flock_id", 128)?;
        let sql = format!(
            "SELECT {GRANT_COLUMNS} FROM grants WHERE flock_id = ?1 AND revoked_at_ms IS NULL
             AND used_at_ms IS NULL AND expires_at_ms > ?2
             AND (?3 IS NULL OR session_id = ?3 OR scope = 'flock')
             AND (scope = 'flock' OR turn_id IN (
                 SELECT id FROM turns WHERE state IN ('pending', 'running', 'waiting_human')
             ))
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

    /// Consumes the first active grant that matches the exact command for one
    /// turn. Returns `None` when there is no match; the atomic update makes a
    /// concurrent double-spend impossible.
    pub fn consume_grant_for(
        &mut self,
        flock_id: &str,
        session: SessionId,
        command: &ActionCommand,
        turn: TurnId,
        now: Timestamp,
    ) -> Result<Option<Grant>, StoreError> {
        validate_text(flock_id, "flock_id", 128)?;
        let hash = command
            .hash()
            .map_err(|_| StoreError::InvalidValue("command hash".to_owned()))?;
        let transaction = self.transaction()?;
        // One conditional UPDATE ... RETURNING both selects and consumes the
        // grant. Turn binding, expiry, revocation and single-use are enforced
        // in the same atomic statement.
        // Bind the turn to the session and the session to the flock in both
        // the selection and the final UPDATE: a grant from another session or
        // flock can never be consumed, even with a turn id the caller knows.
        let sql = format!(
            "UPDATE grants SET used_at_ms = ?3, used_turn_id = ?5
             WHERE id = (
                 SELECT id FROM grants WHERE flock_id = ?1 AND command_hash = ?2
                 AND revoked_at_ms IS NULL AND used_at_ms IS NULL AND expires_at_ms > ?3
                 AND (session_id = ?4 OR scope = 'flock')
                 AND (scope = 'flock' OR turn_id = ?5)
                 AND EXISTS (
                     SELECT 1 FROM turns t
                     JOIN chat_sessions cs ON cs.id = t.session_id
                     WHERE t.id = ?5 AND t.session_id = ?4 AND cs.flock_id = ?1
                     AND t.state IN ('pending', 'running', 'waiting_human')
                 )
                 ORDER BY issued_at_ms LIMIT 1
             )
             AND used_at_ms IS NULL AND revoked_at_ms IS NULL AND expires_at_ms > ?3
             AND (scope = 'flock' OR turn_id = ?5)
             AND EXISTS (
                 SELECT 1 FROM turns t
                 JOIN chat_sessions cs ON cs.id = t.session_id
                 WHERE t.id = ?5 AND t.session_id = ?4 AND cs.flock_id = ?1
                 AND t.state IN ('pending', 'running', 'waiting_human')
             )
             RETURNING {GRANT_COLUMNS}"
        );
        let Some(record) = super::find_optional(
            &transaction,
            &sql,
            &[
                &flock_id.to_string(),
                &hash.to_string(),
                &ms(now),
                &session.to_string(),
                &turn.to_string(),
            ],
            map_grant,
        )?
        else {
            return Ok(None);
        };
        append_audit(
            &transaction,
            format!("aud_{}", Ulid::new()),
            now,
            "system",
            None,
            "grant.consumed",
            &serde_json::json!({
                "session_id": session.to_string(),
                "grant_id": record.id.to_string(),
                "approval_id": record.approval_id.to_string(),
                "turn_id": turn.to_string(),
                "command_hash": hash.to_string(),
            }),
        )?;
        transaction.commit()?;
        Ok(Some(record))
    }

    /// Expires pending gates whose deadline passed. Idempotent.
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

    /// Revokes a grant for future actions.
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

    /// Revokes every non-flock grant bound to a turn when that turn closes.
    /// A `once` or `turn` grant never survives the turn that asked for it;
    /// flock grants are deliberately excluded and stay revocable by a human.
    pub fn revoke_turn_grants(&mut self, turn: TurnId, now: Timestamp) -> Result<u32, StoreError> {
        let transaction = self.transaction()?;
        let sql = format!(
            "SELECT {GRANT_COLUMNS} FROM grants
             WHERE turn_id = ?1 AND scope <> 'flock' AND revoked_at_ms IS NULL"
        );
        let mut statement = transaction.prepare(&sql).map_err(StoreError::from_sqlite)?;
        let rows = statement
            .query_map([turn.to_string()], map_grant)
            .map_err(StoreError::from_sqlite)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(StoreError::from_sqlite)?;
        drop(statement);
        let mut revoked = 0;
        for mut grant in rows {
            if !grant.revoke(now) {
                continue;
            }
            transaction.execute(
                "UPDATE grants SET revoked_at_ms = ?2 WHERE id = ?1",
                rusqlite::params![grant.id.to_string(), ms(now)],
            )?;
            append_audit(
                &transaction,
                format!("aud_{}", Ulid::new()),
                now,
                "system",
                None,
                "grant.revoked_turn_end",
                &serde_json::json!({
                    "grant_id": grant.id.to_string(),
                    "approval_id": grant.approval_id.to_string(),
                    "turn_id": turn.to_string(),
                }),
            )?;
            revoked += 1;
        }
        transaction.commit()?;
        Ok(revoked)
    }

    /// Supersedes pending gates after a policy change.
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

    /// First pending gate of the session, by deadline.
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

    /// Records a refused gate decision without changing the approval or
    /// issuing a grant. The reason is explicit and contains no actor identity.
    pub fn record_chat_decision_refusal(
        &mut self,
        session: SessionId,
        approval: Option<ChatApprovalId>,
        decision: &str,
        reason: &str,
        now: Timestamp,
    ) -> Result<(), StoreError> {
        validate_text(decision, "decision", 32)?;
        validate_text(reason, "reason", 200)?;
        let transaction = self.transaction()?;
        let seq = next_seq(&transaction, session, now)?;
        insert_event(
            &transaction,
            sheeps_core::chat::ChatEventId::from_ulid(Ulid::new()),
            session,
            seq,
            "approval.refused",
            &serde_json::json!({
                "approval_id": approval.map(|approval| approval.to_string()),
                "decision": decision,
                "reason": reason,
            }),
            now,
        )?;
        append_audit(
            &transaction,
            format!("aud_{}", Ulid::new()),
            now,
            "system",
            None,
            "approval.refused",
            &serde_json::json!({
                "session_id": session.to_string(),
                "approval_id": approval.map(|approval| approval.to_string()),
                "decision": decision,
                "reason": reason,
            }),
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// Ensures a display nonce exists for a pending gate. Called by the
    /// coordinator whenever it publishes a view model containing that gate.
    /// The nonce is minted once per pending gate and stays stable across
    /// refreshes, so evidence drawn earlier remains valid until the gate is
    /// decided.
    pub fn issue_gate_display(
        &mut self,
        approval: ChatApprovalId,
        nonce: &str,
    ) -> Result<(), StoreError> {
        validate_text(nonce, "display_nonce", 128)?;
        self.connection()
            .execute(
                "UPDATE chat_approvals SET display_nonce = ?2
                 WHERE id = ?1 AND state = 'pending' AND display_nonce IS NULL",
                rusqlite::params![approval.to_string(), nonce],
            )
            .map_err(StoreError::from_sqlite)?;
        Ok(())
    }

    /// Reads the nonce currently issued for a pending gate, if any. The
    /// coordinator uses this to put the same nonce into the view model on every
    /// refresh instead of minting a new one each time.
    pub fn gate_display_nonce(
        &mut self,
        approval: ChatApprovalId,
    ) -> Result<Option<String>, StoreError> {
        display_binding(self.connection(), approval).map(|(nonce, _)| nonce)
    }

    /// Marks a pending gate as displayed by the trusted in-process TUI render
    /// path. The nonce must be the one the coordinator issued for that gate;
    /// a draw made elsewhere cannot set this flag because only the binary's
    /// render path calls this method with a capability in hand.
    pub fn mark_gate_displayed(
        &mut self,
        approval: ChatApprovalId,
        nonce: &str,
        now: Timestamp,
    ) -> Result<(), StoreError> {
        validate_text(nonce, "display_nonce", 128)?;
        self.connection()
            .execute(
                "UPDATE chat_approvals SET displayed_at_ms = ?3
                 WHERE id = ?1 AND state = 'pending' AND display_nonce = ?2",
                rusqlite::params![approval.to_string(), nonce, ms(now)],
            )
            .map_err(StoreError::from_sqlite)?;
        Ok(())
    }

    /// Records a policy denial without creating a gate.
    pub fn record_chat_policy_denial(
        &mut self,
        session: SessionId,
        command: &ActionCommand,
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
                "action_kind": command.kind.word(),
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
