//! Human approval bound to the hash of an exact external payload.

use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{ConflictCode, DomainError, DomainResult};
use crate::events::{DomainEvent, EventMeta, EventPayload};
use crate::hash::ContentHash;
use crate::ids::{ApprovalId, ArtifactId, AttemptId, BotId, RunId};
use crate::model::{ActorId, HumanId, ReasonCode, validate_nonempty};
use crate::policy::{Action, PolicyVersion};
use crate::time::Timestamp;

/// Default approval TTL: 10 minutes.
pub const DEFAULT_APPROVAL_TTL_MS: u64 = 10 * 60 * 1_000;
/// Maximum approval TTL: 1 hour.
pub const MAX_APPROVAL_TTL_MS: u64 = 60 * 60 * 1_000;

/// Typed external payload. There is no free-form JSON and `Send` carries only an artifact.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type", content = "data")]
pub enum ActionPayload {
    /// Push to a remote.
    Push {
        /// Repository workspace.
        workspace: PathBuf,
        /// Remote name.
        remote: String,
        /// Source branch.
        branch: String,
        /// Exact commit.
        commit: String,
    },
    /// Merge between revisions.
    Merge {
        /// Repository.
        repository: String,
        /// Branch base.
        base: String,
        /// Source branch.
        head: String,
    },
    /// Deploy or rollback of a service.
    Deploy {
        /// Service.
        service: String,
        /// Target environment.
        environment: String,
        /// Exact revision.
        revision: String,
    },
    /// Package publication.
    Publish {
        /// Package.
        package: String,
        /// Version.
        version: String,
        /// Registry.
        registry: String,
    },
    /// External send through a connector; the body is an artifact.
    Send {
        /// Connector.
        connector: String,
        /// Destination.
        destination: String,
        /// Artifact with the content.
        content_artifact: ArtifactId,
    },
    /// Deletion of a path.
    Delete {
        /// Workspace.
        workspace: PathBuf,
        /// Relative path to delete.
        path: PathBuf,
    },
}

impl ActionPayload {
    /// Validates the payload and returns its canonical hash.
    pub fn validated_hash(&self) -> DomainResult<ContentHash> {
        self.validate()?;
        ContentHash::compute_json(self)
    }

    /// Action type for policy and events.
    pub const fn action(&self) -> Action {
        match self {
            Self::Push { .. } => Action::Push,
            Self::Merge { .. } => Action::Merge,
            Self::Deploy { .. } => Action::Deploy,
            Self::Publish { .. } => Action::Publish,
            Self::Send { .. } => Action::Send,
            Self::Delete { .. } => Action::Delete,
        }
    }

    /// Validates all fields without echoing their values.
    pub fn validate(&self) -> DomainResult<()> {
        match self {
            Self::Push {
                workspace,
                remote,
                branch,
                commit,
            } => {
                validate_action_path("workspace", workspace)?;
                validate_nonempty("remote", remote, 512)?;
                validate_nonempty("branch", branch, 512)?;
                validate_nonempty("commit", commit, 128)?;
            }
            Self::Merge {
                repository,
                base,
                head,
            } => {
                validate_nonempty("repository", repository, 512)?;
                validate_nonempty("base", base, 512)?;
                validate_nonempty("head", head, 512)?;
            }
            Self::Deploy {
                service,
                environment,
                revision,
            } => {
                validate_nonempty("service", service, 256)?;
                validate_nonempty("environment", environment, 128)?;
                validate_nonempty("revision", revision, 256)?;
            }
            Self::Publish {
                package,
                version,
                registry,
            } => {
                validate_nonempty("package", package, 512)?;
                validate_nonempty("version", version, 128)?;
                validate_nonempty("registry", registry, 512)?;
            }
            Self::Send {
                connector,
                destination,
                ..
            } => {
                validate_nonempty("connector", connector, 128)?;
                validate_nonempty("destination", destination, 512)?;
            }
            Self::Delete { workspace, path } => {
                validate_action_path("workspace", workspace)?;
                validate_action_path("path", path)?;
            }
        }
        Ok(())
    }
}

impl fmt::Debug for ActionPayload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("ActionPayload")
            .field(&self.action())
            .field(&"[REDACTED]")
            .finish()
    }
}

/// Consumption scope of an approval.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalScope {
    /// Authorizes exactly one consumption.
    Once,
    /// Authorizes repeats of the same payload in the same run until it expires.
    Run,
}

