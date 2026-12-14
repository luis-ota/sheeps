//! Integration tests with fixture executables.
//!
//! Fixtures are small shell scripts that print canned answers. No test runs a
//! real vendor CLI, reads the owner's config or touches the network.
//!
//! Pinning requires every ancestor directory to be private to this user, and
//! `/tmp` is writable by everyone. Fixtures therefore live under
//! `$XDG_RUNTIME_DIR` when it exists, and under `$HOME` otherwise. Each
//! [`Scratch`] is `0755` (not group or other writable) and removes its
//! directory on drop, so nothing is left behind.

#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sheeps_core::config::{FlockConfig, SetupConfig, SheepsConfig};
use sheeps_core::integrations::IntegrationsConfig;
use sheeps_core::onboarding::OnboardingState;

use super::install::{Kind, Manager, Tools, install_command};
use super::parse;
use super::process::{self, ExternalCommand, Found, PROBE_VARS, ProbeFailure, Trusted, find_in};
use super::store;
use super::tools::{Gcloud, Github, Instabox, Rclone, Stripe};
use super::{Action, Auth, Integration, Report, State, catalog, report_for};

/// A private scratch directory removed when dropped.
pub struct Scratch {
    dir: PathBuf,
}

impl Scratch {
    /// Creates a fresh `0755` directory under `$HOME`, so every fixture passes
    /// the pinning checks.
    pub fn new(name: &str) -> Self {
        // $XDG_RUNTIME_DIR (/run/user/<uid>) is private to the user and has
        // root-owned ancestors, so it passes the checks; $HOME is the fallback.
        let base = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|dir| dir.is_dir())
            .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
            .expect("XDG_RUNTIME_DIR or HOME is set for fixtures");
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = base.join(format!("sheeps-int-{name}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&dir).expect("scratch dir");
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).expect("scratch mode");
        Self { dir }
    }

    /// The directory itself.
    pub fn path(&self) -> &Path {
        &self.dir
    }

