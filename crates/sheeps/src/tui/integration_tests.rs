//! Tests of the integrations overlay: keyboard, mouse, confirmation gating and
//! the 80x24 frame. Probes are canned reports and no CLI runs. Grants are
//! written only into a temporary config that onboarding has finished.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{Terminal, backend::TestBackend};
use sheeps_core::config::{FlockConfig, SetupConfig, SheepsConfig};
use sheeps_core::integrations::IntegrationsConfig;
use sheeps_core::onboarding::OnboardingState;

use super::app::{App, TuiOptions};
use super::commands::CommandId;
use super::input::{Gesture, HitTarget, InputEvent};
use super::integration_screen::View;
use super::leader::Leader;
use super::runtime::MockRuntime;
use super::state::Overlay;
use super::theme::ColorLevel;
use super::ui;
use crate::integrations::{Action, ExternalCommand, Report, State, store};

fn command(argv: &[&str]) -> ExternalCommand {
    ExternalCommand::from_argv(argv).expect("argv is not empty")
}

fn report(id: &'static str, state: State, actions: Vec<Action>) -> Report {
    Report {
        id,
        name: id,
        state,
        summary: format!("{} sample", state.label()),
        details: vec!["docs: https://example.test".to_owned()],
        actions,
        install: None,
        login: None,
        docs: "https://example.test",
    }
}

/// Canned probe covering the five states. It never runs a CLI.
fn canned(_: &IntegrationsConfig) -> Vec<Report> {
    let mut github = report(
        "github",
        State::NotInstalled,
        vec![Action::Install, Action::Refresh],
    );
    github.install = Some(command(&["sudo", "pacman", "-S", "--needed", "github-cli"]));
    let mut gcloud = report(
        "gcloud",
        State::NeedsAuth,
        vec![Action::Reauthenticate, Action::Refresh],
    );
    gcloud.login = Some(command(&["/usr/bin/gcloud", "auth", "login"]));
    vec![
        report("instabox", State::Error, vec![Action::Refresh]),
        report(
            "stripe",
            State::Inactive,
            vec![Action::Activate, Action::Refresh],
        ),
        github,
        report(
            "rclone",
            State::Active,
            vec![Action::Deactivate, Action::Refresh],
        ),
        gcloud,
    ]
}

fn app() -> App {
    let mut app = App::new(
        Box::new(MockRuntime::new()),
        TuiOptions {
            plain: true,
            unicode: false,
            animation: false,
            hour: Some(9),
            color_level: ColorLevel::NoColor,
        },
    );
    app.leader = Leader::default();
    app.integrations.set_probe(canned);
    app.integrations.config_file = None;
    app
}

fn press(app: &mut App, code: KeyCode) {
    app.handle_event(
        InputEvent::Key(KeyEvent::new(code, KeyModifiers::NONE)),
        Instant::now(),
    );
}

/// Draws one frame and returns its text, one line per row.
fn frame(app: &mut App, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("test terminal");
    terminal
        .draw(|frame| {
            let _ = ui::draw(app, frame);
        })
        .expect("draw");
    let buffer = terminal.backend().buffer();
    let mut text = String::new();
    for y in 0..height {
        for x in 0..width {
            text.push_str(buffer.cell((x, y)).map_or(" ", |cell| cell.symbol()));
        }
        text.push('\n');
    }
    text
}

fn scratch_dir() -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("sheeps-tui-int-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    }
    dir
}

/// A config written by a finished onboarding, so grants are allowed.
fn onboarded_config(dir: &Path) -> PathBuf {
    let path = crate::onboarding::write::config_path(dir);
    let config = SheepsConfig {
        flock: Some(FlockConfig {
            id: "01ARZ3NDEKTSV4RRFFQ69G5FAV".to_owned(),
        }),
        setup: Some(SetupConfig::new(OnboardingState::Done)),
        ..SheepsConfig::default()
    };
    crate::onboarding::write::write_new_config(&path, &config).expect("config written");
    path
}

#[test]
fn list_fits_80x24_in_plain_ascii_and_names_every_state() {
    let mut app = app();
    app.execute(CommandId::Integrations);
    let text = frame(&mut app, 80, 24);
    println!("integrations 80x24 frame:\n{text}");
    for badge in ["not installed", "needs auth", "inactive", "active", "error"] {
        assert!(text.contains(badge), "list shows {badge}");
    }
    assert!(text.contains("integrations"), "the overlay has its title");
    // Borders keep their box characters in plain mode, as on every overlay; the
    // text the owner reads (the hint line) must be ascii.
    let hint = "^/v move - enter open - r refresh - esc close";
    assert!(text.contains(hint), "plain hint is drawn in ascii");
    assert!(hint.is_ascii());
    assert!(text.lines().all(|line| line.chars().count() <= 80));
}

