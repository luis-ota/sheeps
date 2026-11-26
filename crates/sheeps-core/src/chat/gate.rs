//! Gates: the human decision over an action with an external effect.
//!
//! A gate protects structured, mediated actions; it is not a sandbox. `enter`
//! alone never decides: a decision needs a scope key, and only after the exact
//! command was fully shown to the human. That fact is a typed proof
//! ([`CommandEvidence`]), not a boolean anyone can pass.

use serde::{Deserialize, Serialize};

use crate::chat::ids::{ChatApprovalId, GrantId, SessionId, TurnId};
use crate::error::{DomainError, DomainResult};
use crate::hash::ContentHash;
use crate::time::Timestamp;

/// Family of the requested action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionKind {
    /// `git push` and equivalents.
    Push,
    /// Command execution outside the allowlist.
    Exec,
    /// Package or release publication.
    Publish,
    /// Deployment to an environment.
    Deploy,
    /// Destructive removal.
    Delete,
    /// Permission change.
    Grant,
    /// Another action declared by the adapter.
    Other,
}

impl ActionKind {
    /// Canonical stored word; also the serde representation.
    pub const fn word(self) -> &'static str {
        match self {
            Self::Push => "push",
            Self::Exec => "exec",
            Self::Publish => "publish",
            Self::Deploy => "deploy",
            Self::Delete => "delete",
            Self::Grant => "grant",
            Self::Other => "other",
        }
    }

    /// Parses the canonical stored word.
    pub fn from_word(raw: &str) -> Option<Self> {
        match raw {
            "push" => Some(Self::Push),
            "exec" => Some(Self::Exec),
            "publish" => Some(Self::Publish),
            "deploy" => Some(Self::Deploy),
            "delete" => Some(Self::Delete),
            "grant" => Some(Self::Grant),
            "other" => Some(Self::Other),
            _ => None,
        }
    }

    /// Destructive actions never receive a reusable rule.
    pub const fn is_always_gated(self) -> bool {
        matches!(
            self,
            Self::Push | Self::Publish | Self::Deploy | Self::Delete | Self::Grant
        )
    }
}

/// Risk class evaluated by the policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskClass {
    /// Read inside the pasture.
    Read,
    /// Write inside the declared scope.
    Write,
    /// Network.
    Network,
    /// Execution of a non-allowlisted command.
    Execute,
    /// Destructive, never reusable.
    Destructive,
}

impl RiskClass {
    /// Canonical stored word; also the serde representation.
    pub const fn word(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::Network => "network",
            Self::Execute => "execute",
            Self::Destructive => "destructive",
        }
    }

    /// Parses the canonical stored word.
    pub fn from_word(raw: &str) -> Option<Self> {
        match raw {
            "read" => Some(Self::Read),
            "write" => Some(Self::Write),
            "network" => Some(Self::Network),
            "execute" => Some(Self::Execute),
            "destructive" => Some(Self::Destructive),
            _ => None,
        }
    }
}

/// Canonical command: any change invalidates a grant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionCommand {
    /// Declared family.
    pub kind: ActionKind,
    /// Exact argv, never a shell string.
    pub argv: Vec<String>,
    /// Working directory.
    pub cwd: String,
    /// Affected paths.
    pub paths: Vec<String>,
    /// Environment references, never values.
    pub env_refs: Vec<String>,
}

impl ActionCommand {
    /// Validates and creates. `argv` is never empty and never contains NUL.
    pub fn new(
        kind: ActionKind,
        argv: Vec<String>,
        cwd: impl Into<String>,
        paths: Vec<String>,
    ) -> DomainResult<Self> {
        let cwd = cwd.into();
        if argv.is_empty() || argv.iter().any(|arg| arg.is_empty() || arg.contains('\0')) {
            return Err(DomainError::invalid_value("argv"));
        }
        if cwd.is_empty() || cwd.contains('\0') {
            return Err(DomainError::invalid_value("cwd"));
        }
        if paths
            .iter()
            .any(|path| path.is_empty() || path.contains('\0'))
        {
            return Err(DomainError::invalid_value("paths"));
        }
        Ok(Self {
            kind,
            argv,
            cwd,
            paths,
            env_refs: Vec::new(),
        })
    }

    /// Displays the exact argument boundaries as JSON; `cwd` is shown apart.
    pub fn display(&self) -> String {
        serde_json::to_string(&self.argv).expect("string arguments serialize as JSON")
    }

