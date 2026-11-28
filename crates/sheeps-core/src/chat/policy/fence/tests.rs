use super::*;
use crate::chat::gate::ActionKind;
use std::path::Path;

fn trusted(names: &[&str]) -> (TrustedExecutables, tempfile::TempDir, PathBuf) {
    let (trust, directory) = TrustedExecutables::for_tests(names).unwrap();
    let root = directory.path().to_path_buf();
    (trust, directory, root)
}

fn argv(programs: &Path, items: &[&str]) -> Vec<String> {
    let mut values = items
        .iter()
        .map(|item| (*item).to_owned())
        .collect::<Vec<_>>();
    if let Some(program) = values.first_mut() {
        *program = programs.join(&*program).display().to_string();
    }
    values
}

fn exec_in(programs: &Path, cwd: &Path, items: &[&str]) -> ActionCommand {
    ActionCommand::new(
        ActionKind::Exec,
        argv(programs, items),
        cwd.display().to_string(),
        Vec::new(),
    )
    .unwrap()
}

#[test]
fn fence_is_component_aware() {
    let root = tempfile::tempdir().unwrap();
    let sibling = tempfile::tempdir().unwrap();
    let (_trust, _programs, program_root) = trusted(&["true"]);
    let fence = Fence::new(root.path().display().to_string(), _trust).unwrap();
    assert_eq!(
        fence.check(&exec_in(&program_root, root.path(), &["true"])),
        FenceVerdict::Inside
    );

    let mut outside = exec_in(&program_root, root.path(), &["true"]);
    outside.cwd = sibling.path().display().to_string();
    assert_eq!(fence.check(&outside), FenceVerdict::Outside);

    let mut escape = exec_in(&program_root, root.path(), &["true"]);
    escape.cwd = format!("{}/../etc", root.path().display());
    assert_eq!(fence.check(&escape), FenceVerdict::Outside);

    let mut relative = exec_in(&program_root, root.path(), &["true"]);
    relative.cwd = "repo".into();
    assert_eq!(fence.check(&relative), FenceVerdict::Outside);
}

#[test]
fn untrusted_relative_and_symlinked_argv0_fail_closed() {
    let root = tempfile::tempdir().unwrap();
    let (trust, _programs, program_root) = trusted(&["cat"]);
    let fence = Fence::new(root.path().display().to_string(), trust.clone()).unwrap();
    assert_eq!(
        fence.check(&exec_in(&program_root, root.path(), &["cat", "file"])),
        FenceVerdict::Inside
    );

    let outside = tempfile::tempdir().unwrap();
    let outside_cat = outside.path().join("cat");
    std::fs::write(&outside_cat, b"#!/bin/sh\nexit 0\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&outside_cat, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    assert_eq!(
        fence.check(
            &ActionCommand::new(
                ActionKind::Exec,
                vec![outside_cat.display().to_string(), "file".into()],
                root.path().display().to_string(),
                Vec::new(),
            )
            .unwrap()
        ),
        FenceVerdict::Outside
    );
    assert_eq!(
        fence.check(
            &ActionCommand::new(
                ActionKind::Exec,
                vec!["./cat".into(), "file".into()],
                root.path().display().to_string(),
                Vec::new(),
            )
            .unwrap()
        ),
        FenceVerdict::Outside
    );

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside_cat, program_root.join("cat-link")).unwrap();
        assert_eq!(
            fence.check(
                &ActionCommand::new(
                    ActionKind::Exec,
                    vec![
                        program_root.join("cat-link").display().to_string(),
                        "file".into()
                    ],
                    root.path().display().to_string(),
                    Vec::new(),
                )
                .unwrap()
            ),
            FenceVerdict::Outside
        );
    }
}

