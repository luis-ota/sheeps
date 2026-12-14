//! Dispatch: claim one item, record the turn, write through the adapter and
//! record the receipt.
//!
//! After a claim there is no path that leaves the item stuck in `dispatching`:
//! every failure calls `fail` (definitive) or `unknown` (unprovable) before
//! returning.

use sheeps_core::chat::{
    AdapterErrorClass, DeliveryEnvelope, DeliveryReceipt, EnsureTerminalRequest, QueueItemId,
    TerminalBinding, Turn, TurnId,
};
use sheeps_core::time::Timestamp;
use sheeps_store::chat_model::{ChatConnection, ChatSessionRecord};
use ulid::Ulid;

use super::{ACK_TIMEOUT_MS, ChatCoordinator, MAX_INFLIGHT_PER_FLOCK};

impl ChatCoordinator {
    pub(crate) fn dispatch(&mut self, now: Timestamp) -> Result<(), String> {
        let sessions = self
            .store
            .list_chat_sessions(&self.flock_id)
            .map_err(|error| format!("sessions: {error}"))?;
        let mut sends = 0_usize;
        for session in sessions {
            if sends >= MAX_INFLIGHT_PER_FLOCK {
                break;
            }
            let previous = self.session;
            self.session = session.id;
            let result = self.dispatch_one(&session, now);
            self.session = previous;
            if result? {
                sends += 1;
            }
        }
        Ok(())
    }

    /// Resolves a claimed item when the coordinator cannot continue. A failure
    /// here is reported but never leaves the item in flight silently.
    fn abort_claimed(
        &mut self,
        item: QueueItemId,
        class: &str,
        now: Timestamp,
    ) -> Result<(), String> {
        self.store
            .fail_chat_item(item, class, now)
            .map(|_| ())
            .map_err(|error| format!("fail item after {class}: {error}"))
    }

    fn dispatch_one(
        &mut self,
        session: &ChatSessionRecord,
        now: Timestamp,
    ) -> Result<bool, String> {
        let Some(item) = self
            .store
            .claim_chat_item(session.id, now)
            .map_err(|error| format!("claim: {error}"))?
        else {
            return Ok(false);
        };
        if let Some(reason) = self.incompatible_generation.clone() {
            self.abort_claimed(item.id, "incompatible_generation", now)?;
            self.notice = Some(reason.clone());
            self.system_message(&format!("dispatch refused: {reason}"), None)?;
            return Ok(false);
        }
        let message = match self.store.chat_message_at_seq(session.id, item.seq) {
            Ok(message) => message,
            Err(error) => {
                self.abort_claimed(item.id, "message_lookup", now)?;
                return Err(format!("message: {error}"));
            }
        };
        let Some(request_message_id) = message else {
            self.abort_claimed(item.id, "missing_message", now)?;
            return Ok(false);
        };
        let previous_binding: Option<TerminalBinding> = session
            .terminal_binding
            .as_ref()
            .and_then(|value| serde_json::from_value(value.clone()).ok());
        let requested_generation = previous_binding
            .as_ref()
            .map(|binding| binding.generation.max(1))
            .unwrap_or(1);
        let binding = match self.adapter.ensure_terminal(EnsureTerminalRequest {
            session_id: session.id,
            bot_id: session.bot_id.clone(),
            sheep_bot_id: session.sheep_bot_id,
            flock_id: self.flock_id.clone(),
            generation: requested_generation,
            argv: self.command.clone(),
            cwd: self.cwd.display().to_string(),
        }) {
            Ok(binding) => binding,
            Err(error) => {
                let class = format!("{:?}", error.class).to_ascii_lowercase();
                self.abort_claimed(item.id, &class, now)?;
                let connection = match error.class {
                    AdapterErrorClass::TerminalLost | AdapterErrorClass::Transport => {
                        ChatConnection::Disconnected
                    }
                    _ => ChatConnection::Unknown,
                };
                let _ = self.store.set_chat_connection(session.id, connection, now);
                self.notice = Some(format!("terminal unavailable: {}", error.message));
                self.system_message(&format!("delivery failed: {class}"), None)?;
                return Ok(false);
            }
        };
        let generation = match &previous_binding {
            Some(previous) if previous.terminal_id != binding.terminal_id => {
                previous.generation.saturating_add(1)
            }
            Some(previous) => previous.generation.max(1),
            None => 1,
        };
        let binding = TerminalBinding {
            generation,
            ..binding
        };
        if let Err(error) = self.store.set_chat_binding(
            session.id,
            Some(&binding),
            generation,
            ChatConnection::Ok,
            now,
        ) {
            self.abort_claimed(item.id, "binding", now)?;
            return Err(format!("binding: {error}"));
        }
        let turn_id: TurnId = match self.ids.turn_id() {
            Ok(turn_id) => turn_id,
            Err(_) => {
                self.abort_claimed(item.id, "id_generation", now)?;
                return Err("id generation failed".to_owned());
            }
        };
        let nonce = format!("n_{}", Ulid::new());
        let deadline = Timestamp::from_millis(now.as_millis().saturating_add(ACK_TIMEOUT_MS));
        let turn = Turn::pending(
            turn_id,
            session.id,
            request_message_id,
            item.id,
            item.dispatch_attempts.max(1),
            nonce.clone(),
            now,
        );
        if let Err(error) = self
            .store
            .record_chat_dispatch(item.id, turn, deadline, now)
        {
            self.abort_claimed(item.id, "dispatch_record", now)?;
            return Err(format!("dispatch: {error}"));
        }
        let envelope = DeliveryEnvelope {
            queue_item_id: item.id,
            nonce,
            text: item.body.clone(),
            turn_id,
            session_id: session.id,
        };
        let receipt = self.adapter.send(&binding, &envelope);
        match receipt {
            DeliveryReceipt::Accepted { evidence } => {
                if let Err(error) = self.store.ack_chat_item(item.id, evidence, now) {
                    self.store
                        .unknown_chat_item(item.id, "ack_record", now)
                        .map_err(|unknown| format!("ack: {error}; unknown: {unknown}"))?;
                    return Err(format!("ack: {error}"));
                }
                self.snapshot_turn_base_ref(session.id);
            }
            DeliveryReceipt::Ambiguous { class } => {
                self.store
                    .unknown_chat_item(item.id, &format!("{class:?}"), now)
                    .map_err(|error| format!("unknown: {error}"))?;
                self.system_message(
                    "delivery unknown: the adapter did not confirm the start",
                    Some(turn_id),
                )?;
            }
            DeliveryReceipt::Rejected { class } => {
                self.store
                    .fail_chat_item(item.id, &format!("{class:?}"), now)
                    .map_err(|error| format!("fail: {error}"))?;
                self.system_message("delivery failed before acceptance", Some(turn_id))?;
            }
        }
        Ok(true)
    }
}
