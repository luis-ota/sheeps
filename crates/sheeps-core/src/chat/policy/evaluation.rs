//! Policy evaluation and explicit allowlist rules.

use crate::chat::gate::{ActionCommand, ActionKind, Grant, RiskClass};
use crate::chat::ids::TurnId;
use crate::time::Timestamp;

use super::fence::FenceVerdict;
use super::semantics::{TrustedExecutables, argv_has_forbidden_rule_semantics, derive_risk};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdapterSupport {
    Declared,
    Missing,
}

impl AdapterSupport {
    pub fn from_manifest(manifest: &crate::chat::adapter::Manifest, kind: ActionKind) -> Self {
        if manifest.declares(kind) {
            Self::Declared
        } else {
            Self::Missing
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandRule {
    pub family: ActionKind,
    pub argv_prefix: Vec<String>,
}

impl CommandRule {
    /// Rules cover only exact, authenticated, positively read commands. Any
    /// executable subcommand/option or unrecognized argument rejects the rule.
    pub fn validate(&self, executables: &TrustedExecutables) -> Result<(), String> {
        if self.argv_prefix.is_empty() {
            return Err("allowlist rule needs argv".into());
        }
        if self.argv_prefix.iter().any(|token| token.trim().is_empty()) {
            return Err("allowlist rule has an empty token".into());
        }
        if argv_has_forbidden_rule_semantics(&self.argv_prefix, executables) {
            return Err("allowlist command is not a recognized read-only argv".into());
        }
        Ok(())
    }

    /// Exact matching is intentional: trailing arguments are not implicitly
    /// authorized. They must be represented by a separately validated rule.
    pub fn matches(&self, command: &ActionCommand, executables: &TrustedExecutables) -> bool {
        command.kind == self.family
            && command.argv.len() == self.argv_prefix.len()
            && command
                .argv
                .iter()
                .zip(&self.argv_prefix)
                .all(|(actual, expected)| actual == expected)
            && !argv_has_forbidden_rule_semantics(&command.argv, executables)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FencePolicy {
    pub version: String,
    pub rules: Vec<CommandRule>,
    executables: TrustedExecutables,
}

impl FencePolicy {
    pub fn new(
        version: impl Into<String>,
        rules: Vec<CommandRule>,
        executables: TrustedExecutables,
    ) -> Result<Self, String> {
        for rule in &rules {
            rule.validate(&executables)?;
        }
        Ok(Self {
            version: version.into(),
            rules,
            executables,
        })
    }

    pub fn restrictive(version: impl Into<String>, executables: TrustedExecutables) -> Self {
        Self {
            version: version.into(),
            rules: Vec::new(),
            executables,
        }
    }

    pub fn executables(&self) -> &TrustedExecutables {
        &self.executables
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AllowReason {
    GrantUsed,
    RuleUsed,
    ReadScope,
    WriteScope,
}

impl AllowReason {
    pub const fn word(self) -> &'static str {
        match self {
            Self::GrantUsed => "grant_used",
            Self::RuleUsed => "rule_used",
            Self::ReadScope => "read_scope",
            Self::WriteScope => "write_scope",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyOutcome {
    Allow { reason: AllowReason },
    Gate { risk: RiskClass },
    Deny { reason: &'static str },
}

#[derive(Debug, Clone, Copy)]
pub struct Evaluation<'a> {
    pub adapter: AdapterSupport,
    pub fence: FenceVerdict,
    pub grants: &'a [Grant],
    pub turn: TurnId,
}

pub fn evaluate(
    command: &ActionCommand,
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
    let risk = derive_risk(&command.argv, RiskClass::Read, policy.executables());
    if context
        .grants
        .iter()
        .any(|grant| grant.is_available_for(context.turn, now) && grant.matches(command, now))
    {
        return PolicyOutcome::Allow {
            reason: AllowReason::GrantUsed,
        };
    }
    if risk == RiskClass::Destructive || command.kind.is_always_gated() {
        return PolicyOutcome::Gate { risk };
    }
    if policy
        .rules
        .iter()
        .any(|rule| rule.matches(command, policy.executables()))
    {
        return PolicyOutcome::Allow {
            reason: AllowReason::RuleUsed,
        };
    }
    match risk {
        RiskClass::Read => PolicyOutcome::Allow {
            reason: AllowReason::ReadScope,
        },
        RiskClass::Write => PolicyOutcome::Allow {
            reason: AllowReason::WriteScope,
        },
        RiskClass::Network | RiskClass::Execute | RiskClass::Destructive => {
            PolicyOutcome::Gate { risk }
        }
    }
}

#[cfg(test)]
mod tests;
