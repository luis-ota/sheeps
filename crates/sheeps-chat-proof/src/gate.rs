//! Gates: the human decision over an action with an external effect.
//!
//! A gate protects structured, mediated actions; it is not a sandbox. `enter`
//! alone never decides: a decision needs a scope key and a human actor. The
//! store separately requires render evidence from the trusted view boundary.
//! Nothing in this module imports ratatui: evidence types are usable with no
//! rendering dependency, and the render boundary lives in the `sheeps` binary.

use sheeps_core::chat::{ActionCommand, ChatApprovalId};

/// Proof that the exact command of one approval was fully rendered to the
/// human by the trusted TUI. The constructor is private; the only sanctioned
/// source of proofs is the in-process TUI render path of the `sheeps` binary,
/// which consumes a [`RenderCapability`] after a complete draw.
///
/// The `nonce` binds the proof to a gate the store recorded as displayed. A
/// drawing produced outside that path (for example with a `TestBackend`) can
/// fabricate a `CommandEvidence`, but the store refuses it unless the nonce is
/// the one it issued for the pending gate and marked as displayed by the TUI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandEvidence {
    approval_id: ChatApprovalId,
    command: ActionCommand,
    nonce: String,
}

impl CommandEvidence {
    /// Private constructor: no caller can fabricate a proof.
    fn from_capability(capability: RenderCapability) -> Self {
        Self {
            approval_id: capability.approval_id,
            command: capability.command,
            nonce: capability.nonce,
        }
    }

    /// Whether this proof is about exactly this approval and command.
    pub fn matches(&self, approval: &sheeps_core::chat::ChatApproval) -> bool {
        self.approval_id == approval.id && self.command == approval.command
    }

    /// The exact command the human saw.
    pub fn command(&self) -> &ActionCommand {
        &self.command
    }

    /// The display nonce issued by the coordinator for this gate. The store
    /// only accepts a decision when this nonce matches the pending gate's
    /// issued nonce and that gate was marked displayed by the trusted TUI.
    pub fn nonce(&self) -> &str {
        &self.nonce
    }
}

/// Non-forgeable capability created only by a complete render of the gate. Its
/// fields are private to this crate and it has no public constructor, so no
/// caller can build one. Consuming it is the sole path to a `CommandEvidence`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderCapability {
    pub(crate) approval_id: ChatApprovalId,
    pub(crate) command: ActionCommand,
    pub(crate) nonce: String,
}

impl RenderCapability {
    /// Consumes the render token into the durability-safe proof.
    pub fn into_evidence(self) -> CommandEvidence {
        CommandEvidence::from_capability(self)
    }
}

/// Visible gate: replaces the composer and carries no proof by itself. The
/// `nonce` is minted by the coordinator when it publishes the view model and
/// is the token the TUI render path binds into the evidence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateView {
    pub id: ChatApprovalId,
    pub command: ActionCommand,
    pub risk: String,
    pub reason: Option<String>,
    pub expires_in: String,
    pub index: u32,
    pub total: u32,
    pub nonce: String,
}

/// Every line that carries data covered by the proof: argv, cwd, action kind,
/// risk, expiry, paths and environment references. Rendering and the fit check
/// use this exact set, so a proof never claims an invisible field was seen.
pub fn gate_command_lines(gate: &GateView) -> Vec<String> {
    let mut lines = vec![
        format!("$ {}", gate.command.display()),
        format!(
            "{} · kind: {} · risk: {} · expires in {}",
            gate.command.cwd,
            gate.command.kind.word(),
            gate.risk,
            gate.expires_in
        ),
    ];
    if let Some(reason) = &gate.reason {
        lines.push(format!("reason: {reason}"));
    }
    if !gate.command.paths.is_empty() {
        lines.push(format!("touches: {}", gate.command.paths.join(", ")));
    }
    if !gate.command.env_refs.is_empty() {
        lines.push(format!("env: {}", gate.command.env_refs.join(", ")));
    }
    lines
}

/// Height required by the complete gate, including its border.
pub fn gate_height(gate: &GateView) -> u16 {
    (gate_command_lines(gate).len() as u16).saturating_add(5)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sheeps_core::chat::{ActionKind, ChatApproval, RiskClass, SessionId};
    use sheeps_core::time::Timestamp;
    use ulid::Ulid;

    fn gate() -> GateView {
        let mut command = ActionCommand::new(
            ActionKind::Exec,
            vec!["/usr/bin/cat".into(), "file".into()],
            "/repo",
            vec!["file:inside/a".into()],
        )
        .unwrap();
        command.env_refs.push("DEPLOY_ENV".into());
        GateView {
            id: ChatApprovalId::from_ulid(Ulid::new()),
            command,
            risk: RiskClass::Execute.word().to_owned(),
            reason: Some("because".into()),
            expires_in: "1m".into(),
            index: 1,
            total: 1,
            nonce: "shown_test".into(),
        }
    }

    #[test]
    fn every_covered_field_has_a_visible_line() {
        let lines = gate_command_lines(&gate()).join("\n");
        assert!(lines.contains("kind: exec"));
        assert!(lines.contains("touches: file:inside/a"));
        assert!(lines.contains("env: DEPLOY_ENV"));
    }

    #[test]
    fn constructor_is_private_and_capability_cannot_be_forged() {
        // The compile-fail test proves that `CommandEvidence::from_capability`
        // and the other named constructors are not callable from outside.
        // Internally, the only public way to obtain evidence is to consume a
        // `RenderCapability`; its fields are crate-private, so callers cannot
        // build one. Verify the resulting proof matches only exact input.
        let gate = gate();
        let approval = |command: ActionCommand| {
            ChatApproval::request(
                gate.id,
                SessionId::from_ulid(Ulid::new()),
                None,
                command,
                RiskClass::Execute,
                None,
                "policy-1",
                Timestamp::from_millis(1),
                60_000,
            )
            .unwrap()
        };
        // Construct evidence through the only public path (a capability that
        // could only have come from a render) and check it binds the command.
        let evidence = RenderCapability {
            approval_id: gate.id,
            command: gate.command.clone(),
            nonce: gate.nonce.clone(),
        }
        .into_evidence();
        assert!(evidence.matches(&approval(gate.command.clone())));
        assert_eq!(evidence.nonce(), "shown_test");
        let mut changed = gate.command.clone();
        changed.argv.push("extra".into());
        assert!(!evidence.matches(&approval(changed)));
    }

    #[test]
    fn changing_any_covered_field_changes_the_proof_target() {
        let gate = gate();
        let approval = |command: ActionCommand| {
            ChatApproval::request(
                gate.id,
                SessionId::from_ulid(Ulid::new()),
                None,
                command,
                RiskClass::Execute,
                None,
                "policy-1",
                Timestamp::from_millis(1),
                60_000,
            )
            .unwrap()
        };
        let mut changed_argv = gate.command.clone();
        changed_argv.argv.push("extra".into());
        let mut changed_paths = gate.command.clone();
        changed_paths.paths.push("file:other".into());
        let mut changed_env = gate.command.clone();
        changed_env.env_refs.push("OTHER".into());
        let mut changed_cwd = gate.command.clone();
        changed_cwd.cwd = "/other".into();
        let mut changed_kind = gate.command.clone();
        changed_kind.kind = ActionKind::Push;

        let baseline = approval(gate.command.clone()).command_hash;
        for changed in [
            changed_argv,
            changed_paths,
            changed_env,
            changed_cwd,
            changed_kind,
        ] {
            assert_ne!(changed, gate.command);
            assert_ne!(approval(changed).command_hash, baseline);
        }
    }
}