    /// Canonical hash of the command, cwd and paths.
    pub fn hash(&self) -> DomainResult<ContentHash> {
        ContentHash::compute_json(self)
    }
}

/// Scope of a decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionScope {
    /// This exact action, this attempt.
    Once,
    /// This family for the current turn.
    Turn,
    /// This family for the flock, at most one hour.
    Flock,
}

impl DecisionScope {
    /// Maximum validity of the issued grant.
    pub const fn max_validity_ms(self) -> u64 {
        match self {
            Self::Once => 10 * 60 * 1000,
            Self::Turn => 60 * 60 * 1000,
            Self::Flock => 60 * 60 * 1000,
        }
    }

    /// Canonical stored word; also the serde representation.
    pub const fn word(self) -> &'static str {
        match self {
            Self::Once => "once",
            Self::Turn => "turn",
            Self::Flock => "flock",
        }
    }

    /// Parses the canonical stored word.
    pub fn from_word(raw: &str) -> Option<Self> {
        match raw {
            "once" => Some(Self::Once),
            "turn" => Some(Self::Turn),
            "flock" => Some(Self::Flock),
            _ => None,
        }
    }
}

/// Gate state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateState {
    /// Waiting for a decision.
    Pending,
    /// Approved with scope and grant.
    Approved,
    /// Denied with an optional reason.
    Denied,
    /// Expired without a decision.
    Expired,
    /// A policy change invalidated the request.
    Superseded,
    /// The turn ended before a decision.
    Cancelled,
}

impl GateState {
    /// Canonical stored word; also the serde representation.
    pub const fn word(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::Denied => "denied",
            Self::Expired => "expired",
            Self::Superseded => "superseded",
            Self::Cancelled => "cancelled",
        }
    }

    /// Parses the canonical stored word.
    pub fn from_word(raw: &str) -> Option<Self> {
        match raw {
            "pending" => Some(Self::Pending),
            "approved" => Some(Self::Approved),
            "denied" => Some(Self::Denied),
            "expired" => Some(Self::Expired),
            "superseded" => Some(Self::Superseded),
            "cancelled" => Some(Self::Cancelled),
            _ => None,
        }
    }
}

/// Proof that the exact command of one approval was fully rendered to the
/// human. It carries the approval identity and the whole [`ActionCommand`]
/// (argv, cwd, paths and env refs); the store cross-checks it against the
/// stored approval before deciding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandEvidence {
    approval_id: ChatApprovalId,
    command: ActionCommand,
}

impl CommandEvidence {
    /// Built only inside the domain after the view attests that it rendered the
    /// complete command. The constructor is crate-private.
    #[cfg(any(test, feature = "chat-view-proof", feature = "test-utils"))]
    pub(crate) fn shown(approval_id: ChatApprovalId, command: ActionCommand) -> Self {
        Self {
            approval_id,
            command,
        }
    }

    /// Production entry point for the chat view crate. It is compiled only when
    /// that crate explicitly enables `chat-view-proof`; default consumers have
    /// no public constructor.
    #[cfg(feature = "chat-view-proof")]
    pub fn shown_by_view(approval_id: ChatApprovalId, command: ActionCommand) -> Self {
        Self::shown(approval_id, command)
    }

    /// Constructor for store integration tests only.
    #[cfg(feature = "test-utils")]
    pub fn for_test(approval_id: ChatApprovalId, command: ActionCommand) -> Self {
        Self::shown(approval_id, command)
    }

    /// Whether this proof is about exactly this approval and command.
    pub fn matches(&self, approval: &ChatApproval) -> bool {
        self.approval_id == approval.id && self.command == approval.command
    }

    /// The exact command the human saw.
    pub fn command(&self) -> &ActionCommand {
        &self.command
    }
}

/// Human decision request. One gate per session is visible; the others wait.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatApproval {
    /// Identity.
    pub id: ChatApprovalId,
    /// Session that asked.
    pub session_id: SessionId,
    /// Turn that asked.
    pub turn_id: Option<TurnId>,
    /// Exact command.
    pub command: ActionCommand,
    /// Command hash.
    pub command_hash: ContentHash,
    /// Evaluated risk.
    pub risk_class: RiskClass,
    /// Reason declared by the sheep.
    pub reason: Option<String>,
    /// Policy version frozen in the request.
    pub policy_version: String,
    /// State.
    pub state: GateState,
    /// Decided scope.
    pub scope: Option<DecisionScope>,
    /// Requested at.
    pub requested_at: Timestamp,
    /// Expires at.
    pub expires_at: Timestamp,
    /// Decided at.
    pub decided_at: Option<Timestamp>,
    /// Who decided (a human).
    pub decided_by: Option<String>,
    /// Decision note, mandatory on deny.
    pub decision_note: Option<String>,
}