    /// Writes an executable script named `name` into `dir` with `mode`.
    pub fn script(&self, dir: &Path, name: &str, body: &str, mode: u32) -> PathBuf {
        fs::create_dir_all(dir).expect("script dir");
        fs::set_permissions(dir, fs::Permissions::from_mode(0o755)).expect("script dir mode");
        let path = dir.join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("script");
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).expect("script mode");
        path
    }

    /// Writes a trusted fixture `name` in the scratch root and resolves it.
    pub fn found(&self, name: &str, body: &str) -> Found {
        self.script(&self.dir, name, body, 0o755);
        find_in(vec![self.dir.clone()], name)
    }

    /// A trusted fixture executable, or a panic if it is not trusted.
    pub fn trusted(&self, name: &str, body: &str) -> Trusted {
        match self.found(name, body) {
            Found::Trusted(trusted) => trusted,
            _ => panic!("fixture {name} must be trusted"),
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// A trusted install command for TUI tests. The fixtures are removed once the
/// command is built; the pinned descriptors keep the command valid.
pub fn sample_install_command() -> ExternalCommand {
    // Homebrew installs run without sudo, so the sample does not need root-owned files.
    let scratch = Scratch::new("sample-install");
    let brew = scratch.trusted("brew", "exit 0");
    let tools = Tools {
        manager: Some(Manager {
            kind: Kind::Brew,
            binary: brew,
        }),
        sudo: None,
    };
    install_command("github", &tools).expect("sample install command")
}

/// A trusted login command for TUI tests, built like [`sample_install_command`].
pub fn sample_login_command() -> ExternalCommand {
    let scratch = Scratch::new("sample-login");
    let gcloud = scratch.trusted("gcloud", "exit 0");
    ExternalCommand::new(gcloud, vec!["auth".to_owned(), "login".to_owned()])
}

fn report(integration: &dyn Integration, found: Found, active: bool) -> Report {
    report_for(integration, found, active, &Tools::default())
}

fn trusted_of(found: Found) -> Trusted {
    match found {
        Found::Trusted(trusted) => trusted,
        _ => panic!("fixture must be trusted"),
    }
}

#[test]
fn catalog_ids_are_unique_lowercase_and_stable() {
    let ids: Vec<&str> = catalog().iter().map(|(id, _, _)| *id).collect();
    assert_eq!(ids, ["instabox", "stripe", "github", "rclone", "gcloud"]);
    for (id, name, _) in catalog() {
        assert!(
            name.chars().all(|ch| !ch.is_uppercase()),
            "{name} is lowercase"
        );
        assert!(sheeps_core::integrations::INTEGRATION_IDS.contains(&id));
    }
}

#[test]
fn missing_cli_offers_no_command_without_a_trusted_manager() {
    let github = report(&Github, Found::Missing, false);
    assert_eq!(github.state, State::NotInstalled);
    assert_eq!(github.actions, [Action::Install, Action::Refresh]);
    assert!(github.install.is_none(), "no trusted manager, no command");
    assert!(
        github
            .details
            .iter()
            .any(|line| line.contains("official guide"))
    );
}

#[test]
fn privileged_install_refuses_a_manager_and_sudo_owned_by_the_user() {
    // Fixtures are owned by this user, exactly like ~/.local/bin/pacman. sudo
    // would run that manager by path, so the recipe must refuse to build.
    let scratch = Scratch::new("install-recipe");
    let sudo = scratch.trusted("sudo", "exit 0");
    let pacman = scratch.trusted("pacman", "exit 0");
    let tools = Tools {
        manager: Some(Manager {
            kind: Kind::Pacman,
            binary: pacman,
        }),
        sudo: Some(sudo),
    };
    assert!(
        install_command("github", &tools).is_none(),
        "a user-owned manager cannot be run with sudo"
    );
    assert!(
        install_command("instabox", &tools).is_none(),
        "instabox stays manual"
    );
}

#[cfg(unix)]
#[test]
fn root_owned_chain_accepts_system_paths_and_refuses_user_owned_ones() {
    assert!(process::root_owned_chain(Path::new("/usr/bin/env")));
    let scratch = Scratch::new("chain");
    let user_owned = scratch.script(scratch.path(), "pacman", "exit 0", 0o755);
    assert!(
        !process::root_owned_chain(&user_owned),
        "a file and ancestors owned by the user are refused"
    );
}

#[cfg(unix)]
#[test]
fn brew_recipe_runs_without_sudo_and_is_built_from_the_pinned_manager() {
    let scratch = Scratch::new("brew-recipe");
    let brew = scratch.trusted("brew", "exit 0");
    let tools = Tools {
        manager: Some(Manager {
            kind: Kind::Brew,
            binary: brew.clone(),
        }),
        sudo: None,
    };
    let command = install_command("github", &tools).expect("brew recipe for gh");
    assert!(
        command
            .display()
            .starts_with(&brew.path().display().to_string())
    );
    assert!(command.display().ends_with("install gh"));
}

#[cfg(unix)]
#[test]
fn pinned_descriptor_stays_open_while_the_handle_is_held() {
    let scratch = Scratch::new("cloexec");
    let script = scratch.script(scratch.path(), "pinned", "exit 0", 0o755);
    let found = find_in(vec![scratch.path().to_path_buf()], "pinned");
    let Found::Trusted(_pinned) = found else {
        panic!("fixture must be trusted");
    };
    let target = fs::canonicalize(&script).expect("canonical");
    let mut seen = 0;
    for entry in fs::read_dir("/proc/self/fd").expect("fd table").flatten() {
        let Ok(link) = fs::read_link(entry.path()) else {
            continue;
        };
        if link != target {
            continue;
        }
        seen += 1;
    }
    // Held open on purpose: a script run through /proc/self/fd/<n> reads itself
    // by that name, so the descriptor must survive exec. It closes on drop.
    assert!(seen >= 1, "the pinned descriptor is open while held");
}

#[test]
fn the_validated_path_is_fixed_when_the_name_is_swapped_afterwards() {
    let scratch = Scratch::new("swap-path");
    let real = scratch.script(&scratch.path().join("real"), "tool", "exit 0", 0o755);
    let other = scratch.script(&scratch.path().join("other"), "tool", "exit 0", 0o755);
    let bin = scratch.path().join("bin");
    fs::create_dir_all(&bin).expect("bin");
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).expect("mode");
    std::os::unix::fs::symlink(&real, bin.join("tool")).expect("link");

    let trusted = trusted_of(find_in(vec![bin.clone()], "tool"));
    let validated = fs::canonicalize(&real).expect("canonical");
    assert_eq!(trusted.path(), validated.as_path());

    // Retarget the name after validation: what sudo would be given must not move.
    fs::remove_file(bin.join("tool")).expect("unlink");
    std::os::unix::fs::symlink(&other, bin.join("tool")).expect("relink");
    assert_eq!(
        trusted.path(),
        validated.as_path(),
        "the label was fixed at validation"
    );
    assert_ne!(
        trusted.path(),
        fs::canonicalize(&other).expect("canonical").as_path()
    );
}

#[test]
fn a_root_owned_system_sudo_and_manager_build_the_privileged_recipe() {
    // Only fixes the system executables; nothing is run. Skips when the host has
    // no sudo, no package manager of the privileged kind, or no root-owned pair.
    let tools = Tools::detect();
    let (Some(manager), Some(sudo)) = (tools.manager.clone(), tools.sudo.clone()) else {
        eprintln!("skipped: no system sudo and package manager");
        return;
    };
    if !matches!(manager.kind, Kind::Pacman | Kind::AptGet | Kind::Dnf) {
        eprintln!("skipped: the system package manager is not privileged-kind");
        return;
    }
    let Some(command) = install_command("rclone", &tools) else {
        eprintln!("skipped: the system pair is not root-owned on this host");
        return;
    };
    let text = command.display();
    assert!(
        text.starts_with(&sudo.path().display().to_string()),
        "sudo is the program: {text}"
    );
    assert!(
        text.contains(&manager.binary.path().display().to_string()),
        "the manager runs by its validated path: {text}"
    );
    assert!(text.ends_with("rclone"), "the recipe names rclone: {text}");
}

#[test]
fn display_removes_control_characters_from_arguments() {
    let scratch = Scratch::new("display-controls");
    let tool = scratch.trusted("tool", "exit 0");
    let command = process::ExternalCommand::new(tool, vec!["a\u{7}b\u{1b}[31m".to_owned()]);
    let text = command.display();
    assert!(
        !text.chars().any(|ch| ch.is_control()),
        "no control characters: {text:?}"
    );
}

#[test]
fn install_and_login_run_the_validated_inode_not_a_name() {
    let scratch = Scratch::new("pinned-run");
    let out = scratch.path().join("out.txt");
    let tool = scratch.trusted("tool", &format!("echo original > '{}'", out.display()));
    let command = process::ExternalCommand::new(tool, Vec::new());

    // Replace the file on disk after validation, as a racing writer would.
    let replacement = scratch.path().join("tool.next");
    fs::write(
        &replacement,
        format!("#!/bin/sh\necho replaced > '{}'\n", out.display()),
    )
    .expect("replacement");
    fs::set_permissions(&replacement, fs::Permissions::from_mode(0o755)).expect("mode");
    fs::rename(&replacement, scratch.path().join("tool")).expect("swap");

    let status = command.run().expect("runs");
    assert_eq!(status, Some(0));
    let out = fs::read_to_string(scratch.path().join("out.txt")).expect("out written");
    assert_eq!(
        out, "original\n",
        "the pinned inode ran, not the replacement"
    );
}

#[test]
fn display_quotes_every_argument_that_is_not_a_plain_word() {
    let scratch = Scratch::new("display");
    let tool = scratch.trusted("tool", "exit 0");
    let command = process::ExternalCommand::new(tool, vec!["a b".to_owned(), "x'y".to_owned()]);
    let text = command.display();
    assert!(text.ends_with(" 'a b' 'x'\\''y'"), "exact quoting: {text}");
}

#[test]
fn unsafe_executable_is_refused_and_its_marker_is_never_written() {
    let scratch = Scratch::new("unsafe");
    let marker = scratch.path().join("ran.txt");
    let body = format!("echo ran > '{}'", marker.display());
    scratch.script(scratch.path(), "gh", &body, 0o777);
    let found = find_in(vec![scratch.path().to_path_buf()], "gh");
    assert!(
        matches!(found, Found::Refused(_)),
        "group/other writable is refused"
    );

    let refused = report(&Github, found, false);
    assert_eq!(refused.state, State::Error);
    assert!(refused.summary.contains("refused"));
    assert!(!marker.exists(), "the refused executable must not have run");
}

#[test]
fn symlinked_brew_style_install_is_accepted_through_its_validated_target() {
    let scratch = Scratch::new("symlink");
    let real = scratch.path().join("real");
    fs::create_dir_all(&real).expect("real dir");
    fs::set_permissions(&real, fs::Permissions::from_mode(0o755)).expect("mode");
    let target = scratch.script(&real, "gh", "exit 0", 0o755);
    let bin = scratch.path().join("bin");
    fs::create_dir_all(&bin).expect("bin dir");
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).expect("mode");
    std::os::unix::fs::symlink(&target, bin.join("gh")).expect("symlink");

    match find_in(vec![bin], "gh") {
        Found::Trusted(trusted) => {
            assert_eq!(
                trusted.path(),
                fs::canonicalize(&target).expect("canonical").as_path(),
                "the label is the validated target"
            );
        }
        _ => panic!("a symlink to a trusted target is accepted"),
    }
}

