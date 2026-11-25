//! Política de fence em ordem fixa. A ordem é o contrato, não um detalhe.

use crate::chat::gate::{ActionCommand, ActionKind, Grant, RiskClass};
use crate::time::Timestamp;

/// Regra de allowlist do flock, casada contra o argv canônico.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandRule {
    /// Família coberta.
    pub family: ActionKind,
    /// Prefixo exato de argv.
    pub argv_prefix: Vec<String>,
}

impl CommandRule {
    /// Casa somente quando o argv começa exatamente com o prefixo.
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

/// Conjunto de regras de um flock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FencePolicy {
    /// Versão congelada nas aprovações.
    pub version: String,
    /// Famílias de baixo risco permitidas.
    pub rules: Vec<CommandRule>,
}

impl FencePolicy {
    /// Valida que nenhuma regra cobre verbo destrutivo.
    pub fn new(version: impl Into<String>, rules: Vec<CommandRule>) -> Result<Self, String> {
        const DESTRUCTIVE: &[&str] = &[
            "rm", "rmdir", "drop", "reset", "push", "deploy", "publish", "chmod", "chown", "sudo",
        ];
        for rule in &rules {
            if rule.argv_prefix.is_empty() {
                return Err("allowlist rule needs argv".into());
            }
            let verb = rule.argv_prefix[0].to_ascii_lowercase();
            if DESTRUCTIVE
                .iter()
                .any(|word| verb == *word || verb.ends_with(&format!(" {word}")))
            {
                return Err(format!("allowlist cannot cover destructive verb {verb}"));
            }
        }
        Ok(Self {
            version: version.into(),
            rules,
        })
    }

    /// Política mínima: nada é allowlisted.
    pub fn restrictive(version: impl Into<String>) -> Self {
        Self {
            version: version.into(),
            rules: Vec::new(),
        }
    }
}

/// Resultado da avaliação.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyOutcome {
    /// Permitido, com motivo auditável.
    Allow {
        /// `grant_used`, `rule_used`, `read_scope`, `write_scope`.
        reason: &'static str,
    },
    /// Precisa de decisão humana.
    Gate {
        /// Risco que motiva o gate.
        risk: RiskClass,
    },
    /// Negado sem gate.
    Deny {
        /// `capability_missing` ou `policy_denied`.
        reason: &'static str,
    },
}

/// Contexto da avaliação; nada aqui lê terminal ou disco.
pub struct Evaluation<'a> {
    /// O adaptador suporta a ação?
    pub adapter_compatible: bool,
    /// A ação está dentro do pasto/escopo declarado?
    pub inside_fence: bool,
    /// Grants ativos.
    pub grants: &'a [Grant],
}

/// Avalia na ordem da seção 7.3 do plano.
pub fn evaluate(
    command: &ActionCommand,
    risk: RiskClass,
    context: &Evaluation<'_>,
    policy: &FencePolicy,
    now: Timestamp,
) -> PolicyOutcome {
    if !context.adapter_compatible {
        return PolicyOutcome::Deny {
            reason: "capability_missing",
        };
    }
    if !context.inside_fence {
        return PolicyOutcome::Deny {
            reason: "policy_denied",
        };
    }
    if risk == RiskClass::Destructive || command.kind.is_always_gated() {
        return PolicyOutcome::Gate { risk };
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
    use crate::chat::gate::{DecisionScope, HumanActor};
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
        let mut approval = crate::chat::gate::ChatApproval::request(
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
        approval
            .approve(
                GrantId::from_ulid(Ulid::new()),
                DecisionScope::Once,
                &HumanActor::new("luis"),
                true,
                now,
            )
            .unwrap()
    }

    #[test]
    fn policy_order_matters() {
        let policy = FencePolicy::restrictive("p1");
        let command = exec(&["cargo", "test"]);
        let now = Timestamp::from_millis(10);
        let grants: Vec<Grant> = Vec::new();
        let deny = Evaluation {
            adapter_compatible: false,
            inside_fence: true,
            grants: &grants,
        };
        assert_eq!(
            evaluate(&command, RiskClass::Execute, &deny, &policy, now),
            PolicyOutcome::Deny {
                reason: "capability_missing"
            }
        );
        let outside = Evaluation {
            adapter_compatible: true,
            inside_fence: false,
            grants: &grants,
        };
        assert_eq!(
            evaluate(&command, RiskClass::Execute, &outside, &policy, now),
            PolicyOutcome::Deny {
                reason: "policy_denied"
            }
        );
        let inside = Evaluation {
            adapter_compatible: true,
            inside_fence: true,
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
            adapter_compatible: true,
            inside_fence: true,
            grants: &grants,
        };
        let policy = FencePolicy::new(
            "p1",
            vec![CommandRule {
                family: ActionKind::Exec,
                argv_prefix: vec!["cargo".into()],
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
        assert!(
            FencePolicy::new(
                "p1",
                vec![CommandRule {
                    family: ActionKind::Exec,
                    argv_prefix: vec!["rm".into()],
                }]
            )
            .is_err()
        );
    }
}