/// Approval state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalStatus {
    /// Waiting for a decision.
    Pending,
    /// Approved for one consumption.
    ApprovedOnce,
    /// Approved for repeats of the same payload in the run.
    ApprovedRun,
    /// Denied.
    Denied,
    /// Expired.
    Expired,
    /// Superseded by a different payload.
    Superseded,
}

impl ApprovalStatus {
    /// Returns whether the approval is approved.
    pub const fn is_approved(self) -> bool {
        matches!(self, Self::ApprovedOnce | Self::ApprovedRun)
    }

    /// Returns whether no further transition is possible.
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Denied | Self::Expired | Self::Superseded)
    }
}

/// Human decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "decision", content = "scope")]
pub enum ApprovalDecision {
    /// Approves within the given scope.
    Approve(ApprovalScope),
    /// Denies the action.
    Deny,
}

/// Input data for an approval request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalRequest {
    /// Owning run.
    pub run_id: RunId,
    /// Requesting attempt.
    pub attempt_id: AttemptId,
    /// Requesting bot.
    pub requested_by: BotId,
    /// Exact payload.
    pub action: ActionPayload,
    /// Short reason.
    pub reason_code: ReasonCode,
    /// Policy version.
    pub policy_version: PolicyVersion,
    /// Requested scope.
    pub scope: ApprovalScope,
}

/// Persistent approval. The external payload is not stored, only its hash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    /// Approval ID.
    pub id: ApprovalId,
    /// Owning run.
    pub run_id: RunId,
    /// Requesting attempt.
    pub attempt_id: AttemptId,
    /// Requesting bot.
    pub requested_by: BotId,
    /// Action type.
    pub action: Action,
    /// Canonical payload hash.
    pub payload_hash: ContentHash,
    /// Short reason of the request.
    pub reason_code: ReasonCode,
    /// Policy version.
    pub policy_version: PolicyVersion,
    /// Requested/approved scope.
    pub scope: ApprovalScope,
    /// Absolute expiration.
    pub expires_at: Timestamp,
    /// Request instant.
    pub requested_at: Timestamp,
    /// Current status.
    pub status: ApprovalStatus,
    /// Human who decided.
    pub decided_by: Option<HumanId>,
    /// Moment of the decision.
    pub decided_at: Option<Timestamp>,
    /// Short justification of the decision.
    pub decision_reason: Option<ReasonCode>,
    /// First consumption.
    pub consumed_at: Option<Timestamp>,
    /// Last consumption.
    pub last_used_at: Option<Timestamp>,
    /// Approval that superseded this one.
    pub superseded_by: Option<ApprovalId>,
}

impl Approval {
    /// Creates a pending request and its event in the same logical operation.
    pub fn request(
        id: ApprovalId,
        request: ApprovalRequest,
        now: Timestamp,
        ttl_ms: Option<u64>,
        meta: EventMeta,
    ) -> DomainResult<(Self, DomainEvent)> {
        let payload_hash = request.action.validated_hash()?;
        if request.policy_version.as_u64() == 0 {
            return Err(DomainError::invalid_value("policy_version"));
        }
        let ttl_ms = ttl_ms.unwrap_or(DEFAULT_APPROVAL_TTL_MS);
        if ttl_ms == 0 || ttl_ms > MAX_APPROVAL_TTL_MS {
            return Err(DomainError::invalid_value("approval_ttl_ms"));
        }
        let expires_at = now
            .checked_add(ttl_ms)
            .ok_or_else(|| DomainError::invalid_value("expires_at"))?;
        let approval = Self {
            id,
            run_id: request.run_id,
            attempt_id: request.attempt_id,
            requested_by: request.requested_by,
            action: request.action.action(),
            payload_hash,
            reason_code: request.reason_code,
            policy_version: request.policy_version,
            scope: request.scope,
            expires_at,
            requested_at: now,
            status: ApprovalStatus::Pending,
            decided_by: None,
            decided_at: None,
            decision_reason: None,
            consumed_at: None,
            last_used_at: None,
            superseded_by: None,
        };
        let event = DomainEvent::new(
            EventPayload::ApprovalRequested {
                approval_id: approval.id,
                attempt_id: approval.attempt_id,
                action: approval.action,
                payload_hash: approval.payload_hash,
                scope: approval.scope,
                expires_at: approval.expires_at,
                reason_code: approval.reason_code.clone(),
                policy_version: approval.policy_version,
            },
            approval.requested_by,
            meta,
        )
        .for_run(approval.run_id)
        .for_attempt(approval.attempt_id)
        .with_policy(approval.policy_version);
        Ok((approval, event))
    }