#[test]
fn signed_in_but_not_activated_is_inactive_and_offers_activate() {
    let scratch = Scratch::new("gh-ok");
    let found = scratch.found(
        "gh",
        "case \"$1\" in --version) echo 'gh version 2.90.0 (test)' ;; auth) exit 0 ;; esac",
    );
    let github = report(&Github, found, false);
    assert_eq!(github.state, State::Inactive);
    assert_eq!(github.actions, [Action::Activate, Action::Refresh]);
    assert!(
        github
            .details
            .iter()
            .any(|line| line == "version: gh version 2.90.0 (test)")
    );
    assert!(
        github
            .details
            .iter()
            .any(|line| line.contains("not active"))
    );
}

#[test]
fn an_active_grant_offers_deactivate() {
    let scratch = Scratch::new("gh-active");
    let found = scratch.found("gh", "case \"$1\" in auth) exit 0 ;; esac");
    let github = report(&Github, found, true);
    assert_eq!(github.state, State::Active);
    assert_eq!(github.actions, [Action::Deactivate, Action::Refresh]);
}

#[test]
fn gh_checks_only_the_active_account_without_refreshing_and_logs_in_officially() {
    let scratch = Scratch::new("gh-args");
    let args_file = scratch.path().join("args.txt");
    let body = format!("echo \"$*\" > '{}'\nexit 1", args_file.display());
    let found = scratch.found("gh", &body);
    let trusted = trusted_of(found);
    let github = report(&Github, Found::Trusted(trusted.clone()), false);
    assert_eq!(
        fs::read_to_string(&args_file)
            .expect("args recorded")
            .trim(),
        "auth status --active --hostname github.com --no-refresh",
        "exact official flags"
    );
    assert_eq!(github.state, State::NeedsAuth);
    assert_eq!(
        github.login.expect("login").display().rsplit(' ').next(),
        Some("login")
    );
}

