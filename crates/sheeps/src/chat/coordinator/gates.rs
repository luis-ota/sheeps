//! Gates: human decisions with a typed proof.
//!
//! Action mediation remains intentionally disabled until a separate audit
//! certifies the path. A gate is decided only when its exact command was
//! proven visible and the effective uid is available.

use sheeps_chat_proof::CommandEvidence;
use sheeps_core::chat::{ActionCommand, ChatApproval, ChatApprovalId, DecisionKey, FenceVerdict};
use sheeps_store::chat_model::{DecideChatApproval, DenyChatApproval};

use super::ChatCoordinator;

impl ChatCoordinator {
    /// Decides only the gate whose exact command was proven visible.
    pub fn decide(&mut self, key: DecisionKey, evidence: &CommandEvidence) -> Result<(), String> {
        let policy_check_at = self.now();
        if !self.ensure_action_policy_current(policy_check_at)? {
            return Err("action policy changed; pending gates were superseded".to_owned());
        }
        let Some(gate) = self
            .store
            .visible_chat_gate(self.session)
            .map_err(|error| format!("gate: {error}"))?
        else {
            return Err("no gate pending".to_owned());
        };
        if !evidence.matches(&gate) {
            return Err("gate changed; review the command before deciding".to_owned());
        }
        let actor = match self.actor() {
            Ok(actor) => actor.to_owned(),
            Err(reason) => {
                let decision = if key.scope().is_some() {
                    "approve"
                } else {
                    "deny"
                };
                self.store
                    .record_chat_decision_refusal(
                        self.session,
                        Some(gate.id),
                        decision,
                        reason,
                        self.now(),
                    )
                    .map_err(|error| format!("record decision refusal: {error}"))?;
                return Err(format!("decision refused: {reason}"));
            }
        };
        let now = self.now();
        match key.scope() {
            Some(scope) => {
                self.store
                    .approve_chat_gate(
                        DecideChatApproval {
                            approval_id: gate.id,
                            scope,
                            decided_by: actor.clone(),
                            evidence: evidence.clone(),
                            note: None,
                            decided_at: now,
                        },
                        &self.flock_id,
                    )
                    .map_err(|error| format!("approve: {error}"))?;
                self.system_message(&format!("approved {} by you", scope.word()), gate.turn_id)?;
            }
            None => {
                self.store
                    .deny_chat_gate(
                        DenyChatApproval {
                            approval_id: gate.id,
                            decided_by: actor.clone(),
                            evidence: evidence.clone(),
                            note: None,
                            decided_at: now,
                        },
                        &self.flock_id,
                    )
                    .map_err(|error| format!("deny: {error}"))?;
                self.system_message("denied by you", gate.turn_id)?;
            }
        }
        // The decision removes the barrier; the queue resumes on this tick.
        self.tick()
    }

    /// Marks a gate as displayed by the trusted in-process TUI render path.
    /// Only the binary's draw path calls this, with the same nonce the
    /// coordinator issued for the gate; the store refuses evidence for a gate
    /// that was not marked this way.
    pub fn mark_gate_displayed(
        &mut self,
        approval_id: ChatApprovalId,
        nonce: &str,
    ) -> Result<(), String> {
        self.store
            .mark_gate_displayed(approval_id, nonce, self.now())
            .map_err(|error| format!("mark gate displayed: {error}"))
    }

    /// Pending gates, typed for the view model.
    pub fn visible_gate(&mut self) -> Result<Option<ChatApproval>, String> {
        self.store
            .visible_chat_gate(self.session)
            .map_err(|error| format!("gate: {error}"))
    }

    /// Gate by id, for diagnostics.
    pub fn gate(&mut self, id: ChatApprovalId) -> Result<ChatApproval, String> {
        self.store
            .chat_approval(id)
            .map_err(|error| format!("gate: {error}"))
    }

    /// Fence verdict for one command, used by diagnostics.
    pub fn fence_verdict(&self, command: &ActionCommand) -> FenceVerdict {
        self.fence.check(command)
    }
}