impl ChatApproval {
    /// Creates a validated request. The hash is always recomputed from the
    /// command.
    #[allow(clippy::too_many_arguments)]
    pub fn request(
        id: ChatApprovalId,
        session_id: SessionId,
        turn_id: Option<TurnId>,
        command: ActionCommand,
        risk_class: RiskClass,
        reason: Option<String>,
        policy_version: impl Into<String>,
        requested_at: Timestamp,
        ttl_ms: u64,
    ) -> DomainResult<Self> {
        let policy_version = policy_version.into();
        if policy_version.is_empty() {
            return Err(DomainError::invalid_value("policy_version"));
        }
        let expires_at = requested_at
            .checked_add(ttl_ms)
            .ok_or_else(|| DomainError::invalid_value("expires_at"))?;
        Ok(Self {
            id,
            session_id,
            turn_id,
            command_hash: command.hash()?,
            command,
            risk_class,
            reason,
            policy_version,
            state: GateState::Pending,
            scope: None,
            requested_at,
            expires_at,
            decided_at: None,
            decided_by: None,
            decision_note: None,
        })
    }

    /// Whether it can still receive a decision.
    pub fn is_decidable(&self, now: Timestamp) -> bool {
        self.state == GateState::Pending && now < self.expires_at
    }

    /// Decides with scope. Requires a human, visible command and pending
    /// request. `once` and `turn` grants are bound to the turn that asked for
    /// the action; only a `flock` grant may outlive that turn.
    pub fn approve(
        &mut self,
        grant_id: GrantId,
        scope: DecisionScope,
        actor: &HumanActor,
        evidence: &CommandEvidence,
        now: Timestamp,
    ) -> Result<Grant, GateError> {
        self.require_decidable(evidence, actor, now)?;
        if scope != DecisionScope::Once
            && (self.risk_class == RiskClass::Destructive || self.command.kind.is_always_gated())
        {
            return Err(GateError::ReusableScopeForbidden);
        }
        let bound_turn = if scope == DecisionScope::Flock {
            None
        } else {
            Some(self.turn_id.ok_or(GateError::TurnRequired)?)
        };
        let expires_at =
            Timestamp::from_millis(now.as_millis().saturating_add(scope.max_validity_ms()));
        self.state = GateState::Approved;
        self.scope = Some(scope);
        self.decided_at = Some(now);
        self.decided_by = Some(actor.id.clone());
        Ok(Grant {
            id: grant_id,
            approval_id: self.id,
            session_id: self.session_id,
            scope,
            command_hash: self.command_hash,
            paths: self.command.paths.clone(),
            issued_by: actor.id.clone(),
            issued_at: now,
            expires_at: expires_at.min(self.expires_at),
            revoked_at: None,
            turn_id: bound_turn,
            used_at: None,
            used_turn_id: None,
        })
    }

    /// Denies with a reason; never leaves the action executable.
    pub fn deny(
        &mut self,
        actor: &HumanActor,
        reason: Option<String>,
        evidence: &CommandEvidence,
        now: Timestamp,
    ) -> Result<(), GateError> {
        self.require_decidable(evidence, actor, now)?;
        self.state = GateState::Denied;
        self.decided_at = Some(now);
        self.decided_by = Some(actor.id.clone());
        self.decision_note = reason;
        Ok(())
    }

    /// Expires if the deadline passed. Idempotent.
    pub fn expire(&mut self, now: Timestamp) -> bool {
        if self.state == GateState::Pending && now >= self.expires_at {
            self.state = GateState::Expired;
            self.decided_at = Some(self.expires_at);
            self.decision_note = Some("denied by expiry".into());
            return true;
        }
        false
    }

    /// Supersedes because the policy changed.
    pub fn supersede(&mut self, now: Timestamp) -> bool {
        if self.state == GateState::Pending {
            self.state = GateState::Superseded;
            self.decided_at = Some(now);
            return true;
        }
        false
    }