#[test]
fn gh_expired_token_reads_as_needs_auth() {
    let scratch = Scratch::new("gh-expired");
    let found = scratch.found(
        "gh",
        "case \"$1\" in auth) echo 'token expired' ; exit 1 ;; esac",
    );
    let github = report(&Github, found, false);
    assert_eq!(github.state, State::NeedsAuth);
    assert_eq!(github.actions, [Action::Reauthenticate, Action::Refresh]);
}

#[test]
fn a_token_printed_by_a_cli_never_reaches_the_report() {
    let scratch = Scratch::new("leak-auth");
    let found = scratch.found(
        "gh",
        "case \"$1\" in auth) echo 'Token: gho_SECRETFIXTUREVALUE12345'; exit 1 ;; esac",
    );
    let github = report(&Github, found, false);
    let whole = format!("{} {:?} {:?}", github.summary, github.details, github.login);
    assert!(!whole.contains("gho_SECRET"));
}

#[test]
fn a_token_in_the_version_line_is_not_shown() {
    let scratch = Scratch::new("leak-version");
    let found = scratch.found(
        "gh",
        "case \"$1\" in --version) echo 'gho_SECRETVERSIONLINE0123456789abcdef' ;; auth) exit 0 ;; esac",
    );
    let github = report(&Github, found, false);
    let whole = format!("{:?}", github.details);
    assert!(!whole.contains("gho_SECRET"));
    assert!(github.details.iter().any(|line| line == "version: unknown"));
}

