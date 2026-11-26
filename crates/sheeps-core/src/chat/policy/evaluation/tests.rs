use super::*;
use crate::chat::gate::{ChatApproval, DecisionScope, HumanActor};
use crate::chat::ids::{ChatApprovalId, GrantId, SessionId};
use std::path::{Path, PathBuf};
use ulid::Ulid;

fn trusted(names: &[&str]) -> (TrustedExecutables, tempfile::TempDir, PathBuf) {
    let (trust, directory) = TrustedExecutables::for_tests(names).unwrap();
    let root = directory.path().to_path_buf();
    (trust, directory, root)
}

fn argv(root: &Path, items: &[&str]) -> Vec<String> {
    let mut values = items
        .iter()
        .map(|item| (*item).to_owned())
        .collect::<Vec<_>>();
    if let Some(program) = values.first_mut() {
        *program = root.join(&*program).display().to_string();
    }
    values
}

fn command(root: &Path, items: &[&str]) -> ActionCommand {
    ActionCommand::new(ActionKind::Exec, argv(root, items), "/repo", Vec::new()).unwrap()
}

fn grant_for(command: &ActionCommand, turn: TurnId, now: Timestamp) -> Grant {
    let mut approval = ChatApproval::request(
        ChatApprovalId::from_ulid(Ulid::new()),
        SessionId::from_ulid(Ulid::new()),
        Some(turn),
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
            now,
        )
        .unwrap()
}

#[test]
fn policy_order_and_turn_aware_grants() {
    let (trust, _directory, root) = trusted(&["cat", "cargo"]);
    let policy = FencePolicy::restrictive("p1", trust.clone());
    let read = command(&root, &["cat", "file"]);
    let turn = TurnId::from_ulid(Ulid::new());
    let other = TurnId::from_ulid(Ulid::new());
    let grants: Vec<Grant> = Vec::new();
    let missing = Evaluation {
        adapter: AdapterSupport::Missing,
        fence: FenceVerdict::Inside,
        grants: &grants,
        turn,
    };
    assert_eq!(
        evaluate(&read, &missing, &policy, Timestamp::from_millis(10)),
        PolicyOutcome::Deny {
            reason: "capability_missing"
        }
    );
    let inside = Evaluation {
        adapter: AdapterSupport::Declared,
        fence: FenceVerdict::Inside,
        grants: &grants,
        turn,
    };
    assert_eq!(
        evaluate(&read, &inside, &policy, Timestamp::from_millis(10)),
        PolicyOutcome::Allow {
            reason: AllowReason::ReadScope
        }
    );

    let bound = grant_for(&read, turn, Timestamp::from_millis(10));
    let wrong_turn = Evaluation {
        grants: std::slice::from_ref(&bound),
        turn: other,
        ..inside
    };
    assert_eq!(
        evaluate(&read, &wrong_turn, &policy, Timestamp::from_millis(20)),
        PolicyOutcome::Allow {
            reason: AllowReason::ReadScope
        }
    );
    let gated = command(&root, &["cargo", "test"]);
    assert_eq!(
        evaluate(&gated, &wrong_turn, &policy, Timestamp::from_millis(20)),
        PolicyOutcome::Gate {
            risk: RiskClass::Execute
        }
    );
    let right_turn = Evaluation {
        grants: std::slice::from_ref(&bound),
        turn,
        ..inside
    };
    assert_eq!(
        evaluate(&gated, &right_turn, &policy, Timestamp::from_millis(20)),
        PolicyOutcome::Gate {
            risk: RiskClass::Execute
        },
        "a grant only authorizes its exact command"
    );
}

#[test]
fn grants_are_checked_with_is_available_for_the_current_turn() {
    let (trust, _directory, root) = trusted(&["cargo"]);
    let policy = FencePolicy::restrictive("p1", trust.clone());
    let command = command(&root, &["cargo", "test"]);
    let turn = TurnId::from_ulid(Ulid::new());
    let other = TurnId::from_ulid(Ulid::new());
    let grant = grant_for(&command, turn, Timestamp::from_millis(10));
    let grants = [grant];
    let context = Evaluation {
        adapter: AdapterSupport::Declared,
        fence: FenceVerdict::Inside,
        grants: &grants,
        turn: other,
    };
    assert_eq!(
        evaluate(&command, &context, &policy, Timestamp::from_millis(20)),
        PolicyOutcome::Gate {
            risk: RiskClass::Execute
        }
    );
    let context = Evaluation { turn, ..context };
    assert_eq!(
        evaluate(&command, &context, &policy, Timestamp::from_millis(20)),
        PolicyOutcome::Allow {
            reason: AllowReason::GrantUsed
        }
    );
}

#[test]
fn rules_are_exact_authenticated_and_read_only() {
    let (trust, _directory, root) = trusted(&["cat", "rg", "git", "cargo"]);
    let read_rule = CommandRule {
        family: ActionKind::Exec,
        argv_prefix: argv(&root, &["cat", "file"]),
    };
    let policy = FencePolicy::new("p1", vec![read_rule.clone()], trust.clone()).unwrap();
    let context = Evaluation {
        adapter: AdapterSupport::Declared,
        fence: FenceVerdict::Inside,
        grants: &[],
        turn: TurnId::from_ulid(Ulid::new()),
    };
    assert_eq!(
        evaluate(
            &command(&root, &["cat", "file"]),
            &context,
            &policy,
            Timestamp::from_millis(10)
        ),
        PolicyOutcome::Allow {
            reason: AllowReason::RuleUsed
        }
    );
    assert!(!read_rule.matches(&command(&root, &["cat", "file", "other"]), &trust));

    for prefix in [
        argv(&root, &["rg", "--pre", "echo"]),
        argv(&root, &["git", "difftool", "--extcmd", "echo"]),
        argv(&root, &["cargo", "test"]),
        vec!["./cat".into(), "file".into()],
        vec!["/tmp/cat".into(), "file".into()],
    ] {
        assert!(
            FencePolicy::new(
                "p1",
                vec![CommandRule {
                    family: ActionKind::Exec,
                    argv_prefix: prefix.clone()
                }],
                trust.clone(),
            )
            .is_err(),
            "{prefix:?}"
        );
    }
}

#[test]
fn executable_options_gate_instead_of_matching_a_safe_prefix() {
    let (trust, _directory, root) = trusted(&["rg", "git", "cargo"]);
    let policy = FencePolicy::restrictive("p1", trust.clone());
    let context = Evaluation {
        adapter: AdapterSupport::Declared,
        fence: FenceVerdict::Inside,
        grants: &[],
        turn: TurnId::from_ulid(Ulid::new()),
    };
    for command in [
        command(&root, &["rg", "pattern", "--pre", "echo"]),
        command(&root, &["git", "difftool", "--extcmd", "echo"]),
        command(&root, &["cargo", "test"]),
    ] {
        assert_eq!(
            evaluate(&command, &context, &policy, Timestamp::from_millis(10)),
            PolicyOutcome::Gate {
                risk: RiskClass::Execute
            },
            "{command:?}"
        );
    }
}