    fn require_decidable(
        &self,
        evidence: &CommandEvidence,
        actor: &HumanActor,
        now: Timestamp,
    ) -> Result<(), GateError> {
        if !evidence.matches(self) {
            return Err(GateError::CommandNotVisible);
        }
        if actor.id.trim().is_empty() {
            return Err(GateError::NotHuman);
        }
        if self.state != GateState::Pending {
            return Err(GateError::AlreadyDecided);
        }
        if now >= self.expires_at {
            return Err(GateError::Expired);
        }
        Ok(())
    }
}

/// Human actor authenticated by the local client, not by a typed name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HumanActor {
    /// OS/client user identity.
    pub id: String,
}

impl HumanActor {
    /// Creates a human actor; empty is rejected at decision time.
    pub fn new(id: impl Into<String>) -> Self {
        Self { id: id.into() }
    }
}

/// Grant issued by a decision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    /// Identity.
    pub id: GrantId,
    /// Approval that originated it.
    pub approval_id: ChatApprovalId,
    /// Request session.
    pub session_id: SessionId,
    /// Scope.
    pub scope: DecisionScope,
    /// Exact hash of the approved command.
    pub command_hash: ContentHash,
    /// Approved paths.
    pub paths: Vec<String>,
    /// Human who issued it.
    pub issued_by: String,
    /// Issued at.
    pub issued_at: Timestamp,
    /// Expiry.
    pub expires_at: Timestamp,
    /// Revocation.
    pub revoked_at: Option<Timestamp>,
    /// Turn the grant is bound to for `once` and `turn` scopes. A flock grant
    /// has no turn binding and is the only reusable scope.
    pub turn_id: Option<TurnId>,
    /// Single consumption instant; a used grant authorizes nothing else.
    pub used_at: Option<Timestamp>,
    /// Turn that consumed the grant, for audit and correlation.
    pub used_turn_id: Option<TurnId>,
}

impl Grant {
    /// A grant only matches the same hash, only before expiry, only while it
    /// has not been consumed and, for `once`/`turn` scope, only in its own turn.
    pub fn matches(&self, command: &ActionCommand, now: Timestamp) -> bool {
        if self.revoked_at.is_some() || self.used_at.is_some() || now >= self.expires_at {
            return false;
        }
        command.hash().is_ok_and(|hash| hash == self.command_hash)
    }

    /// Whether this grant may authorize an action in `turn`.
    pub fn applies_to_turn(&self, turn: TurnId) -> bool {
        self.scope == DecisionScope::Flock || self.turn_id == Some(turn)
    }

    /// Whether the grant has not been consumed, revoked or expired.
    pub fn is_available(&self, now: Timestamp) -> bool {
        self.revoked_at.is_none() && self.used_at.is_none() && now < self.expires_at
    }

    /// Whether the grant can still authorize one execution in `turn`.
    pub fn is_available_for(&self, turn: TurnId, now: Timestamp) -> bool {
        self.is_available(now) && self.applies_to_turn(turn)
    }

    /// Consumes the grant for exactly one turn. Reuse is a replay and fails.
    pub fn consume(&mut self, turn_id: TurnId, now: Timestamp) -> Result<(), GateError> {
        if self.used_at.is_some() {
            return Err(GateError::AlreadyUsed);
        }
        if self.revoked_at.is_some() {
            return Err(GateError::Revoked);
        }
        if !self.applies_to_turn(turn_id) {
            return Err(GateError::WrongTurn);
        }
        if now >= self.expires_at {
            return Err(GateError::Expired);
        }
        self.used_at = Some(now);
        self.used_turn_id = Some(turn_id);
        Ok(())
    }

    /// Immediate revocation for future actions.
    pub fn revoke(&mut self, now: Timestamp) -> bool {
        if self.revoked_at.is_some() {
            return false;
        }
        self.revoked_at = Some(now);
        true
    }
}

/// Gate decision errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateError {
    /// The exact command was not proven visible.
    CommandNotVisible,
    /// A sheep does not decide.
    NotHuman,
    /// A decision already exists.
    AlreadyDecided,
    /// The deadline passed.
    Expired,
    /// This action can only be approved for one attempt.
    ReusableScopeForbidden,
    /// A `once` or `turn` scope needs an approval bound to a turn.
    TurnRequired,
    /// The grant belongs to another turn.
    WrongTurn,
    /// The grant was already consumed by another turn.
    AlreadyUsed,
    /// The grant was revoked.
    Revoked,
}

