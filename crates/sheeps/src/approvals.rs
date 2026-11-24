//! Regras puras de approvals: payload exato, expiração, replay e risco.

use crate::{
    error::{AppError, ErrorCode},
    model::{Approval, ApprovalDraft, ApprovalStatus, Bot, Run, new_id},
    util::hash_json,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalScope {
    Once,
    Run,
}

pub fn create(
    run: &Run,
    bot: &Bot,
    draft: ApprovalDraft,
    requester: &str,
    policy_version: &str,
    ttl_ms: u64,
    now: u64,
) -> Result<Approval, AppError> {
    if draft.reason.trim().is_empty() || draft.impact.trim().is_empty() {
        return Err(AppError::new(
            ErrorCode::InvalidConfig,
            "gate exige motivo e impacto não vazios",
        ));
    }
    let payload_hash = hash_json(&draft.payload)?;
    Ok(Approval {
        id: new_id(),
        run_id: run.id.clone(),
        bot_id: bot.id.clone(),
        machine_id: run.machine_id.clone(),
        pasture_id: bot.pasture_id.clone(),
        requester: requester.to_owned(),
        approver_identity: None,
        action: draft.action,
        arguments: draft.arguments,
        destination: draft.destination,
        payload: draft.payload,
        payload_hash,
        policy_version: policy_version.to_owned(),
        reason: draft.reason,
        impact: draft.impact,
        artifacts: draft.artifacts,
        created_at_ms: now,
        expires_at_ms: now.saturating_add(ttl_ms),
        decided_at_ms: None,
        status: ApprovalStatus::Pending,
        consumed: false,
        receipt: None,
    })
}

pub fn approve(
    approval: &mut Approval,
    scope: ApprovalScope,
    identity: &str,
    now: u64,
) -> Result<(), AppError> {
    ensure_pending(approval, now)?;
    if approval.requester == identity {
        return Err(AppError::policy(
            "um agente não pode aprovar o próprio gate",
        ));
    }
    if scope == ApprovalScope::Run && approval.action.is_high_risk() {
        return Err(AppError::policy(
            "ação de alto risco só pode ser aprovada uma vez",
        ));
    }
    approval.approver_identity = Some(identity.to_owned());
    approval.decided_at_ms = Some(now);
    approval.status = match scope {
        ApprovalScope::Once => ApprovalStatus::ApprovedOnce,
        ApprovalScope::Run => ApprovalStatus::ApprovedRun,
    };
    Ok(())
}

pub fn deny(
    approval: &mut Approval,
    identity: &str,
    reason: &str,
    now: u64,
) -> Result<(), AppError> {
    ensure_pending(approval, now)?;
    if reason.trim().is_empty() {
        return Err(AppError::usage("motivo da negativa não pode ser vazio"));
    }
    approval.approver_identity = Some(identity.to_owned());
    approval.decided_at_ms = Some(now);
    approval.status = ApprovalStatus::Denied;
    approval.receipt = Some(serde_json::json!({ "reason": reason }));
    Ok(())
}

pub fn expire(approval: &mut Approval, now: u64) -> bool {
    if approval.status == ApprovalStatus::Pending && now >= approval.expires_at_ms {
        approval.status = ApprovalStatus::Expired;
        approval.decided_at_ms = Some(now);
        true
    } else {
        false
    }
}

/// Valida uma aprovação contra o efeito exato que será executado.
pub fn authorize(
    approval: &Approval,
    run_id: &str,
    expected_payload_hash: &str,
    now: u64,
) -> Result<(), AppError> {
    ensure_pending_or_approved(approval, now)?;
    if approval.run_id != run_id {
        return Err(AppError::new(
            ErrorCode::ApprovalReplay,
            "gate pertence a outro run",
        ));
    }
    if approval.payload_hash != expected_payload_hash {
        return Err(AppError::new(
            ErrorCode::ApprovalReplay,
            "payload mudou desde a aprovação",
        ));
    }
    if approval.consumed {
        return Err(AppError::new(
            ErrorCode::ApprovalReplay,
            "gate de uso único já foi consumido",
        ));
    }
    Ok(())
}

/// Consome o gate imediatamente antes do efeito, na mesma transação que
/// coloca a outbox em `active`.
pub fn consume(approval: &mut Approval, receipt: serde_json::Value, now: u64) {
    if approval.status == ApprovalStatus::ApprovedOnce {
        approval.consumed = true;
    }
    approval.receipt = Some(receipt);
    approval.decided_at_ms = Some(now);
}

fn ensure_pending(approval: &Approval, now: u64) -> Result<(), AppError> {
    if approval.status != ApprovalStatus::Pending {
        return Err(AppError::new(
            ErrorCode::ApprovalReplay,
            "gate já foi decidido",
        ));
    }
    ensure_not_expired(approval, now)
}

fn ensure_pending_or_approved(approval: &Approval, now: u64) -> Result<(), AppError> {
    ensure_not_expired(approval, now)?;
    match approval.status {
        ApprovalStatus::Pending
        | ApprovalStatus::ApprovedOnce
        | ApprovalStatus::ApprovedRun => Ok(()),
        _ => Err(AppError::new(
            ErrorCode::ApprovalReplay,
            "gate não está aprovado",
        )),
    }
}

fn ensure_not_expired(approval: &Approval, now: u64) -> Result<(), AppError> {
    if now >= approval.expires_at_ms {
        Err(AppError::new(
            ErrorCode::ApprovalExpired,
            "gate expirou",
        ))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Bot, ExternalAction, FenceProfile, Run, RunStatus};

    fn fixture() -> (Run, Bot, Approval) {
        let bot = Bot {
            id: "bot".to_owned(),
            name: "fix".to_owned(),
            template: "fixer".to_owned(),
            template_version: "0.1.0".to_owned(),
            pasture_id: "pasture".to_owned(),
            machine_id: "local".to_owned(),
            fence: FenceProfile::Write,
            argv: vec!["opencode".to_owned()],
            instructions: String::new(),
            parent_bot_id: None,
            depth: 0,
            created_at_ms: 1,
            archived: false,
        };
        let run = Run {
            id: "run".to_owned(),
            bot_id: bot.id.clone(),
            task: "fix".to_owned(),
            parent_run_id: None,
            attempt: 1,
            desired: RunStatus::Running,
            observed: RunStatus::Running,
            machine_id: bot.machine_id.clone(),
            terminal: None,
            spec_hash: "spec".to_owned(),
            policy_hash: "policy".to_owned(),
            config_hash: "config".to_owned(),
            idempotency_key: "key".to_owned(),
            created_at_ms: 1,
            updated_at_ms: 1,
            finished_at_ms: None,
            exit_code: None,
            error: None,
            next_action: None,
        };
        let draft = ApprovalDraft {
            action: ExternalAction::GitPush,
            arguments: vec!["push".to_owned(), "origin".to_owned(), "fix".to_owned()],
            destination: "origin".to_owned(),
            payload: serde_json::json!({"branch": "fix"}),
            reason: "testes passaram".to_owned(),
            impact: "publica branch".to_owned(),
            artifacts: vec!["diff.patch".to_owned()],
        };
        let approval = create(&run, &bot, draft, "bot", "v1", 100, 10).unwrap();
        (run, bot, approval)
    }

    #[test]
    fn aprovacao_uma_vez_e_consumida() {
        let (run, _, mut approval) = fixture();
        approve(&mut approval, ApprovalScope::Once, "uid:1000", 20).unwrap();
        authorize(&approval, &run.id, &approval.payload_hash, 21).unwrap();
        consume(&mut approval, serde_json::json!({"ok": true}), 22);
        assert!(authorize(&approval, &run.id, &approval.payload_hash, 23).is_err());
    }

    #[test]
    fn aprovacao_por_run_nao_vale_para_outro_run() {
        let (run, _, mut approval) = fixture();
        approve(&mut approval, ApprovalScope::Run, "uid:1000", 20).unwrap();
        authorize(&approval, &run.id, &approval.payload_hash, 21).unwrap();
        assert!(authorize(&approval, "outro", &approval.payload_hash, 21).is_err());
    }

    #[test]
    fn payload_alterado_invalida_aprovacao() {
        let (run, _, mut approval) = fixture();
        approve(&mut approval, ApprovalScope::Once, "uid:1000", 20).unwrap();
        assert!(authorize(&approval, &run.id, "outro-hash", 21).is_err());
    }

    #[test]
    fn alto_risco_nao_aceita_run() {
        let (_, _, mut approval) = fixture();
        assert!(approve(&mut approval, ApprovalScope::Run, "uid:1000", 20).is_err());
        assert_eq!(approval.status, ApprovalStatus::Pending);
    }

    #[test]
    fn expiracao_e_replay_sao_rejeitados() {
        let (run, _, mut approval) = fixture();
        assert!(expire(&mut approval, 110));
        assert_eq!(approval.status, ApprovalStatus::Expired);
        assert!(approve(&mut approval, ApprovalScope::Once, "uid:1000", 111).is_err());
        assert!(authorize(&approval, &run.id, &approval.payload_hash, 111).is_err());
    }

    #[test]
    fn agente_nao_aprova_a_si_mesmo() {
        let (_, _, mut approval) = fixture();
        assert!(approve(&mut approval, ApprovalScope::Once, "bot", 20).is_err());
    }
}
