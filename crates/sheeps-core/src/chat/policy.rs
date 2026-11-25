//! Fence policy in fixed order. The order is the contract, not a detail.
//!
//! Nothing here takes a boolean that says "inside the fence". The declared
//! root is a typed [`Fence`] and the verdict is computed from the command.

use std::path::{Component, Path};

use crate::chat::gate::{ActionCommand, ActionKind, Grant, RiskClass};
use crate::error::{DomainError, DomainResult};
use crate::time::Timestamp;

/// Whether the adapter declared support for mediated actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdapterSupport {
    /// The manifest declares the capability.
    Declared,
    /// The manifest does not; the action cannot run.
    Missing,
}

impl AdapterSupport {
    /// Reads the proof from the adapter manifest instead of a caller boolean.
    pub fn from_manifest(manifest: &crate::chat::adapter::Manifest, kind: ActionKind) -> Self {
        if manifest.declares(kind) {
            Self::Declared
        } else {
            Self::Missing
        }
    }
}

/// Verdict of the declared fence for one command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FenceVerdict {
    /// The command runs inside the declared root.
    Inside,
    /// The command runs outside it or uses an unsafe path.
    Outside,
}

/// Declared write scope of one flock. Commands must run inside it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fence {
    root: String,
}

impl Fence {
    /// Declares the root. It must be absolute and free of `..`.
    pub fn new(root: impl Into<String>) -> DomainResult<Self> {
        let root = root.into();
        let path = Path::new(&root);
        if root.is_empty()
            || root.contains('\0')
            || !path.is_absolute()
            || path
                .components()
                .any(|component| component == Component::ParentDir)
        {
            return Err(DomainError::invalid_value("fence root"));
        }
        Ok(Self { root })
    }

    /// Declared root, for audit and diagnostics.
    pub fn root(&self) -> &str {
        &self.root
    }

    /// Computes the verdict for one command without touching the filesystem.
    pub fn check(&self, command: &ActionCommand) -> FenceVerdict {
        let cwd = Path::new(&command.cwd);
        if !cwd.is_absolute()
            || cwd
                .components()
                .any(|component| component == Component::ParentDir)
        {
            return FenceVerdict::Outside;
        }
        if cwd.starts_with(Path::new(&self.root)) {
            FenceVerdict::Inside
        } else {
            FenceVerdict::Outside
        }
    }
}

/// Flock allowlist rule, matched against canonical argv.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandRule {
    /// Covered family.
    pub family: ActionKind,
    /// Exact argv prefix.
    pub argv_prefix: Vec<String>,
}

impl CommandRule {
    /// Validates that the rule is explicit: non-empty argv, no empty token, no
    /// shell indirection and a subcommand for multi-verb programs.
    pub fn validate(&self) -> Result<(), String> {
        const SHELLS: &[&str] = &["sh", "bash", "zsh", "env", "xargs", "sudo", "eval", "exec"];
        const MULTI_VERB: &[&str] = &[
            "git", "cargo", "npm", "pnpm", "bun", "docker", "gh", "kubectl",
        ];
        let Some(first) = self.argv_prefix.first() else {
            return Err("allowlist rule needs argv".into());
        };
        if self.argv_prefix.iter().any(|token| token.trim().is_empty()) {
            return Err("allowlist rule has an empty token".into());
        }
        let program = std::path::Path::new(first)
            .file_name()
            .and_then(std::ffi::OsStr::to_str)
            .unwrap_or(first.as_str());
        if SHELLS.contains(&program) {
            return Err(format!(
                "allowlist cannot start with shell indirection {program}"
            ));
        }
        if MULTI_VERB.contains(&program) && self.argv_prefix.len() < 2 {
            return Err(format!("allowlist needs an explicit {program} subcommand"));
        }
        Ok(())
    }

    /// Matches only when argv starts with the exact prefix.
    pub fn matches(&self, command: &ActionCommand) -> bool {
        command.kind == self.family
            && command.argv.len() >= self.argv_prefix.len()
            && command
                .argv
                .iter()
                .zip(&self.argv_prefix)
                .all(|(a, b)| a == b)
    }
}

/// Rule set of one flock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FencePolicy {
    /// Version frozen in approvals.
    pub version: String,
    /// Allowed low-risk families.
    pub rules: Vec<CommandRule>,
}

