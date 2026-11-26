use super::*;
use std::path::Path;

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
        if !program.starts_with('/') {
            *program = root.join(&*program).display().to_string();
        }
    }
    values
}

#[test]
fn executable_identity_is_absolute_authenticated_and_not_a_basename() {
    let (trust, _directory, root) = trusted(&["cat"]);
    let trusted_cat = root.join("cat");
    assert_eq!(
        derive_risk(&argv(&root, &["cat", "file"]), RiskClass::Read, &trust),
        RiskClass::Read
    );
    assert!(trust.resolve(trusted_cat.to_str().unwrap()).is_some());

    let outside = tempfile::tempdir().unwrap();
    let outside_cat = outside.path().join("cat");
    std::fs::write(&outside_cat, b"#!/bin/sh\nexit 0\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&outside_cat, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    assert!(trust.resolve(outside_cat.to_str().unwrap()).is_none());
    assert_eq!(
        derive_risk(
            &[outside_cat.display().to_string(), "file".into()],
            RiskClass::Read,
            &trust,
        ),
        RiskClass::Execute
    );
    assert!(trust.resolve("./cat").is_none());
    assert_eq!(
        derive_risk(&["./cat".into(), "file".into()], RiskClass::Read, &trust,),
        RiskClass::Execute
    );
}

#[test]
fn symlinked_programs_are_rejected_even_inside_a_trusted_root() {
    let directory = tempfile::tempdir().unwrap();
    let target = directory.path().join("real-cat");
    std::fs::write(&target, b"#!/bin/sh\nexit 0\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::os::unix::fs::symlink(&target, directory.path().join("cat")).unwrap();
    }
    let trust = TrustedExecutables::new([directory.path().display().to_string()]).unwrap();
    assert!(
        trust
            .resolve(directory.path().join("cat").to_str().unwrap())
            .is_none()
    );
}

#[test]
fn executable_subcommands_and_options_escalate() {
    let (trust, _directory, root) = trusted(&["rg", "git", "cargo", "busybox", "find"]);
    for command in [
        argv(&root, &["rg", "--pre", "rm -rf x"]),
        argv(&root, &["rg", "--pre=rm -rf x"]),
        argv(&root, &["rg", "--hostname-bin", "/tmp/helper"]),
        argv(&root, &["git", "difftool", "--extcmd", "rm -rf x"]),
        argv(&root, &["cargo", "test"]),
        argv(&root, &["busybox", "sh", "-c", "cat /etc/passwd"]),
        argv(&root, &["find", ".", "-exec", "rm", "{}", ";"]),
    ] {
        assert!(
            derive_risk(&command, RiskClass::Read, &trust) >= RiskClass::Execute,
            "{command:?}"
        );
    }
    assert_eq!(
        derive_risk(
            &argv(&root, &["rg", "--pre", "rm -rf x"]),
            RiskClass::Read,
            &trust,
        ),
        RiskClass::Destructive
    );
    assert_eq!(
        derive_risk(
            &argv(&root, &["rg", "pattern", "file"]),
            RiskClass::Read,
            &trust
        ),
        RiskClass::Read
    );
}

#[test]
fn unrecognized_read_arguments_are_gated() {
    let (trust, _directory, root) = trusted(&["cat", "pwd", "rg"]);
    for command in [
        argv(&root, &["cat", "--unknown", "file"]),
        argv(&root, &["pwd", "extra"]),
        argv(&root, &["rg", "--unknown", "pattern"]),
    ] {
        assert_eq!(
            derive_risk(&command, RiskClass::Read, &trust),
            RiskClass::Execute
        );
    }
    for command in [
        argv(&root, &["cat", "file"]),
        argv(&root, &["cat", "-n", "file"]),
        argv(&root, &["pwd"]),
        argv(&root, &["rg", "pattern", "file"]),
    ] {
        assert_eq!(
            derive_risk(&command, RiskClass::Read, &trust),
            RiskClass::Read
        );
    }
}

#[test]
fn action_kind_also_requires_an_authenticated_program() {
    let (trust, _directory, root) = trusted(&["git", "rm"]);
    assert_eq!(
        derive_action_kind(&argv(&root, &["git", "push"]), ActionKind::Exec, &trust),
        ActionKind::Push
    );
    assert_eq!(
        derive_action_kind(&argv(&root, &["rm", "file"]), ActionKind::Other, &trust),
        ActionKind::Delete
    );
    assert_eq!(
        derive_action_kind(
            &["/tmp/git".into(), "push".into()],
            ActionKind::Exec,
            &trust,
        ),
        ActionKind::Exec
    );
}

#[test]
fn destructive_operands_are_detected_by_key_value_not_verb() {
    let (trust, _directory, root) = trusted(&["dd", "cat"]);
    for command in [
        argv(&root, &["dd", "if=/dev/zero", "of=/fora"]),
        argv(&root, &["dd", "of=/etc/passwd"]),
        argv(&root, &["dd", "if=../outside"]),
    ] {
        assert!(
            derive_risk(&command, RiskClass::Read, &trust) >= RiskClass::Execute,
            "{command:?}"
        );
    }
    // A read command with an unknown key=value operand also fails closed:
    // positional key=value tokens are not implicitly recognized arguments.
    assert_eq!(
        derive_risk(
            &argv(&root, &["cat", "unrecognized=/fora"]),
            RiskClass::Read,
            &trust
        ),
        RiskClass::Execute
    );
}

#[test]
fn destructive_examples_fail_closed() {
    let (trust, _directory, root) = trusted(&[
        "mv", "dd", "tee", "install", "shred", "wipefs", "find", "sed", "perl", "python", "git",
        "rsync", "docker", "kubectl", "xargs",
    ]);
    for command in [
        argv(&root, &["mv", "a", "b"]),
        argv(&root, &["dd", "if=/dev/zero", "of=out"]),
        argv(&root, &["tee", "out"]),
        argv(&root, &["install", "src", "dst"]),
        argv(&root, &["shred", "secret"]),
        argv(&root, &["wipefs", "/dev/sda"]),
        argv(&root, &["find", ".", "-delete"]),
        argv(&root, &["sed", "-i", "s/a/b/", "file"]),
        argv(&root, &["perl", "-pi", "-e", "s/a/b/", "file"]),
        argv(&root, &["python", "-c", "print(1)"]),
        argv(&root, &["git", "clean", "-fdx"]),
        argv(&root, &["rsync", "--delete", "src/", "dst/"]),
        argv(&root, &["docker", "rm", "container"]),
        argv(&root, &["kubectl", "delete", "pod", "name"]),
        argv(&root, &["xargs", "echo"]),
    ] {
        assert!(
            derive_risk(&command, RiskClass::Read, &trust) >= RiskClass::Execute,
            "{command:?}"
        );
    }
}
