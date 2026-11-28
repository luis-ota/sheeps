//! Integration tests with fixture executables.
//!
//! Fixtures are small shell scripts that print canned answers. No test runs a
//! real vendor CLI or touches the network. Fixtures live under `$HOME`, whose
//! ancestry the executable pinning requires to be private, like the account
//! pin tests.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sheeps_core::config::{FlockConfig, SetupConfig, SheepsConfig};
use sheeps_core::integrations::IntegrationsConfig;
use sheeps_core::onboarding::OnboardingState;

use super::install::{Manager, recipe};
use super::parse;
use super::process::{self, Found, ProbeFailure, find_in};
use super::store;
use super::tools::{Gcloud, Github, Instabox, Rclone, Stripe};
use super::{Action, Integration, Report, State, registry, report_for};

fn scratch(name: &str) -> PathBuf {
    let base = std::env::var_os("HOME")
        .map(PathBuf::from)
        .expect("HOME is set for fixtures");
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = base.join(format!("sheeps-int-{name}-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    dir
}

/// Writes a fixture executable named `name` and resolves it like PATH would.
fn fixture(dir: &Path, name: &str, body: &str, mode: u32) -> Found {
    let path = dir.join(name);
    fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
    find_in(vec![dir.to_path_buf()], name)
}

fn report(integration: &dyn Integration, found: Found, active: bool) -> Report {
    report_for(integration, found, active, None)
}

fn trusted_path(found: Found) -> PathBuf {
    match found {
        Found::Trusted(_, path) => path,
        _ => panic!("fixture must be trusted"),
    }
}

#[test]
fn registry_ids_are_unique_lowercase_and_known() {
    let integrations = registry();
    let mut ids: Vec<&str> = integrations.iter().map(|item| item.id()).collect();
    assert_eq!(ids, ["instabox", "stripe", "github", "rclone", "gcloud"]);
    for item in &integrations {
        assert!(item.name().chars().all(|ch| !ch.is_uppercase()));
        assert!(sheeps_core::integrations::INTEGRATION_IDS.contains(&item.id()));
    }
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), 5);
}

#[test]
fn missing_cli_offers_the_official_install_and_runs_nothing() {
    let github = report(&Github, Found::Missing, false);
    assert_eq!(github.state, State::NotInstalled);
    assert_eq!(github.actions, [Action::Install, Action::Refresh]);
    assert!(github.login.is_none());
    assert!(github.install.is_none(), "no manager means a manual step");

    let manual = report_for(&Stripe, Found::Missing, false, Some(Manager::Pacman));
    assert!(manual.install.is_none(), "stripe has no pacman recipe");
    assert!(
        manual
            .details
            .iter()
            .any(|line| line.contains("official guide")),
        "manual steps say so"
    );

    let brew = report_for(&Github, Found::Missing, false, Some(Manager::Brew));
    let command = brew.install.expect("brew recipe for gh exists");
    assert_eq!(command.display(), "brew install gh");
}

#[test]
fn symlinked_and_unsafe_executables_are_refused_and_never_run() {
    let dir = scratch("unsafe");
    let found = fixture(&dir, "gh", "echo ran > ran.txt", 0o777);
    assert!(
        matches!(found, Found::Refused(_)),
        "group/other writable is refused"
    );
    assert!(!dir.join("ran.txt").exists());

    let real = dir.join("real-gh");
    fs::write(&real, "#!/bin/sh\necho ran\n").unwrap();
    fs::set_permissions(&real, fs::Permissions::from_mode(0o755)).unwrap();
    let link_dir = scratch("link");
    std::os::unix::fs::symlink(&real, link_dir.join("gh")).unwrap();
    let found = find_in(vec![link_dir.clone()], "gh");
    assert!(matches!(found, Found::Refused(_)), "a symlink is refused");

    let refused = report(
        &Github,
        Found::Refused("owner or permissions refused"),
        false,
    );
    assert_eq!(refused.state, State::Error);
    assert!(refused.summary.contains("refused"));
}

