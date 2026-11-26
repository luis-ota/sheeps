//! Regression tests for pinned Codex executable resolution.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use super::{pin_executable, probe_version};

/// Fixtures live under `$HOME`, whose ancestry is owned by the current user.
/// `/tmp` and a Cargo build tree with a group-writable umask are correctly
/// refused as ancestors, so neither suits a trusted executable.
fn scratch(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let base = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::current_exe()
                .unwrap()
                .parent()
                .unwrap()
                .to_path_buf()
        });
    let dir = base.join(format!("sheeps-pin-{name}-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    dir
}

fn write_script(path: &Path, body: &str, mode: u32) {
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn ancestor_or_file_writable_by_others_is_refused() {
    let root = scratch("writable");

    let shared = root.join("shared");
    fs::create_dir(&shared).unwrap();
    fs::set_permissions(&shared, fs::Permissions::from_mode(0o777)).unwrap();
    write_script(
        &shared.join("codex"),
        "#!/bin/sh\necho codex-cli ok\n",
        0o755,
    );
    assert!(
        pin_executable(&shared.join("codex")).is_err(),
        "a world-writable ancestor must be refused"
    );

    let private = root.join("private");
    fs::create_dir(&private).unwrap();
    fs::set_permissions(&private, fs::Permissions::from_mode(0o755)).unwrap();
    write_script(
        &private.join("codex"),
        "#!/bin/sh\necho codex-cli ok\n",
        0o775,
    );
    assert!(
        pin_executable(&private.join("codex")).is_err(),
        "a group-writable executable must be refused"
    );

    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn executable_replaced_after_validation_is_not_run() {
    let root = scratch("swap");
    let bin = root.join("bin");
    fs::create_dir(&bin).unwrap();
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
    let codex = bin.join("codex");
    write_script(&codex, "#!/bin/sh\necho codex-cli pinned\n", 0o755);

    let pinned = pin_executable(&codex).expect("the validated executable is pinned");
    write_script(
        &bin.join("codex.next"),
        "#!/bin/sh\necho codex-cli swapped\n",
        0o755,
    );
    fs::rename(bin.join("codex.next"), &codex).unwrap();

    assert_eq!(probe_version(&pinned).unwrap(), "codex-cli pinned");
    fs::remove_dir_all(&root).unwrap();
}