#[test]
fn unknown_shell_indirection_fails_closed() {
    let root = tempfile::tempdir().unwrap();
    let (_trust, _programs, program_root) = trusted(&["busybox", "find", "sh", "env"]);
    let fence = Fence::new(root.path().display().to_string(), _trust).unwrap();
    for command in [
        exec_in(
            &program_root,
            root.path(),
            &["busybox", "sh", "-c", "cat /etc/passwd"],
        ),
        exec_in(
            &program_root,
            root.path(),
            &["find", ".", "-exec", "cat", "{}", ";"],
        ),
        exec_in(&program_root, root.path(), &["sh", "-c", "cat inside"]),
        exec_in(
            &program_root,
            root.path(),
            &["env", "sh", "-c", "cat inside"],
        ),
    ] {
        assert_eq!(fence.check(&command), FenceVerdict::Outside, "{command:?}");
    }
}

#[test]
fn executable_subcommands_are_outside_the_fence() {
    let root = tempfile::tempdir().unwrap();
    let (trust, _programs, program_root) = trusted(&["git"]);
    let fence = Fence::new(root.path().display().to_string(), trust).unwrap();

    assert_eq!(
        fence.check(&exec_in(&program_root, root.path(), &["git", "difftool"])),
        FenceVerdict::Outside
    );
    assert_eq!(
        fence.check(&exec_in(&program_root, root.path(), &["git", "status"])),
        FenceVerdict::Inside
    );
}

#[test]
fn git_command_line_alias_configuration_is_outside_the_fence() {
    let root = tempfile::tempdir().unwrap();
    let (trust, _programs, program_root) = trusted(&["git"]);
    let fence = Fence::new(root.path().display().to_string(), trust).unwrap();
    let command = exec_in(
        &program_root,
        root.path(),
        &["git", "-c", "alias.example=!true", "example"],
    );
    assert_eq!(fence.check(&command), FenceVerdict::Outside);
}

#[test]
fn fence_resolves_symlinks_in_cwd_argv_and_paths() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(outside.path().join("secret")).unwrap();
    std::os::unix::fs::symlink(outside.path(), root.path().join("link")).unwrap();
    let (_trust, _programs, program_root) = trusted(&["cat", "true"]);
    let fence = Fence::new(root.path().display().to_string(), _trust).unwrap();

    let mut via_link = exec_in(&program_root, root.path(), &["true"]);
    via_link.cwd = root.path().join("link").display().to_string();
    assert_eq!(fence.check(&via_link), FenceVerdict::Outside);
    for command in [
        exec_in(&program_root, root.path(), &["cat", "link/secret"]),
        exec_in(&program_root, root.path(), &["cat", "link"]),
        exec_in(&program_root, root.path(), &["cat", "link/file"]),
        exec_in(&program_root, root.path(), &["cat", "/etc/passwd"]),
        exec_in(&program_root, root.path(), &["cat", "../escape"]),
        exec_in(&program_root, root.path(), &["cat", "--out=link/secret"]),
    ] {
        assert_eq!(fence.check(&command), FenceVerdict::Outside, "{command:?}");
    }
    assert_eq!(
        fence.check(&exec_in(
            &program_root,
            root.path(),
            &["cat", "inside/file"]
        )),
        FenceVerdict::Inside
    );

    let mut paths = exec_in(&program_root, root.path(), &["true"]);
    paths.paths = vec!["file:/etc/passwd".into()];
    assert_eq!(fence.check(&paths), FenceVerdict::Outside);
    paths.paths = vec!["branch:fix/retry".into(), "file:inside/x".into()];
    assert_eq!(fence.check(&paths), FenceVerdict::Inside);
}