#[test]
fn instabox_counts_boxes_and_never_shows_them() {
    let scratch = Scratch::new("instabox-ok");
    let listing = r#"[{"name":"dev","status":"running","metadata":{"session":"x"}},{"name":"ci-1","status":"paused","extra":{"token":"nope"}}]"#;
    let found = scratch.found(
        "instabox",
        &format!("case \"$1\" in ls) echo '{listing}' ;; esac"),
    );
    let box_report = report(&Instabox, found, false);
    assert_eq!(box_report.state, State::Inactive);
    assert!(box_report.summary.contains("2 boxes"));
    assert!(!format!("{:?}", box_report).contains("nope"));
}

#[test]
fn malformed_listing_is_an_error_not_a_success() {
    let scratch = Scratch::new("instabox-bad");
    let found = scratch.found(
        "instabox",
        "case \"$1\" in ls) echo 'not json at all' ;; esac",
    );
    let box_report = report(&Instabox, found, false);
    assert_eq!(box_report.state, State::Error);
    assert!(box_report.summary.contains("not json"));
}

#[test]
fn expired_instabox_session_reads_as_needs_auth_and_keeps_deactivate_when_active() {
    let scratch = Scratch::new("instabox-expired");
    let found = scratch.found(
        "instabox",
        "case \"$1\" in ls) echo 'expired' >&2; exit 3 ;; esac",
    );
    let box_report = report(&Instabox, found, true);
    assert_eq!(box_report.state, State::NeedsAuth);
    assert_eq!(
        box_report.actions,
        [Action::Reauthenticate, Action::Deactivate, Action::Refresh]
    );
}

#[test]
fn stripe_reads_whoami_and_fails_closed_on_old_clis() {
    let scratch = Scratch::new("stripe-ok");
    let signed = scratch.found(
        "stripe",
        "case \"$1\" in whoami) echo '{\"authenticated\": true, \"test_mode_key\": {\"available\": true, \"expires_at\": null}}' ;; esac",
    );
    assert_eq!(report(&Stripe, signed, false).state, State::Inactive);

    let scratch = Scratch::new("stripe-out");
    let out = scratch.found(
        "stripe",
        "case \"$1\" in whoami) echo '{\"authenticated\": false}'; exit 1 ;; esac",
    );
    assert_eq!(report(&Stripe, out, false).state, State::NeedsAuth);

    let scratch = Scratch::new("stripe-old");
    let old = scratch.found("stripe", "echo 'unknown command whoami'; exit 1");
    let old_report = report(&Stripe, old, false);
    assert_eq!(old_report.state, State::Error);
    assert!(old_report.summary.contains("update the stripe cli"));
}

#[test]
fn stripe_expired_key_reads_as_needs_auth_and_unknown_expiry_formats_fail_closed() {
    let scratch = Scratch::new("stripe-expired");
    let expired = scratch.found(
        "stripe",
        "case \"$1\" in whoami) echo '{\"authenticated\": true, \"live_mode_key\": {\"available\": true, \"expires_at\": 1}}' ;; esac",
    );
    let expired_report = report(&Stripe, expired, false);
    assert_eq!(expired_report.state, State::NeedsAuth);
    assert!(expired_report.summary.contains("expired"));

    let scratch = Scratch::new("stripe-format");
    let odd = scratch.found(
        "stripe",
        "case \"$1\" in whoami) echo '{\"authenticated\": true, \"live_mode_key\": {\"available\": true, \"expires_at\": \"2030-01-01\"}}' ;; esac",
    );
    assert_eq!(report(&Stripe, odd, false).state, State::Error);
}

#[test]
fn gcloud_counts_active_accounts_and_expired_credentials_need_auth() {
    let scratch = Scratch::new("gcloud");
    let signed = scratch.found(
        "gcloud",
        "case \"$1\" in auth) echo '[{\"account\":\"person@example.test\",\"status\":\"ACTIVE\"}]' ;; esac",
    );
    let signed_report = report(&Gcloud, signed, false);
    assert_eq!(signed_report.state, State::Inactive);
    assert!(!format!("{signed_report:?}").contains("person@example.test"));

    let scratch = Scratch::new("gcloud-none");
    let none = scratch.found("gcloud", "case \"$1\" in auth) echo '[]' ;; esac");
    assert_eq!(report(&Gcloud, none, false).state, State::NeedsAuth);

    let scratch = Scratch::new("gcloud-expired");
    let expired = scratch.found(
        "gcloud",
        "case \"$1\" in auth) echo '[{\"account\":\"a@b.test\",\"status\":\"\"}]' ;; esac",
    );
    assert_eq!(report(&Gcloud, expired, false).state, State::NeedsAuth);

    let scratch = Scratch::new("gcloud-bad");
    let bad = scratch.found("gcloud", "case \"$1\" in auth) echo '{}' ;; esac");
    assert_eq!(report(&Gcloud, bad, false).state, State::Error);
}