#[test]
fn relative_path_entries_are_ignored() {
    let found = find_in(vec![PathBuf::from("relative/bin")], "gh");
    assert!(matches!(found, Found::Missing));
}

#[test]
fn signed_in_but_not_granted_is_inactive_with_activate() {
    let dir = scratch("gh-ok");
    let found = fixture(
        &dir,
        "gh",
        "case \"$1\" in --version) echo 'gh version 2.90.0 (test)' ;; auth) exit 0 ;; esac",
        0o755,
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
    let dir = scratch("gh-active");
    let found = fixture(&dir, "gh", "case \"$1\" in auth) exit 0 ;; esac", 0o755);
    let github = report(&Github, found, true);
    assert_eq!(github.state, State::Active);
    assert_eq!(github.actions, [Action::Deactivate, Action::Refresh]);
}

#[test]
fn not_signed_in_needs_auth_and_the_login_is_the_official_one() {
    let dir = scratch("gh-out");
    let found = fixture(&dir, "gh", "case \"$1\" in auth) exit 1 ;; esac", 0o755);
    let path = trusted_path(found);
    let found = find_in(vec![dir.clone()], "gh");
    let github = report(&Github, found, false);
    assert_eq!(github.state, State::NeedsAuth);
    assert_eq!(github.actions, [Action::Reauthenticate, Action::Refresh]);
    let login = github.login.expect("login is offered");
    assert_eq!(login.args, ["auth", "login"]);
    assert_eq!(login.program, path.display().to_string());
}

#[test]
fn an_active_grant_with_expired_login_keeps_deactivate() {
    let dir = scratch("instabox-expired");
    let found = fixture(
        &dir,
        "instabox",
        "case \"$1\" in ls) echo 'expired' >&2; exit 3 ;; esac",
        0o755,
    );
    let box_report = report(&Instabox, found, true);
    assert_eq!(box_report.state, State::NeedsAuth);
    assert_eq!(
        box_report.actions,
        [Action::Reauthenticate, Action::Deactivate, Action::Refresh]
    );
}

#[test]
fn instabox_counts_boxes_and_never_shows_them() {
    let dir = scratch("instabox-ok");
    let listing = r#"[{"name":"dev","status":"running","metadata":{"session":"x"}},{"name":"ci-1","status":"paused","extra":{"token":"nope"}}]"#;
    let found = fixture(
        &dir,
        "instabox",
        &format!("case \"$1\" in ls) echo '{listing}' ;; esac"),
        0o755,
    );
    let box_report = report(&Instabox, found, false);
    assert_eq!(box_report.state, State::Inactive);
    assert!(box_report.summary.contains("2 boxes"));
    let whole = format!("{} {:?}", box_report.summary, box_report.details);
    assert!(
        !whole.contains("nope"),
        "extra fields never reach the screen"
    );
}

#[test]
fn malformed_listing_is_an_error_not_a_success() {
    let dir = scratch("instabox-bad");
    let found = fixture(
        &dir,
        "instabox",
        "case \"$1\" in ls) echo 'not json at all' ;; esac",
        0o755,
    );
    let box_report = report(&Instabox, found, false);
    assert_eq!(box_report.state, State::Error);
    assert!(box_report.summary.contains("not json"));
}

#[test]
fn gh_output_with_a_token_never_reaches_the_report() {
    let dir = scratch("gh-secret");
    let found = fixture(
        &dir,
        "gh",
        "case \"$1\" in auth) echo 'Token: gho_SECRETFIXTURE'; exit 1 ;; esac",
        0o755,
    );
    let github = report(&Github, found, false);
    let whole = format!("{} {:?} {:?}", github.summary, github.details, github.login);
    assert!(!whole.contains("gho_SECRETFIXTURE"));
    assert_eq!(github.state, State::NeedsAuth);
}

#[test]
fn stripe_reads_whoami_and_fails_closed_on_old_clis() {
    let dir = scratch("stripe");
    let signed = fixture(
        &dir,
        "stripe",
        "case \"$1\" in whoami) echo '{\"authenticated\": true, \"profile_name\": \"default\"}' ;; esac",
        0o755,
    );
    assert_eq!(report(&Stripe, signed, false).state, State::Inactive);

    let dir = scratch("stripe-out");
    let out = fixture(
        &dir,
        "stripe",
        "case \"$1\" in whoami) echo '{\"authenticated\": false}'; exit 1 ;; esac",
        0o755,
    );
    assert_eq!(report(&Stripe, out, false).state, State::NeedsAuth);

    let dir = scratch("stripe-old");
    let old = fixture(
        &dir,
        "stripe",
        "echo 'unknown command whoami'; exit 1",
        0o755,
    );
    let old_report = report(&Stripe, old, false);
    assert_eq!(old_report.state, State::Error);
    assert!(old_report.summary.contains("update the stripe cli"));
}

#[test]
fn gcloud_counts_active_accounts_without_printing_them() {
    let dir = scratch("gcloud");
    let signed = fixture(
        &dir,
        "gcloud",
        "case \"$1\" in auth) echo '[{\"account\":\"person@example.test\",\"status\":\"ACTIVE\"}]' ;; esac",
        0o755,
    );
    let signed_report = report(&Gcloud, signed, false);
    assert_eq!(signed_report.state, State::Inactive);
    assert!(!format!("{signed_report:?}").contains("person@example.test"));

    let dir = scratch("gcloud-none");
    let none = fixture(
        &dir,
        "gcloud",
        "case \"$1\" in auth) echo '[]' ;; esac",
        0o755,
    );
    assert_eq!(report(&Gcloud, none, false).state, State::NeedsAuth);

    let dir = scratch("gcloud-bad");
    let bad = fixture(
        &dir,
        "gcloud",
        "case \"$1\" in auth) echo '{}' ;; esac",
        0o755,
    );
    assert_eq!(report(&Gcloud, bad, false).state, State::Error);
}

#[test]
fn rclone_treats_a_configured_remote_as_signed_in_and_rejects_bad_names() {
    let dir = scratch("rclone");
    let configured = fixture(
        &dir,
        "rclone",
        "case \"$1\" in listremotes) printf 'gdrive:\\nbad name:\\n' ;; esac",
        0o755,
    );
    let configured_report = report(&Rclone, configured, false);
    assert_eq!(configured_report.state, State::Inactive);
    assert!(configured_report.summary.contains("1 remote configured"));

    let dir = scratch("rclone-none");
    let none = fixture(
        &dir,
        "rclone",
        "case \"$1\" in listremotes) echo '' ;; esac",
        0o755,
    );
    let none_report = report(&Rclone, none, false);
    assert_eq!(none_report.state, State::NeedsAuth);
    assert_eq!(none_report.login.expect("login offered").args, ["config"]);
}

#[test]
fn install_recipes_are_fixed_argv_without_shell() {
    assert_eq!(
        recipe("rclone", Manager::Pacman),
        Some(&["sudo", "pacman", "-S", "--needed", "rclone"][..])
    );
    assert!(
        recipe("instabox", Manager::Brew).is_none(),
        "instabox is manual"
    );
    assert!(
        recipe("gcloud", Manager::Pacman).is_none(),
        "gcloud is manual on arch"
    );
    for id in ["github", "rclone", "stripe", "gcloud"] {
        for manager in [
            Manager::Pacman,
            Manager::AptGet,
            Manager::Dnf,
            Manager::Brew,
        ] {
            if let Some(argv) = recipe(id, manager) {
                assert!(argv.iter().all(|arg| !arg.contains("sh -c") && *arg != "|"));
            }
        }
    }
}

#[test]
fn probe_caps_output_and_enforces_the_deadline() {
    let dir = scratch("probe-limits");
    let found = fixture(&dir, "big", "head -c 3000 /dev/zero | tr '\\0' a", 0o755);
    let Found::Trusted(pinned, _) = found else {
        panic!("fixture must be trusted");
    };
    let too_large = process::probe(&pinned, &[], 1024, Duration::from_secs(3));
    assert_eq!(too_large, Err(ProbeFailure::TooLarge));

    let found = fixture(&dir, "slow", "exec sleep 5", 0o755);
    let Found::Trusted(slow, _) = found else {
        panic!("fixture must be trusted");
    };
    let timed_out = process::probe(&slow, &[], 1024, Duration::from_millis(200));
    assert_eq!(timed_out, Err(ProbeFailure::Timeout));

    let found = fixture(&dir, "exit", "echo ok; exit 7", 0o755);
    let Found::Trusted(exit, _) = found else {
        panic!("fixture must be trusted");
    };
    let output = process::probe(&exit, &[], 1024, Duration::from_secs(3)).expect("answers");
    assert_eq!(output.code, Some(7));
    assert_eq!(output.stdout, b"ok\n");
}

#[test]
fn listing_parsers_reject_unknown_shapes_and_count_real_entries() {
    assert_eq!(parse::instabox_count(b"[]"), Ok(0));
    assert_eq!(
        parse::instabox_count(br#"{"machines":[{"name":"a"},{"name":""},{"status":"x"}]}"#),
        Ok(1)
    );
    assert!(parse::instabox_count(b"{}").is_err());
    assert!(parse::instabox_count(b"not json").is_err());

    let many: String = (0..1000)
        .map(|index| format!("{{\"name\":\"b{index}\"}},"))
        .collect();
    let huge = format!("[{}{{\"name\":\"last\"}}]", many);
    assert_eq!(parse::instabox_count(huge.as_bytes()), Ok(1001));

    assert_eq!(
        parse::gcloud_active(br#"[{"status":"ACTIVE"},{"status":"NONE"}]"#),
        Ok(1)
    );
    assert!(parse::gcloud_active(b"[").is_err());
    assert_eq!(
        parse::stripe_authenticated(br#"{"authenticated":true}"#),
        Ok(true)
    );
    assert!(parse::stripe_authenticated(br#"{"x":1}"#).is_err());
    assert_eq!(parse::rclone_remotes(b"a:\nb.c-d_e:\nbad name:\n"), Ok(2));
    assert!(parse::rclone_remotes(&[0xff, 0xfe]).is_err());
}

fn owner_config(dir: &Path, with_onboarding: bool) -> PathBuf {
    let path = crate::onboarding::write::config_path(dir);
    let config = SheepsConfig {
        flock: Some(FlockConfig {
            id: "01ARZ3NDEKTSV4RRFFQ69G5FAV".to_owned(),
        }),
        setup: with_onboarding.then(|| SetupConfig::new(OnboardingState::Done)),
        ..SheepsConfig::default()
    };
    crate::onboarding::write::write_new_config(&path, &config).unwrap();
    path
}

#[test]
fn grants_are_refused_before_onboarding_and_written_privately_after_it() {
    let dir = scratch("store-onboarding");
    let path = owner_config(&dir, false);
    let refused = store::save(Some(&path), IntegrationsConfig::default());
    assert!(refused.is_err(), "no grants before onboarding finished");

    let dir = scratch("store-done");
    let path = owner_config(&dir, true);
    store::activate(Some(&path), "gcloud").expect("activation writes a grant");
    let loaded = store::load(Some(&path)).expect("loads");
    let grant = loaded.integrations.grant("gcloud").expect("grant saved");
    assert!(grant.active);
    assert!(loaded.flock.is_some(), "other fields survive the write");
    let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    let text = fs::read_to_string(&path).unwrap();
    assert!(
        !text.to_lowercase().contains("token"),
        "no credential fields"
    );

    store::deactivate(Some(&path), "gcloud").expect("deactivates");
    assert!(
        store::load(Some(&path))
            .unwrap()
            .integrations
            .grant("gcloud")
            .is_none()
    );
}

#[test]
fn missing_config_location_means_defaults_and_no_writes() {
    let loaded = store::load(None).expect("defaults");
    assert!(loaded.integrations.is_default());
    assert!(store::save(None, IntegrationsConfig::default()).is_err());
}

#[test]
fn a_missing_config_is_never_created_by_a_grant() {
    let dir = scratch("store-missing");
    let path = crate::onboarding::write::config_path(&dir);
    assert!(store::activate(Some(&path), "instabox").is_err());
    assert!(!path.exists());
}