#[test]
fn attached_short_options_and_dangling_symlinks_fail_closed() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let missing_target = outside.path().join("not-created-yet");
    std::os::unix::fs::symlink(&missing_target, root.path().join("link")).unwrap();
    let (_trust, _programs, program_root) = trusted(&["cat", "cc"]);
    let fence = Fence::new(root.path().display().to_string(), _trust).unwrap();
    assert_eq!(
        fence.check(&exec_in(
            &program_root,
            root.path(),
            &["cc", "-o/tmp/out", "main.c"]
        )),
        FenceVerdict::Outside
    );
    assert_eq!(
        fence.check(&exec_in(
            &program_root,
            root.path(),
            &["cc", "-I/etc", "main.c"]
        )),
        FenceVerdict::Outside
    );
    assert_eq!(
        fence.check(&exec_in(
            &program_root,
            root.path(),
            &["cc", "-o", "output", "main.c"]
        )),
        FenceVerdict::Inside
    );
    assert_eq!(
        fence.check(&exec_in(
            &program_root,
            root.path(),
            &["cat", "link/new-file"]
        )),
        FenceVerdict::Outside
    );
    assert_eq!(
        fence.check(&exec_in(&program_root, root.path(), &["cat", "new-file"])),
        FenceVerdict::Inside
    );
}

#[test]
fn key_value_operands_outside_the_fence_fail_closed() {
    let root = tempfile::tempdir().unwrap();
    let (trust, _programs, program_root) = trusted(&["dd", "cat"]);
    let fence = Fence::new(root.path().display().to_string(), trust).unwrap();

    // `dd of=/outside` carries the output path in the value of a key=value
    // operand. It must be resolved, not treated as a literal filename.
    assert_eq!(
        fence.check(&exec_in(
            &program_root,
            root.path(),
            &["dd", "if=/dev/zero", "of=/outside"],
        )),
        FenceVerdict::Outside
    );
    assert_eq!(
        fence.check(&exec_in(
            &program_root,
            root.path(),
            &["dd", "if=/outside", "of=inside/out"],
        )),
        FenceVerdict::Outside
    );
    assert_eq!(
        fence.check(&exec_in(
            &program_root,
            root.path(),
            &["dd", "if=inside/in", "of=inside/out"],
        )),
        FenceVerdict::Inside
    );

    // An unrecognized key=value operand must not be certified as inside just
    // because the whole token is not a path shape.
    assert_eq!(
        fence.check(&exec_in(
            &program_root,
            root.path(),
            &["cat", "unrecognized=/outside"],
        )),
        FenceVerdict::Outside
    );
}

#[test]
fn executable_options_of_read_programs_fail_closed() {
    let root = tempfile::tempdir().unwrap();
    let (trust, _programs, program_root) = trusted(&["rg", "git", "cat"]);
    let fence = Fence::new(root.path().display().to_string(), trust).unwrap();

    // `rg --pre` and `rg --hostname-bin` spawn arbitrary programs. Every
    // spelling (separate value, `--opt=value`, short option) must be refused.
    for command in [
        exec_in(&program_root, root.path(), &["rg", "--pre", "/bin/sh"]),
        exec_in(
            &program_root,
            root.path(),
            &["rg", "--pre=/bin/sh", "pattern"],
        ),
        exec_in(
            &program_root,
            root.path(),
            &["rg", "--hostname-bin", "/bin/sh"],
        ),
        exec_in(
            &program_root,
            root.path(),
            &["rg", "--hostname-bin=/bin/sh"],
        ),
        // `git --open-files-in-pager`, `--extcmd` and `--ext-cmd` likewise run
        // an attacker-chosen program behind a read command.
        exec_in(
            &program_root,
            root.path(),
            &["git", "--open-files-in-pager", "sh"],
        ),
        exec_in(
            &program_root,
            root.path(),
            &["git", "--open-files-in-pager=sh"],
        ),
        exec_in(&program_root, root.path(), &["git", "--extcmd", "sh"]),
        exec_in(&program_root, root.path(), &["git", "--extcmd=sh"]),
        exec_in(&program_root, root.path(), &["git", "--ext-cmd", "sh"]),
        exec_in(&program_root, root.path(), &["git", "--ext-cmd=sh"]),
    ] {
        assert_eq!(fence.check(&command), FenceVerdict::Outside, "{command:?}");
    }

    // A plain read command carrying no executable option is still inside.
    assert_eq!(
        fence.check(&exec_in(&program_root, root.path(), &["cat", "file"])),
        FenceVerdict::Inside
    );
}