#[test]
fn keyboard_opens_details_and_esc_returns_keeping_the_selection() {
    let mut app = app();
    app.execute(CommandId::Integrations);
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.integrations.view(), View::Detail(1));
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.integrations.view(), View::List);
    assert_eq!(app.overlay_selected, 1);
    assert_eq!(app.overlay, Overlay::Integrations);
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.overlay, Overlay::None);
}

#[test]
fn mouse_click_opens_and_double_click_never_repeats_a_row() {
    let mut app = app();
    app.execute(CommandId::Integrations);
    frame(&mut app, 80, 24);
    app.handle_gesture(Gesture::Click(HitTarget::OverlayEntry { index: 2 }));
    assert_eq!(app.integrations.view(), View::Detail(2));
    frame(&mut app, 80, 24);
    app.handle_gesture(Gesture::DoubleClick(HitTarget::OverlayEntry { index: 0 }));
    assert!(app.integrations.pending().is_none());
    assert!(app.take_external().is_none());
    assert_eq!(app.integrations.view(), View::Detail(2));
}

#[test]
fn install_is_shown_and_runs_only_after_confirmation() {
    let mut app = app();
    app.execute(CommandId::Integrations);
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Enter);
    assert!(
        app.integrations.pending().is_some(),
        "install waits for confirmation"
    );
    assert!(app.take_external().is_none(), "nothing ran yet");

    let text = frame(&mut app, 80, 24);
    assert!(text.contains("confirm: install github"));
    assert!(
        text.contains("sudo pacman -S --needed github-cli"),
        "exact command is shown"
    );

    press(&mut app, KeyCode::Char('n'));
    assert!(app.integrations.pending().is_none());
    assert!(app.take_external().is_none(), "cancel runs nothing");

    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Char('y'));
    let command = app
        .take_external()
        .expect("confirmed install is handed over");
    assert_eq!(command.display(), "sudo pacman -S --needed github-cli");
}

#[test]
fn activation_records_a_grant_only_after_confirmation() {
    let dir = scratch_dir();
    let path = onboarded_config(&dir);
    let mut app = app();
    app.integrations.config_file = Some(path.clone());
    app.execute(CommandId::Integrations);
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Enter);
    let loaded = store::load(Some(&path)).expect("loads");
    assert!(
        loaded.integrations.grant("stripe").is_none(),
        "no grant before confirmation"
    );

    press(&mut app, KeyCode::Char('y'));
    let loaded = store::load(Some(&path)).expect("loads");
    assert!(
        loaded
            .integrations
            .grant("stripe")
            .is_some_and(|grant| grant.active)
    );
    assert!(app.take_external().is_none(), "activation runs no command");
    assert!(
        app.integrations
            .message()
            .is_some_and(|message| message.contains("stripe activated"))
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn refresh_and_back_work_from_the_detail() {
    let mut app = app();
    app.execute(CommandId::Integrations);
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.integrations.view(), View::Detail(0));
    // instabox offers refresh (row 0) and then back (row 1).
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.integrations.message(), Some("refreshed"));
    assert_eq!(app.integrations.view(), View::Detail(0));
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.integrations.view(), View::List);
    assert_eq!(app.overlay_selected, 0);
}

#[test]
fn detail_frame_fits_80x24_and_keeps_the_back_row() {
    let mut app = app();
    app.execute(CommandId::Integrations);
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Enter);
    let text = frame(&mut app, 80, 24);
    assert!(text.contains("gcloud"));
    assert!(text.contains("reauthenticate"));
    assert!(text.contains("back to list"));
    assert!(text.contains("esc back"));
}

#[test]
fn finished_command_reports_its_exit_code() {
    let mut app = app();
    app.execute(CommandId::Integrations);
    app.finish_external(Ok(Some(0)));
    assert!(
        app.integrations
            .message()
            .is_some_and(|message| message.contains("exit 0"))
    );
    app.finish_external(Err("could not start".to_owned()));
    assert!(
        app.integrations
            .message()
            .is_some_and(|message| message.contains("did not start"))
    );
}