    /// Validates a rehydrated record.
    pub fn validate(&self) -> DomainResult<()> {
        if self.policy_version.as_u64() == 0 {
            return Err(DomainError::invalid_value("policy_version"));
        }
        let ttl = self
            .expires_at
            .duration_since(self.requested_at)
            .ok_or_else(|| DomainError::invalid_value("expires_at"))?;
        if ttl == 0 || ttl > MAX_APPROVAL_TTL_MS {
            return Err(DomainError::invalid_value("approval_ttl_ms"));
        }
        match self.status {
            ApprovalStatus::Pending => {
                if self.decided_by.is_some()
                    || self.decided_at.is_some()
                    || self.decision_reason.is_some()
                    || self.consumed_at.is_some()
                    || self.last_used_at.is_some()
                    || self.superseded_by.is_some()
                {
                    return Err(DomainError::invariant("pending approval is inconsistent"));
                }
            }
            ApprovalStatus::ApprovedOnce | ApprovalStatus::ApprovedRun => {
                if self.decided_by.is_none()
                    || self.decided_at.is_none()
                    || self.decision_reason.is_none()
                    || self.superseded_by.is_some()
                {
                    return Err(DomainError::invariant("approved approval is inconsistent"));
                }
                match (self.status, self.scope) {
                    (ApprovalStatus::ApprovedOnce, ApprovalScope::Once)
                    | (ApprovalStatus::ApprovedRun, ApprovalScope::Run) => {}
                    _ => return Err(DomainError::invariant("approval scope is inconsistent")),
                }
            }
            ApprovalStatus::Denied => {
                if self.decided_by.is_none()
                    || self.decided_at.is_none()
                    || self.decision_reason.is_none()
                    || self.consumed_at.is_some()
                    || self.last_used_at.is_some()
                {
                    return Err(DomainError::invariant("denied approval is inconsistent"));
                }
            }
            ApprovalStatus::Expired => {
                if self.consumed_at.is_some() || self.last_used_at.is_some() {
                    return Err(DomainError::invariant("expired approval was consumed"));
                }
            }
            ApprovalStatus::Superseded => {
                if self.superseded_by.is_none() || self.superseded_by == Some(self.id) {
                    return Err(DomainError::invariant(
                        "supersession without a valid approval",
                    ));
                }
            }
        }
        if let (Some(consumed_at), Some(last_used_at)) = (self.consumed_at, self.last_used_at) {
            if consumed_at > last_used_at
                || consumed_at < self.requested_at
                || last_used_at < self.requested_at
            {
                return Err(DomainError::invalid_value("consumed_at"));
            }
        }
        if self
            .decided_at
            .is_some_and(|decided_at| decided_at < self.requested_at)
        {
            return Err(DomainError::invalid_value("decided_at"));
        }
        Ok(())
    }

    /// Records a human decision. If the deadline has passed, it expires and returns the
    /// expiration fact instead of accepting a late decision.
    pub fn decide(
        &mut self,
        actor: ActorId,
        decision: ApprovalDecision,
        reason: ReasonCode,
        now: Timestamp,
        meta: EventMeta,
    ) -> DomainResult<DomainEvent> {
        self.validate()?;
        let human = match actor {
            ActorId::Human(human) => human,
            ActorId::Bot(_) => return Err(DomainError::NotHumanApprover),
        };
        if self.status != ApprovalStatus::Pending {
            return Err(DomainError::Conflict(ConflictCode::ApprovalAlreadyDecided));
        }
        if now >= self.expires_at {
            return Ok(self.expire(now, meta)?.expect("pending approval expires"));
        }
        self.status = match decision {
            ApprovalDecision::Approve(ApprovalScope::Once) => ApprovalStatus::ApprovedOnce,
            ApprovalDecision::Approve(ApprovalScope::Run) => ApprovalStatus::ApprovedRun,
            ApprovalDecision::Deny => ApprovalStatus::Denied,
        };
        self.decided_by = Some(human.clone());
        self.decided_at = Some(now);
        self.decision_reason = Some(reason.clone());
        Ok(DomainEvent::new(
            EventPayload::ApprovalDecided {
                approval_id: self.id,
                decided_by: human,
                status: self.status,
                decision_reason: reason,
            },
            self.requested_by,
            meta,
        )
        .for_run(self.run_id)
        .for_attempt(self.attempt_id)
        .with_policy(self.policy_version))
    }

