//! Gates: policy evaluation and human decisions with a typed proof.
//!
//! Risk and action family are derived from argv, with the adapter's declared
//! value acting as a floor. A grant is consumed before the action is allowed,
//! so approving is a real one-shot barrier.

use sheeps_core::chat::policy::{derive_action_kind, derive_risk};
use sheeps_core::chat::{
    ActionCommand, AdapterSupport, AllowReason, ChatApproval, ChatApprovalId, CommandEvidence,
    DecisionKey, FenceVerdict, PolicyOutcome, RiskClass,
};
use sheeps_store::chat_model::{DecideChatApproval, DenyChatApproval, NewChatApproval};

use super::{ActionGate, ChatCoordinator, GATE_TTL_MS};

impl ChatCoordinator {
    pub(crate) fn collect_requested_actions(&mut self) -> Result<(), String> {
        let actions = self.adapter.take_requested_actions();
        for action in actions {
            let _ = self.request_action(action.command, action.risk)?;
        }
        Ok(())
    }

    /// Evaluates one structured action and creates a gate when policy demands.
    pub fn request_action(
        &mut self,
        mut command: ActionCommand,
        risk: RiskClass,
    ) -> Result<ActionGate, String> {
        let now = self.now();
        // The declared family and risk are a floor; argv can only raise them.
        command.kind = derive_action_kind(&command.argv, command.kind);
        let risk = derive_risk(&command.argv, risk);
        let open_turn = self
            .store
            .running_chat_turn(self.session)
            .map_err(|error| format!("turn: {error}"))?;
        let grants = match &open_turn {
            Some(turn) => self
                .store
                .active_grants(&self.flock_id, Some(self.session), now)
                .map_err(|error| format!("grants: {error}"))?
                .into_iter()
                // A `turn` grant authorizes nothing outside the turn that asked
                // for the action, even before the store sees the consumption.
                .filter(|grant| grant.is_available_for(turn.id, now))
                .collect(),
            // Without an open turn there is nothing to attach a consumed grant
            // to, so grants cannot authorize anything.
            None => Vec::new(),
        };
        let context = sheeps_core::chat::policy::Evaluation {
            adapter: AdapterSupport::from_manifest(&self.metrics_manifest, command.kind),
            fence: self.fence.check(&command),
            grants: &grants,
        };
        let outcome =
            sheeps_core::chat::policy::evaluate(&command, risk, &context, &self.policy, now);
        match outcome {
            PolicyOutcome::Deny { reason } => {
                self.record_denial(&command, risk, reason, now)?;
                Ok(ActionGate::Denied(reason))
            }
            PolicyOutcome::Allow { reason } => {
                if reason == AllowReason::GrantUsed {
                    let Some(turn) = open_turn else {
                        return self.deny_without_turn(&command, risk, now);
                    };
                    let consumed = self
                        .store
                        .consume_grant_for(&self.flock_id, self.session, &command, turn.id, now)
                        .map_err(|error| format!("grant: {error}"))?;
                    if consumed.is_none() {
                        return self.deny_without_turn(&command, risk, now);
                    }
                }
                self.system_message(
                    &format!("action allowed by policy: {}", reason.word()),
                    None,
                )?;
                Ok(ActionGate::Allowed(reason))
            }
            PolicyOutcome::Gate { risk } => {
                let approval_id = self
                    .ids
                    .chat_approval_id()
                    .map_err(|_| "id generation failed".to_owned())?;
                let approval = ChatApproval::request(
                    approval_id,
                    self.session,
                    open_turn.map(|turn| turn.id),
                    command,
                    risk,
                    None,
                    &self.policy.version,
                    now,
                    GATE_TTL_MS,
                )
                .map_err(|error| format!("gate request: {error}"))?;
                self.store
                    .request_chat_approval(
                        NewChatApproval {
                            approval,
                            flock_id: self.flock_id.clone(),
                        },
                        now,
                    )
                    .map_err(|error| format!("request approval: {error}"))?;
                Ok(ActionGate::Gated(approval_id))
            }
        }
    }

    fn deny_without_turn(
        &mut self,
        command: &ActionCommand,
        risk: RiskClass,
        now: sheeps_core::time::Timestamp,
    ) -> Result<ActionGate, String> {
        self.record_denial(command, risk, "grant_unavailable", now)?;
        Ok(ActionGate::Denied("grant_unavailable"))
    }

    fn record_denial(
        &mut self,
        command: &ActionCommand,
        risk: RiskClass,
        reason: &str,
        now: sheeps_core::time::Timestamp,
    ) -> Result<(), String> {
        self.store
            .record_chat_policy_denial(
                self.session,
                command,
                risk,
                reason,
                &self.policy.version,
                now,
            )
            .map_err(|error| format!("audit: {error}"))?;
        self.system_message(&format!("action denied by policy: {reason}"), None)
    }

    /// Decides only the gate whose exact command was proven visible.
    pub fn decide(&mut self, key: DecisionKey, evidence: &CommandEvidence) -> Result<(), String> {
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
        let now = self.now();
        match key.scope() {
            Some(scope) => {
                self.store
                    .approve_chat_gate(
                        DecideChatApproval {
                            approval_id: gate.id,
                            scope,
                            decided_by: self.actor.clone(),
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
                            decided_by: self.actor.clone(),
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