impl std::fmt::Display for GateError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::CommandNotVisible => "the exact command is not visible",
            Self::NotHuman => "only a human can decide",
            Self::AlreadyDecided => "the gate already has a decision",
            Self::Expired => "the gate expired",
            Self::ReusableScopeForbidden => "this action can only be approved once",
            Self::TurnRequired => "a once or turn scope needs a gate created by a turn",
            Self::WrongTurn => "the grant belongs to another turn",
            Self::AlreadyUsed => "the grant was already consumed",
            Self::Revoked => "the grant was revoked",
        })
    }
}

impl std::error::Error for GateError {}

/// Keys that decide a gate. `enter` is deliberately absent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecisionKey {
    /// Approve once.
    ApproveOnce,
    /// Approve for the turn.
    ApproveTurn,
    /// Approve for the flock.
    ApproveFlock,
    /// Deny.
    Deny,
}

/// Maps only `a`, `t`, `f` and `d`; nothing else decides.
pub const fn decision_key(character: char) -> Option<DecisionKey> {
    match character {
        'a' => Some(DecisionKey::ApproveOnce),
        't' => Some(DecisionKey::ApproveTurn),
        'f' => Some(DecisionKey::ApproveFlock),
        'd' => Some(DecisionKey::Deny),
        _ => None,
    }
}