#[test]
fn rclone_treats_a_configured_remote_as_signed_in_and_rejects_bad_names() {
    let scratch = Scratch::new("rclone");
    let configured = scratch.found(
        "rclone",
        "case \"$1\" in listremotes) printf 'gdrive:\\nbad name:\\n' ;; esac",
    );
    let configured_report = report(&Rclone, configured, false);
    assert_eq!(configured_report.state, State::Inactive);
    assert!(configured_report.summary.contains("1 remote configured"));

    let scratch = Scratch::new("rclone-none");
    let none = scratch.found("rclone", "case \"$1\" in listremotes) echo '' ;; esac");
    let none_report = report(&Rclone, none, false);
    assert_eq!(none_report.state, State::NeedsAuth);
    let login = none_report.login.expect("login offered");
    assert_eq!(login.display().rsplit(' ').next(), Some("config"));
}

#[test]
fn a_probe_that_hangs_is_an_error_after_the_deadline() {
    let scratch = Scratch::new("hang");
    let found = scratch.found("gh", "case \"$1\" in auth) exec sleep 30 ;; esac");
    let started = std::time::Instant::now();
    let github = report(&Github, found, false);
    assert_eq!(github.state, State::Error);
    assert!(github.summary.contains("did not answer in time"));
    assert!(
        started.elapsed() < Duration::from_secs(15),
        "bounded by the deadlines"
    );
}

#[test]
fn an_oversized_answer_is_an_error() {
    let scratch = Scratch::new("big");
    let found = scratch.found(
        "gh",
        "case \"$1\" in auth) head -c 2097152 /dev/zero | tr '\\0' a ;; esac",
    );
    let github = report(&Github, found, false);
    assert_eq!(github.state, State::Error);
    assert!(github.summary.contains("too large"));
}

#[test]
fn probe_environment_is_the_allowlist_and_nothing_else() {
    let scratch = Scratch::new("env");
    let envfile = scratch.path().join("env.txt");
    let tool = scratch.trusted("envdump", &format!("env > '{}'", envfile.display()));
    let output = process::probe(&tool, &[], 1024 * 1024, Duration::from_secs(3)).expect("answers");
    assert_eq!(output.code, Some(0));
    let dump = fs::read_to_string(&envfile).expect("env recorded");
    for line in dump.lines() {
        let name = line.split('=').next().unwrap_or_default();
        // The shell may export its own bookkeeping; those are not sheeps' variables.
        let shell = ["PWD", "OLDPWD", "SHLVL", "_"];
        let allowed = PROBE_VARS.contains(&name)
            || ["PATH", "NO_COLOR", "TERM"].contains(&name)
            || shell.contains(&name);
        assert!(allowed, "{name} must not reach a probe");
        let upper = name.to_uppercase();
        for secret in ["TOKEN", "SECRET", "PASS", "API_KEY", "CREDENTIAL"] {
            assert!(!upper.contains(secret), "{name} looks like a credential");
        }
    }
}

#[test]
fn probe_stdin_is_closed() {
    let scratch = Scratch::new("stdin");
    let tool = scratch.trusted("reader", "read x; echo \"stdin=[$x]\"");
    let output = process::probe(&tool, &[], 1024, Duration::from_secs(3)).expect("answers");
    assert_eq!(output.stdout, b"stdin=[]\n");
}