impl FencePolicy {
    /// Validates that no rule covers a destructive verb.
    pub fn new(version: impl Into<String>, rules: Vec<CommandRule>) -> Result<Self, String> {
        const DESTRUCTIVE: &[&str] = &[
            "rm", "rmdir", "drop", "reset", "push", "deploy", "publish", "chmod", "chown", "sudo",
        ];
        for rule in &rules {
            rule.validate()?;
            if let Some(verb) = rule
                .argv_prefix
                .iter()
                .find(|token| DESTRUCTIVE.contains(&token.to_ascii_lowercase().as_str()))
            {
                return Err(format!("allowlist cannot cover destructive verb {verb}"));
            }
        }
        Ok(Self {
            version: version.into(),
            rules,
        })
    }

    /// Minimal policy: nothing is allowlisted.
    pub fn restrictive(version: impl Into<String>) -> Self {
        Self {
            version: version.into(),
            rules: Vec::new(),
        }
    }
}

/// Derives the action family from argv. A declared always-gated family is a
/// floor and cannot be lowered by argv.
pub fn derive_action_kind(argv: &[String], declared: ActionKind) -> ActionKind {
    if declared.is_always_gated() {
        return declared;
    }
    let program = argv
        .first()
        .map(|token| {
            std::path::Path::new(token)
                .file_name()
                .and_then(std::ffi::OsStr::to_str)
                .unwrap_or(token.as_str())
                .to_owned()
        })
        .unwrap_or_default();
    let verbs: Vec<&str> = argv.iter().skip(1).map(String::as_str).collect();
    match program.as_str() {
        "git" => match verbs.first().copied() {
            Some("push") => ActionKind::Push,
            Some("rm") => ActionKind::Delete,
            _ => ActionKind::Exec,
        },
        "cargo" | "npm" | "pnpm" | "bun" => match verbs.first().copied() {
            Some("publish") => ActionKind::Publish,
            Some("deploy") => ActionKind::Deploy,
            _ => ActionKind::Exec,
        },
        "rm" | "rmdir" | "unlink" => ActionKind::Delete,
        "chmod" | "chown" | "chgrp" => ActionKind::Grant,
        "deploy" | "kubectl" | "terraform" => ActionKind::Deploy,
        "" => declared,
        _ => ActionKind::Exec,
    }
}

/// Derives the risk from argv. The declared class is a floor: argv can raise
/// the risk but never lower it.
pub fn derive_risk(argv: &[String], declared: RiskClass) -> RiskClass {
    const DESTRUCTIVE: &[&str] = &[
        "rm", "rmdir", "unlink", "drop", "reset", "push", "deploy", "publish", "chmod", "chown",
        "chgrp", "sudo", "mkfs", "shutdown", "reboot", "truncate",
    ];
    const NETWORK: &[&str] = &[
        "curl", "wget", "ssh", "scp", "rsync", "fetch", "clone", "install", "pull", "push",
    ];
    const READ: &[&str] = &[
        "cat", "ls", "head", "tail", "grep", "rg", "stat", "diff", "status",
    ];
    let program = argv
        .first()
        .map(|token| {
            std::path::Path::new(token)
                .file_name()
                .and_then(std::ffi::OsStr::to_str)
                .unwrap_or(token.as_str())
                .to_owned()
        })
        .unwrap_or_default();
    let mut derived = if READ.contains(&program.as_str()) {
        RiskClass::Read
    } else if NETWORK.contains(&program.as_str()) {
        RiskClass::Network
    } else {
        RiskClass::Execute
    };
    for token in argv {
        if DESTRUCTIVE.contains(&token.as_str()) {
            derived = RiskClass::Destructive;
            break;
        }
        if NETWORK.contains(&token.as_str()) && derived < RiskClass::Network {
            derived = RiskClass::Network;
        }
    }
    derived.max(declared)
}

/// Evaluation result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyOutcome {
    /// Allowed, with an auditable reason.
    Allow {
        /// `grant_used`, `rule_used`, `read_scope`, `write_scope`.
        reason: &'static str,
    },
    /// Needs a human decision.
    Gate {
        /// Risk that motivates the gate.
        risk: RiskClass,
    },
    /// Denied without a gate.
    Deny {
        /// `capability_missing` or `policy_denied`.
        reason: &'static str,
    },
}

/// Evaluation context; nothing here reads a terminal or the disk.
pub struct Evaluation<'a> {
    /// Adapter support computed from the manifest.
    pub adapter: AdapterSupport,
    /// Fence verdict computed from the command.
    pub fence: FenceVerdict,
    /// Active grants.
    pub grants: &'a [Grant],
}