impl DecisionKey {
    /// Corresponding scope, when the key approves.
    pub const fn scope(self) -> Option<DecisionScope> {
        match self {
            Self::ApproveOnce => Some(DecisionScope::Once),
            Self::ApproveTurn => Some(DecisionScope::Turn),
            Self::ApproveFlock => Some(DecisionScope::Flock),
            Self::Deny => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ulid::Ulid;

    fn command() -> ActionCommand {
        ActionCommand::new(
            ActionKind::Push,
            vec![
                "git".into(),
                "push".into(),
                "origin".into(),
                "fix/retry".into(),
            ],
            "/dev/sheeps",
            vec!["branch:fix/retry".into()],
        )
        .unwrap()
    }

    fn approval() -> ChatApproval {
        ChatApproval::request(
            ChatApprovalId::from_ulid(Ulid::new()),
            SessionId::from_ulid(Ulid::new()),
            Some(TurnId::from_ulid(Ulid::new())),
            command(),
            RiskClass::Network,
            Some("tests passed".into()),
            "policy-1",
            Timestamp::from_millis(1_000),
            10 * 60 * 1000,
        )
        .unwrap()
    }

    fn evidence(gate: &ChatApproval) -> CommandEvidence {
        CommandEvidence::shown(gate.id, gate.command.clone())
    }

    /// A reusable scope is allowed for this family and risk, so the turn
    /// binding is the only thing the test exercises.
    fn turn_command() -> ActionCommand {
        ActionCommand::new(
            ActionKind::Exec,
            vec!["cargo".into(), "test".into()],
            "/dev/sheeps",
            Vec::new(),
        )
        .unwrap()
    }

    #[test]
    fn evidence_constructor_is_not_part_of_the_default_public_api() {
        let source = include_str!("gate.rs");
        assert!(source.contains("pub(crate) fn shown("));
        assert!(!source.contains("\n    pub fn shown("));
        assert!(source.contains("#[cfg(feature = \"chat-view-proof\")]\n    pub fn shown_by_view"));
    }

    #[test]
    fn enter_never_decides() {
        assert_eq!(decision_key('\n'), None);
        assert_eq!(decision_key('\r'), None);
        assert_eq!(decision_key(' '), None);
        assert_eq!(decision_key('a'), Some(DecisionKey::ApproveOnce));
        assert_eq!(decision_key('t'), Some(DecisionKey::ApproveTurn));
        assert_eq!(decision_key('f'), Some(DecisionKey::ApproveFlock));
        assert_eq!(decision_key('d').and_then(|key| key.scope()), None);
    }

    #[test]
    fn decision_requires_proven_visibility_and_human() {
        let human = HumanActor::new("luis");
        let mut gate = approval();
        let mut changed = command();
        changed.argv.push("--force".into());
        let wrong_command = CommandEvidence::shown(gate.id, changed);
        assert_eq!(
            gate.approve(
                GrantId::from_ulid(Ulid::new()),
                DecisionScope::Once,
                &human,
                &wrong_command,
                Timestamp::from_millis(2_000),
            ),
            Err(GateError::CommandNotVisible)
        );
        assert_eq!(
            gate.approve(
                GrantId::from_ulid(Ulid::new()),
                DecisionScope::Once,
                &HumanActor::new(""),
                &evidence(&gate),
                Timestamp::from_millis(2_000),
            ),
            Err(GateError::NotHuman)
        );
        assert!(
            gate.approve(
                GrantId::from_ulid(Ulid::new()),
                DecisionScope::Once,
                &human,
                &evidence(&gate),
                Timestamp::from_millis(2_000),
            )
            .is_ok()
        );
    }

    #[test]
    fn always_gated_actions_cannot_receive_reusable_scopes() {
        let mut gate = approval();
        assert_eq!(
            gate.approve(
                GrantId::from_ulid(Ulid::new()),
                DecisionScope::Flock,
                &HumanActor::new("tester"),
                &evidence(&gate),
                Timestamp::from_millis(2_000),
            ),
            Err(GateError::ReusableScopeForbidden)
        );
        assert_eq!(gate.state, GateState::Pending);
    }

    #[test]
    fn grant_only_matches_same_command() {
        let human = HumanActor::new("luis");
        let mut gate = approval();
        let grant = gate
            .approve(
                GrantId::from_ulid(Ulid::new()),
                DecisionScope::Once,
                &human,
                &evidence(&gate),
                Timestamp::from_millis(2_000),
            )
            .unwrap();
        let now = Timestamp::from_millis(3_000);
        assert!(grant.matches(&command(), now));

        let mut changed = command();
        changed.paths.push("branch:main".into());
        assert!(!grant.matches(&changed, now));
        assert!(!grant.matches(&command(), Timestamp::from_millis(1_000 + 10 * 60 * 1000)));
    }

    #[test]
    fn grant_is_single_use() {
        let human = HumanActor::new("luis");
        let mut gate = approval();
        let mut grant = gate
            .approve(
                GrantId::from_ulid(Ulid::new()),
                DecisionScope::Once,
                &human,
                &evidence(&gate),
                Timestamp::from_millis(2_000),
            )
            .unwrap();
        let turn = grant.turn_id.expect("once grant is bound to its turn");
        let other = TurnId::from_ulid(Ulid::new());
        let now = Timestamp::from_millis(3_000);
        assert!(grant.is_available(now));
        grant.consume(turn, now).unwrap();
        assert_eq!(grant.used_turn_id, Some(turn));
        assert!(!grant.is_available(now));
        assert!(
            !grant.matches(&command(), now),
            "a consumed grant authorizes nothing"
        );
        assert_eq!(grant.consume(other, now), Err(GateError::AlreadyUsed));
    }

    #[test]
    fn once_scope_requires_and_binds_the_approval_turn() {
        let human = HumanActor::new("luis");
        let now = Timestamp::from_millis(2_000);
        let mut unbound = ChatApproval::request(
            ChatApprovalId::from_ulid(Ulid::new()),
            SessionId::from_ulid(Ulid::new()),
            None,
            turn_command(),
            RiskClass::Execute,
            None,
            "policy-1",
            Timestamp::from_millis(1_000),
            10 * 60 * 1000,
        )
        .unwrap();
        let proof = evidence(&unbound);
        assert_eq!(
            unbound.approve(
                GrantId::from_ulid(Ulid::new()),
                DecisionScope::Once,
                &human,
                &proof,
                now,
            ),
            Err(GateError::TurnRequired)
        );
        assert_eq!(unbound.state, GateState::Pending);

        let turn = TurnId::from_ulid(Ulid::new());
        let other = TurnId::from_ulid(Ulid::new());
        let mut bound = ChatApproval::request(
            ChatApprovalId::from_ulid(Ulid::new()),
            SessionId::from_ulid(Ulid::new()),
            Some(turn),
            turn_command(),
            RiskClass::Execute,
            None,
            "policy-1",
            Timestamp::from_millis(1_000),
            10 * 60 * 1000,
        )
        .unwrap();
        let proof = evidence(&bound);
        let mut grant = bound
            .approve(
                GrantId::from_ulid(Ulid::new()),
                DecisionScope::Once,
                &human,
                &proof,
                now,
            )
            .unwrap();
        assert_eq!(grant.turn_id, Some(turn));
        assert!(grant.applies_to_turn(turn));
        assert!(!grant.applies_to_turn(other));
        assert_eq!(grant.consume(other, now), Err(GateError::WrongTurn));
        assert!(grant.is_available(now));
        grant.consume(turn, now).unwrap();
        assert_eq!(grant.used_turn_id, Some(turn));
    }

    #[test]
    fn changing_only_env_refs_invalidates_visibility_evidence() {
        let human = HumanActor::new("luis");
        let mut gate = approval();
        let proof = evidence(&gate);
        let mut changed = gate.command.clone();
        changed.env_refs.push("DEPLOY_ENV".into());
        let changed_proof = CommandEvidence::shown(gate.id, changed);
        assert_eq!(
            gate.approve(
                GrantId::from_ulid(Ulid::new()),
                DecisionScope::Once,
                &human,
                &changed_proof,
                Timestamp::from_millis(2_000),
            ),
            Err(GateError::CommandNotVisible)
        );
        assert!(proof.matches(&gate));
        assert_eq!(gate.state, GateState::Pending);
    }

    #[test]
    fn turn_scope_requires_and_binds_the_approval_turn() {
        let human = HumanActor::new("luis");
        let turn = TurnId::from_ulid(Ulid::new());
        let other = TurnId::from_ulid(Ulid::new());
        let now = Timestamp::from_millis(2_000);

        let mut unbound = ChatApproval::request(
            ChatApprovalId::from_ulid(Ulid::new()),
            SessionId::from_ulid(Ulid::new()),
            None,
            turn_command(),
            RiskClass::Execute,
            None,
            "policy-1",
            Timestamp::from_millis(1_000),
            10 * 60 * 1000,
        )
        .unwrap();
        let proof = evidence(&unbound);
        assert_eq!(
            unbound.approve(
                GrantId::from_ulid(Ulid::new()),
                DecisionScope::Turn,
                &human,
                &proof,
                now,
            ),
            Err(GateError::TurnRequired)
        );
        assert_eq!(unbound.state, GateState::Pending);

        let mut bound = ChatApproval::request(
            ChatApprovalId::from_ulid(Ulid::new()),
            SessionId::from_ulid(Ulid::new()),
            Some(turn),
            turn_command(),
            RiskClass::Execute,
            None,
            "policy-1",
            Timestamp::from_millis(1_000),
            10 * 60 * 1000,
        )
        .unwrap();
        let proof = evidence(&bound);
        let mut grant = bound
            .approve(
                GrantId::from_ulid(Ulid::new()),
                DecisionScope::Turn,
                &human,
                &proof,
                now,
            )
            .unwrap();
        assert_eq!(grant.turn_id, Some(turn));
        assert!(grant.applies_to_turn(turn));
        assert!(!grant.applies_to_turn(other));
        assert_eq!(grant.consume(other, now), Err(GateError::WrongTurn));
        assert!(grant.is_available(now));
        grant.consume(turn, now).unwrap();
        assert_eq!(grant.used_turn_id, Some(turn));
    }

    #[test]
    fn deny_records_reason_and_is_not_cancel() {
        let human = HumanActor::new("luis");
        let mut gate = approval();
        let proof = evidence(&gate);
        gate.deny(
            &human,
            Some("not this branch".into()),
            &proof,
            Timestamp::from_millis(2_000),
        )
        .unwrap();
        assert_eq!(gate.state, GateState::Denied);
        assert_eq!(gate.state.word(), "denied");
        assert_eq!(gate.decision_note.as_deref(), Some("not this branch"));
        assert_eq!(
            gate.deny(&human, None, &proof, Timestamp::from_millis(3_000)),
            Err(GateError::AlreadyDecided)
        );
    }

    #[test]
    fn expiry_denies_and_is_idempotent() {
        let mut gate = approval();
        assert!(!gate.expire(Timestamp::from_millis(2_000)));
        assert!(gate.expire(Timestamp::from_millis(1_000 + 10 * 60 * 1000)));
        assert_eq!(gate.state, GateState::Expired);
        assert_eq!(gate.decision_note.as_deref(), Some("denied by expiry"));
        assert!(!gate.expire(Timestamp::from_millis(999_999)));
    }
}