#[test]
fn timeout_kills_the_whole_probe_process_group() {
    let scratch = Scratch::new("group");
    let pid_file = scratch.path().join("child.pid");
    let body = format!("sleep 30 & echo $! > '{}'\nwait", pid_file.display());
    let tool = scratch.trusted("grouped", &body);
    let result = process::probe(&tool, &[], 1024, Duration::from_millis(400));
    assert_eq!(result, Err(ProbeFailure::Timeout));

    let pid = fs::read_to_string(&pid_file).expect("child pid recorded");
    let stat = PathBuf::from("/proc").join(pid.trim()).join("stat");
    let mut gone = false;
    for _ in 0..40 {
        match fs::read_to_string(&stat) {
            Err(_) => {
                gone = true;
                break;
            }
            Ok(text) if text.contains(") Z") => {
                gone = true;
                break;
            }
            Ok(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
    assert!(gone, "the background child of a timed-out probe was killed");
}

#[test]
fn install_recipes_are_fixed_argv_without_shell() {
    let scratch = Scratch::new("recipes");
    let sudo = scratch.trusted("sudo", "exit 0");
    let apt = scratch.trusted("apt-get", "exit 0");
    let privileged = Tools {
        manager: Some(Manager {
            kind: Kind::AptGet,
            binary: apt,
        }),
        sudo: Some(sudo),
    };
    assert!(
        install_command("rclone", &privileged).is_none(),
        "a user-owned apt-get is never run through sudo"
    );
    let brew = scratch.trusted("brew", "exit 0");
    let unprivileged = Tools {
        manager: Some(Manager {
            kind: Kind::Brew,
            binary: brew,
        }),
        sudo: None,
    };
    let rclone = install_command("rclone", &unprivileged).expect("brew recipe for rclone");
    assert!(rclone.display().ends_with("install rclone"));
    assert!(
        install_command("gcloud", &privileged).is_none(),
        "gcloud has no apt recipe"
    );
}

#[cfg(not(target_os = "linux"))]
#[test]
fn pinning_is_refused_off_linux_with_a_clear_reason() {
    let scratch = Scratch::new("off-linux");
    scratch.script(scratch.path(), "gh", "exit 0", 0o755);
    match find_in(vec![scratch.path().to_path_buf()], "gh") {
        Found::Refused(reason) => assert!(reason.contains("linux only")),
        _ => panic!("pinning is linux only"),
    }
}

#[test]
fn store_refuses_grants_before_onboarding_and_writes_privately_after_it() {
    let dir = std::env::temp_dir().join(format!("sheeps-store-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("dir");
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).expect("mode");
    let path = crate::onboarding::write::config_path(&dir);
    let pending = SheepsConfig {
        flock: Some(FlockConfig {
            id: "01ARZ3NDEKTSV4RRFFQ69G5FAV".to_owned(),
        }),
        ..SheepsConfig::default()
    };
    crate::onboarding::write::write_new_config(&path, &pending).expect("written");
    assert!(store::save(Some(&path), IntegrationsConfig::default()).is_err());
    assert!(
        store::activate(Some(&path), "gcloud").is_err(),
        "not onboarded"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn grants_are_written_under_a_lock_with_private_modes() {
    let dir = std::env::temp_dir().join(format!("sheeps-lock-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("dir");
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).expect("mode");
    let path = crate::onboarding::write::config_path(&dir);
    let onboarded = SheepsConfig {
        flock: Some(FlockConfig {
            id: "01ARZ3NDEKTSV4RRFFQ69G5FAV".to_owned(),
        }),
        setup: Some(SetupConfig::new(OnboardingState::Done)),
        ..SheepsConfig::default()
    };
    crate::onboarding::write::write_new_config(&path, &onboarded).expect("written");
    store::activate(Some(&path), "gcloud").expect("activates");
    let loaded = store::load(Some(&path)).expect("loads");
    assert!(
        loaded
            .integrations
            .grant("gcloud")
            .is_some_and(|grant| grant.active)
    );
    assert!(loaded.flock.is_some(), "other fields survive");
    let mode = fs::metadata(&path).expect("config").permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    let lock = fs::metadata(dir.join("config.toml.lock")).expect("lock file");
    assert_eq!(lock.permissions().mode() & 0o777, 0o600);
    store::deactivate(Some(&path), "gcloud").expect("deactivates");
    assert!(
        store::load(Some(&path))
            .expect("loads")
            .integrations
            .grant("gcloud")
            .is_none()
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn missing_config_location_means_defaults_and_no_writes() {
    let loaded = store::load(None).expect("defaults");
    assert!(loaded.integrations.is_default());
    assert!(store::save(None, IntegrationsConfig::default()).is_err());
    assert!(store::activate(None, "gcloud").is_err());
}

#[test]
fn auth_variants_keep_their_reasons_fixed() {
    let unknown = Auth::Unknown {
        reason: "the cli did not answer in time",
    };
    assert_ne!(unknown, Auth::Missing { reason: "x" });
}

#[test]
fn rclone_expired_token_fixture_returns_needs_auth() {
    let expired_conf = r#"[gdrive]
type = drive
token = {"access_token":"abc","token_type":"Bearer","expiry":"2020-01-01T00:00:00Z"}
"#;
    assert!(parse::rclone_has_expired_token(expired_conf, 1_700_000_000));

    let valid_conf = r#"[gdrive]
type = drive
token = {"access_token":"abc","token_type":"Bearer","expiry":"2035-01-01T00:00:00Z"}
"#;
    assert!(!parse::rclone_has_expired_token(valid_conf, 1_700_000_000));
}

#[test]
fn instabox_expired_auth_fixture_returns_needs_auth() {
    let expired_unix = br#"{"token":"tok","expires_at":1600000000}"#;
    assert!(parse::instabox_auth_expired(expired_unix, 1_700_000_000));

    let expired_rfc = br#"{"token":"tok","expires_at":"2020-01-01T00:00:00Z"}"#;
    assert!(parse::instabox_auth_expired(expired_rfc, 1_700_000_000));

    let valid = br#"{"token":"tok","expires_at":"2035-01-01T00:00:00Z"}"#;
    assert!(!parse::instabox_auth_expired(valid, 1_700_000_000));
}

#[test]
fn grant_mediation_denies_and_allows_per_sheep() {
    use sheeps_core::config::SheepsConfig;
    use sheeps_core::ids::BotId;
    use sheeps_core::integrations::{Grant, GrantDecision, GrantDenialReason};

    let bot_allowed = BotId::from_ulid(ulid::Ulid::new());
    let bot_denied = BotId::from_ulid(ulid::Ulid::new());
    let mut config = SheepsConfig::default();

    assert!(matches!(
        super::authorize_integration_action(&config, "stripe", Some("ws-1"), bot_allowed),
        GrantDecision::Denied(GrantDenialReason::NoGrant)
    ));

    let grant = Grant {
        active: true,
        workspace: Some("ws-1".to_owned()),
        activated_at: None,
        activated_by: Some("owner".to_owned()),
        bots: vec![bot_allowed],
    };
    config.integrations = config.integrations.with_grant("stripe", Some(grant));

    assert_eq!(
        super::authorize_integration_action(&config, "stripe", Some("ws-1"), bot_allowed),
        GrantDecision::Allowed
    );
    assert!(matches!(
        super::authorize_integration_action(&config, "stripe", Some("ws-1"), bot_denied),
        GrantDecision::Denied(GrantDenialReason::BotNotAllowed)
    ));
    assert!(matches!(
        super::authorize_integration_action(&config, "stripe", Some("ws-2"), bot_allowed),
        GrantDecision::Denied(GrantDenialReason::WorkspaceMismatch)
    ));
}

#[test]
fn concurrent_grant_and_onboarding_lock_preserves_both() {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).expect("mode");
    let config_path = dir.path().join("config.toml");

    let initial = sheeps_core::config::SheepsConfig {
        setup: Some(SetupConfig::new(OnboardingState::Done)),
        workspace: Some(sheeps_core::config::WorkspaceConfig {
            id: "ws-lock".to_owned(),
            name: "lock-test".to_owned(),
        }),
        ..Default::default()
    };
    crate::config_store::write_config(&config_path, &initial).expect("write initial");

    let p1 = config_path.clone();
    let p2 = config_path.clone();

    let t1 = std::thread::spawn(move || {
        super::store::activate(Some(&p1), "stripe").expect("activate stripe");
    });
    let t2 = std::thread::spawn(move || {
        crate::config_store::with_lock(&p2, || {
            let mut cfg = crate::config_store::load(Some(&p2))?;
            cfg.ui.leader = Some("ctrl+a".to_owned());
            crate::config_store::write_config(&p2, &cfg)
        })
        .expect("onboarding write under lock");
    });

    t1.join().expect("t1");
    t2.join().expect("t2");

    let final_cfg = crate::config_store::load(Some(&config_path)).expect("reload");
    assert!(
        final_cfg
            .integrations
            .grant("stripe")
            .is_some_and(|g| g.active)
    );
    assert_eq!(final_cfg.ui.leader.as_deref(), Some("ctrl+a"));
}