    /// Expires pending requests or approvals not yet consumed past the deadline.
    pub fn expire(&mut self, now: Timestamp, meta: EventMeta) -> DomainResult<Option<DomainEvent>> {
        self.validate()?;
        if self.status == ApprovalStatus::Expired {
            return Ok(None);
        }
        if now < self.expires_at {
            return Err(DomainError::invalid_value("expires_at"));
        }
        if matches!(
            self.status,
            ApprovalStatus::Denied | ApprovalStatus::Superseded
        ) || self.consumed_at.is_some()
        {
            return Err(DomainError::invalid_transition(
                "approval",
                self.status,
                "expired",
            ));
        }
        self.status = ApprovalStatus::Expired;
        Ok(Some(
            DomainEvent::new(
                EventPayload::ApprovalExpired {
                    approval_id: self.id,
                },
                self.requested_by,
                meta,
            )
            .for_run(self.run_id)
            .for_attempt(self.attempt_id)
            .with_policy(self.policy_version),
        ))
    }

    /// Consumes the exact payload in the approved run. The external idempotency key
    /// is `(approval_id, payload_hash)`.
    pub fn consume(
        &mut self,
        run_id: RunId,
        payload: &ActionPayload,
        now: Timestamp,
        meta: EventMeta,
    ) -> DomainResult<DomainEvent> {
        self.validate()?;
        if run_id != self.run_id {
            return Err(DomainError::ApprovalPayloadMismatch {
                approval_id: self.id,
            });
        }
        if payload.validated_hash()? != self.payload_hash {
            return Err(DomainError::ApprovalPayloadMismatch {
                approval_id: self.id,
            });
        }
        if now < self.requested_at || now >= self.expires_at {
            return Err(DomainError::ApprovalExpired {
                approval_id: self.id,
            });
        }
        if !self.status.is_approved() {
            return Err(DomainError::invalid_transition(
                "approval",
                self.status,
                "consumed",
            ));
        }
        if self.status == ApprovalStatus::ApprovedOnce && self.consumed_at.is_some() {
            return Err(DomainError::invalid_transition(
                "approval",
                self.status,
                "consumed",
            ));
        }
        if self.consumed_at.is_none() {
            self.consumed_at = Some(now);
        }
        self.last_used_at = Some(now);
        Ok(DomainEvent::new(
            EventPayload::ApprovalConsumed {
                approval_id: self.id,
                payload_hash: self.payload_hash,
                scope: self.scope,
            },
            self.requested_by,
            meta,
        )
        .for_run(self.run_id)
        .for_attempt(self.attempt_id)
        .with_policy(self.policy_version))
    }

    /// Marks an approval as superseded by a different payload,
    /// preserving the audit trail of the previous decision.
    pub fn supersede(
        &mut self,
        superseded_by: ApprovalId,
        meta: EventMeta,
    ) -> DomainResult<DomainEvent> {
        self.validate()?;
        if superseded_by == self.id {
            return Err(DomainError::invalid_value("superseded_by"));
        }
        if matches!(
            self.status,
            ApprovalStatus::Denied | ApprovalStatus::Expired
        ) {
            return Err(DomainError::invalid_transition(
                "approval",
                self.status,
                "superseded",
            ));
        }
        self.status = ApprovalStatus::Superseded;
        self.superseded_by = Some(superseded_by);
        Ok(DomainEvent::new(
            EventPayload::ApprovalSuperseded {
                approval_id: self.id,
                superseded_by,
            },
            self.requested_by,
            meta,
        )
        .for_run(self.run_id)
        .for_attempt(self.attempt_id)
        .with_policy(self.policy_version))
    }

    /// Key the connector must use to avoid repeating the external effect.
    pub const fn authorization_key(&self) -> (ApprovalId, ContentHash) {
        (self.id, self.payload_hash)
    }
}