/// Evaluates in the order of plan section 7.3.
pub fn evaluate(
    command: &ActionCommand,
    risk: RiskClass,
    context: &Evaluation<'_>,
    policy: &FencePolicy,
    now: Timestamp,
) -> PolicyOutcome {
    if context.adapter == AdapterSupport::Missing {
        return PolicyOutcome::Deny {
            reason: "capability_missing",
        };
    }
    if context.fence == FenceVerdict::Outside {
        return PolicyOutcome::Deny {
            reason: "policy_denied",
        };
    }
    if context
        .grants
        .iter()
        .any(|grant| grant.matches(command, now))
    {
        return PolicyOutcome::Allow {
            reason: "grant_used",
        };
    }
    if risk == RiskClass::Destructive || command.kind.is_always_gated() {
        return PolicyOutcome::Gate { risk };
    }
    if policy.rules.iter().any(|rule| rule.matches(command)) {
        return PolicyOutcome::Allow {
            reason: "rule_used",
        };
    }
    match risk {
        RiskClass::Read => PolicyOutcome::Allow {
            reason: "read_scope",
        },
        RiskClass::Write => PolicyOutcome::Allow {
            reason: "write_scope",
        },
        RiskClass::Network | RiskClass::Execute => PolicyOutcome::Gate { risk },
        RiskClass::Destructive => PolicyOutcome::Gate { risk },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::gate::{ChatApproval, DecisionScope, HumanActor};
    use crate::chat::ids::{ChatApprovalId, GrantId, SessionId};
    use ulid::Ulid;

    fn exec(argv: &[&str]) -> ActionCommand {
        ActionCommand::new(
            ActionKind::Exec,
            argv.iter().map(|arg| (*arg).to_string()).collect(),
            "/repo",
            Vec::new(),
        )
        .unwrap()
    }

    fn grant_for(command: &ActionCommand, now: Timestamp) -> Grant {
        let mut approval = ChatApproval::request(
            ChatApprovalId::from_ulid(Ulid::new()),
            SessionId::from_ulid(Ulid::new()),
            None,
            command.clone(),
            RiskClass::Network,
            None,
            "p1",
            now,
            60_000,
        )
        .unwrap();
        let evidence = crate::chat::gate::CommandEvidence::from_approval(&approval);
        approval
            .approve(
                GrantId::from_ulid(Ulid::new()),
                DecisionScope::Once,
                &HumanActor::new("luis"),
                &evidence,
                now,
            )
            .unwrap()
    }

    fn fence() -> Fence {
        Fence::new("/repo").unwrap()
    }

    #[test]
    fn fence_is_component_aware() {
        let fence = fence();
        assert_eq!(fence.check(&exec(&["true"])), FenceVerdict::Inside);
        let mut sibling = exec(&["true"]);
        sibling.cwd = "/repo2".into();
        assert_eq!(fence.check(&sibling), FenceVerdict::Outside);
        let mut escape = exec(&["true"]);
        escape.cwd = "/repo/../etc".into();
        assert_eq!(fence.check(&escape), FenceVerdict::Outside);
        let mut relative = exec(&["true"]);
        relative.cwd = "repo".into();
        assert_eq!(fence.check(&relative), FenceVerdict::Outside);
    }

    #[test]
    fn policy_order_matters() {
        let policy = FencePolicy::restrictive("p1");
        let command = exec(&["cargo", "test"]);
        let now = Timestamp::from_millis(10);
        let grants: Vec<Grant> = Vec::new();
        let deny = Evaluation {
            adapter: AdapterSupport::Missing,
            fence: FenceVerdict::Inside,
            grants: &grants,
        };
        assert_eq!(
            evaluate(&command, RiskClass::Execute, &deny, &policy, now),
            PolicyOutcome::Deny {
                reason: "capability_missing"
            }
        );
        let outside = Evaluation {
            adapter: AdapterSupport::Declared,
            fence: FenceVerdict::Outside,
            grants: &grants,
        };
        assert_eq!(
            evaluate(&command, RiskClass::Execute, &outside, &policy, now),
            PolicyOutcome::Deny {
                reason: "policy_denied"
            }
        );
        let inside = Evaluation {
            adapter: AdapterSupport::Declared,
            fence: FenceVerdict::Inside,
            grants: &grants,
        };
        assert_eq!(
            evaluate(&command, RiskClass::Read, &inside, &policy, now),
            PolicyOutcome::Allow {
                reason: "read_scope"
            }
        );
        assert_eq!(
            evaluate(&command, RiskClass::Execute, &inside, &policy, now),
            PolicyOutcome::Gate {
                risk: RiskClass::Execute
            }
        );
    }

    #[test]
    fn grant_wins_before_rule() {
        let command = exec(&["cargo", "publish"]);
        let grants = vec![grant_for(&command, Timestamp::from_millis(10))];
        let context = Evaluation {
            adapter: AdapterSupport::Declared,
            fence: FenceVerdict::Inside,
            grants: &grants,
        };
        let policy = FencePolicy::new(
            "p1",
            vec![CommandRule {
                family: ActionKind::Exec,
                argv_prefix: vec!["cargo".into(), "test".into()],
            }],
        )
        .unwrap();
        assert_eq!(
            evaluate(
                &command,
                RiskClass::Network,
                &context,
                &policy,
                Timestamp::from_millis(20)
            ),
            PolicyOutcome::Allow {
                reason: "grant_used"
            }
        );
    }

    #[test]
    fn destructive_rule_is_rejected_on_load() {
        for prefix in [
            vec!["rm".to_string()],
            vec!["git".to_string(), "push".to_string()],
            vec!["cargo".to_string(), "publish".to_string()],
        ] {
            assert!(
                FencePolicy::new(
                    "p1",
                    vec![CommandRule {
                        family: ActionKind::Exec,
                        argv_prefix: prefix,
                    }]
                )
                .is_err()
            );
        }
    }

    fn argv(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_string()).collect()
    }

    #[test]
    fn risk_is_derived_from_argv_with_declared_floor() {
        assert_eq!(
            derive_risk(&argv(&["cat", "README.md"]), RiskClass::Read),
            RiskClass::Read
        );
        assert_eq!(
            derive_risk(&argv(&["cargo", "test"]), RiskClass::Read),
            RiskClass::Execute
        );
        assert_eq!(
            derive_risk(&argv(&["git", "push"]), RiskClass::Read),
            RiskClass::Destructive
        );
        assert_eq!(
            derive_risk(&argv(&["curl", "https://example.com"]), RiskClass::Read),
            RiskClass::Network
        );
        assert_eq!(
            derive_risk(&argv(&["cat"]), RiskClass::Destructive),
            RiskClass::Destructive,
            "declared is a floor"
        );
    }

    #[test]
    fn action_kind_is_derived_from_argv() {
        assert_eq!(
            derive_action_kind(&argv(&["git", "push"]), ActionKind::Exec),
            ActionKind::Push
        );
        assert_eq!(
            derive_action_kind(&argv(&["rm", "build"]), ActionKind::Other),
            ActionKind::Delete
        );
        assert_eq!(
            derive_action_kind(&argv(&["rm", "build"]), ActionKind::Deploy),
            ActionKind::Deploy,
            "declared always-gated kind is a floor"
        );
    }

    #[test]
    fn grant_authorizes_an_always_gated_action() {
        let command = ActionCommand::new(
            ActionKind::Push,
            vec!["git".into(), "push".into(), "origin".into(), "fix".into()],
            "/repo",
            Vec::new(),
        )
        .unwrap();
        let grants = vec![grant_for(&command, Timestamp::from_millis(10))];
        let context = Evaluation {
            adapter: AdapterSupport::Declared,
            fence: FenceVerdict::Inside,
            grants: &grants,
        };
        assert_eq!(
            evaluate(
                &command,
                RiskClass::Network,
                &context,
                &FencePolicy::restrictive("p1"),
                Timestamp::from_millis(20)
            ),
            PolicyOutcome::Allow {
                reason: "grant_used"
            }
        );
    }

    #[test]
    fn allowlist_rules_must_be_explicit() {
        for prefix in [
            Vec::new(),
            vec!["cargo".to_string()],
            vec!["sh".to_string(), "-c".to_string()],
            vec!["cargo".to_string(), "".to_string()],
        ] {
            assert!(
                FencePolicy::new(
                    "p1",
                    vec![CommandRule {
                        family: ActionKind::Exec,
                        argv_prefix: prefix,
                    }]
                )
                .is_err()
            );
        }
        assert!(
            FencePolicy::new(
                "p1",
                vec![CommandRule {
                    family: ActionKind::Exec,
                    argv_prefix: vec!["cargo".into(), "test".into()],
                }]
            )
            .is_ok()
        );
    }
}