fn validate_action_path(field: &'static str, path: &Path) -> DomainResult<()> {
    if path.as_os_str().is_empty() || path.to_string_lossy().contains('\0') {
        return Err(DomainError::invalid_value(field));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::{CorrelationId, EventId};
    use crate::policy::Fence;
    use ulid::Ulid;

    fn ids() -> (RunId, AttemptId, BotId) {
        (
            RunId::from(Ulid::from_parts(1, 1)),
            AttemptId::from(Ulid::from_parts(1, 2)),
            BotId::from(Ulid::from_parts(1, 3)),
        )
    }

    fn payload() -> ActionPayload {
        ActionPayload::Deploy {
            service: "api".into(),
            environment: "production".into(),
            revision: "abc123".into(),
        }
    }

    fn replacement_payload() -> ActionPayload {
        ActionPayload::Deploy {
            service: "api".into(),
            environment: "production".into(),
            revision: "def456".into(),
        }
    }

    fn request(action: ActionPayload, scope: ApprovalScope) -> ApprovalRequest {
        let (run_id, attempt_id, requested_by) = ids();
        ApprovalRequest {
            run_id,
            attempt_id,
            requested_by,
            action,
            reason_code: ReasonCode::new("external_write").unwrap(),
            policy_version: PolicyVersion::new(1),
            scope,
        }
    }

    fn approval(scope: ApprovalScope) -> Approval {
        Approval::request(
            ApprovalId::from(Ulid::from_parts(1, 4)),
            request(payload(), scope),
            Timestamp::from_millis(1_000),
            None,
            meta(1_000),
        )
        .unwrap()
        .0
    }

    fn meta(now: u64) -> EventMeta {
        EventMeta {
            event_id: EventId::from(Ulid::from_parts(1, now.into())),
            occurred_at: Timestamp::from_millis(now),
            correlation_id: CorrelationId::from(Ulid::from_parts(1, (now + 1).into())),
        }
    }

    fn approve(value: &mut Approval, scope: ApprovalScope, now: u64) {
        value
            .decide(
                ActorId::Human(HumanId::new("user-1").unwrap()),
                ApprovalDecision::Approve(scope),
                ReasonCode::new("reviewed").unwrap(),
                Timestamp::from_millis(now),
                meta(now),
            )
            .unwrap();
    }

    #[test]
    fn request_requires_valid_payload_policy_reason_and_ttl() {
        assert_eq!(
            approval(ApprovalScope::Once).expires_at,
            Timestamp::from_millis(601_000)
        );
        let mut invalid = request(payload(), ApprovalScope::Once);
        invalid.policy_version = PolicyVersion::new(0);
        assert!(
            Approval::request(
                ApprovalId::from(Ulid::from_parts(1, 4)),
                invalid,
                Timestamp::from_millis(1_000),
                None,
                meta(1_000),
            )
            .is_err()
        );
        assert!(
            Approval::request(
                ApprovalId::from(Ulid::from_parts(1, 4)),
                request(payload(), ApprovalScope::Once),
                Timestamp::from_millis(1_000),
                Some(MAX_APPROVAL_TTL_MS + 1),
                meta(1_000),
            )
            .is_err()
        );
        assert!(
            ActionPayload::Delete {
                workspace: "/workspace".into(),
                path: "".into(),
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn bot_cannot_decide() {
        let mut value = approval(ApprovalScope::Once);
        let (_, _, bot) = ids();
        assert_eq!(
            value
                .decide(
                    ActorId::Bot(bot),
                    ApprovalDecision::Approve(ApprovalScope::Once),
                    ReasonCode::new("self_approve").unwrap(),
                    Timestamp::from_millis(2_000),
                    meta(2_000),
                )
                .unwrap_err(),
            DomainError::NotHumanApprover
        );
    }

    #[test]
    fn late_decision_expires_instead_of_approving() {
        let mut value = approval(ApprovalScope::Once);
        let event = value
            .decide(
                ActorId::Human(HumanId::new("user-1").unwrap()),
                ApprovalDecision::Approve(ApprovalScope::Once),
                ReasonCode::new("late").unwrap(),
                value.expires_at,
                meta(601_000),
            )
            .unwrap();
        assert_eq!(event.kind(), crate::events::EventKind::ApprovalExpired);
        assert_eq!(value.status, ApprovalStatus::Expired);
    }

    #[test]
    fn changed_payload_does_not_consume_approval() {
        let mut value = approval(ApprovalScope::Once);
        approve(&mut value, ApprovalScope::Once, 2_000);
        let changed = ActionPayload::Deploy {
            service: "api".into(),
            environment: "staging".into(),
            revision: "abc123".into(),
        };
        assert_eq!(
            value
                .consume(
                    value.run_id,
                    &changed,
                    Timestamp::from_millis(3_000),
                    meta(3_000)
                )
                .unwrap_err(),
            DomainError::ApprovalPayloadMismatch {
                approval_id: value.id
            }
        );
        assert_eq!(value.consumed_at, None);
    }

    #[test]
    fn once_consumes_once_and_run_repeats_exact_payload() {
        let mut once = approval(ApprovalScope::Once);
        approve(&mut once, ApprovalScope::Once, 2_000);
        once.consume(
            once.run_id,
            &payload(),
            Timestamp::from_millis(3_000),
            meta(3_000),
        )
        .unwrap();
        assert!(
            once.consume(
                once.run_id,
                &payload(),
                Timestamp::from_millis(4_000),
                meta(4_000)
            )
            .is_err()
        );

        let mut run = approval(ApprovalScope::Run);
        approve(&mut run, ApprovalScope::Run, 2_000);
        run.consume(
            run.run_id,
            &payload(),
            Timestamp::from_millis(3_000),
            meta(3_000),
        )
        .unwrap();
        run.consume(
            run.run_id,
            &payload(),
            Timestamp::from_millis(4_000),
            meta(4_000),
        )
        .unwrap();
        assert_eq!(run.consumed_at, Some(Timestamp::from_millis(3_000)));
        assert_eq!(run.last_used_at, Some(Timestamp::from_millis(4_000)));
    }

    #[test]
    fn pending_and_approved_unused_approvals_expire() {
        let mut pending = approval(ApprovalScope::Once);
        assert_eq!(
            pending
                .expire(Timestamp::from_millis(601_000), meta(601_000))
                .unwrap()
                .unwrap()
                .kind(),
            crate::events::EventKind::ApprovalExpired
        );
        let mut approved = approval(ApprovalScope::Run);
        approve(&mut approved, ApprovalScope::Run, 2_000);
        approved
            .expire(Timestamp::from_millis(601_000), meta(601_000))
            .unwrap();
        assert_eq!(approved.status, ApprovalStatus::Expired);
    }

    #[test]
    fn supersession_preserves_audit() {
        let mut value = approval(ApprovalScope::Once);
        approve(&mut value, ApprovalScope::Once, 2_000);
        let replacement = ApprovalId::from(Ulid::from_parts(1, 99));
        let event = value.supersede(replacement, meta(3_000)).unwrap();
        assert_eq!(value.status, ApprovalStatus::Superseded);
        assert_eq!(value.superseded_by, Some(replacement));
        assert_eq!(value.decided_by, Some(HumanId::new("user-1").unwrap()));
        assert_eq!(event.kind(), crate::events::EventKind::ApprovalSuperseded);
        assert!(matches!(
            value.consume(
                value.run_id,
                &payload(),
                Timestamp::from_millis(4_000),
                meta(4_000)
            ),
            Err(DomainError::InvalidTransition { .. })
        ));

        let mut used = approval(ApprovalScope::Run);
        approve(&mut used, ApprovalScope::Run, 2_000);
        used.consume(
            used.run_id,
            &payload(),
            Timestamp::from_millis(3_000),
            meta(3_000),
        )
        .unwrap();
        assert_eq!(
            used.supersede(ApprovalId::from(Ulid::from_parts(1, 100)), meta(4_000))
                .unwrap()
                .kind(),
            crate::events::EventKind::ApprovalSuperseded
        );
        assert!(used.decided_by.is_some());
        assert!(replacement_payload().validated_hash().is_ok());
    }

    #[test]
    fn debug_redacts_payload() {
        let rendered = format!("{:?}", payload());
        assert!(rendered.contains("REDACTED"));
        assert!(!rendered.contains("production"));
        assert!(!rendered.contains("abc123"));
    }

    #[test]
    fn policy_keeps_requiring_human() {
        let policy = crate::policy::PolicySnapshot::new(
            PolicyVersion::new(1),
            Fence::Act,
            std::collections::BTreeSet::new(),
        );
        assert_eq!(
            policy.decision(payload().action()),
            crate::policy::Decision::NeedsApproval
        );
    }
}
