//! Tests of the integrations overlay: keyboard, mouse, confirmation gating,
//! background checks and the 80x24 frame.
//!
//! The probe is injected and answers from canned reports, so no CLI runs. The
//! config file is never read: the screen's config is `None` under test. Grants
//! are written only into a temporary config that onboarding has finished.

#![cfg(unix)]

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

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
use crate::integrations::tests::{sample_install_command, sample_login_command};
use crate::integrations::{Action, Report, State, store};

/// Canned report per integration. It never runs a CLI; install and login come
/// from fixtures that are already pinned.
fn canned(id: &str, _: &IntegrationsConfig) -> Report {
    let (name, state, actions) = match id {
        "instabox" => ("instabox", State::Error, vec![Action::Refresh]),
        "stripe" => (
            "stripe",
            State::Inactive,
            vec![Action::Activate, Action::Refresh],
        ),
        "github" => (
            "github",
            State::NotInstalled,
            vec![Action::Install, Action::Refresh],
        ),
        "rclone" => (
            "rclone",
            State::Active,
            vec![Action::Deactivate, Action::Refresh],
        ),
        "gcloud" => (
            "gcloud",
            State::NeedsAuth,
            vec![Action::Reauthenticate, Action::Refresh],
        ),
        other => panic!("no canned report for {other}"),
    };
    let install = (id == "github").then(sample_install_command);
    let login = (id == "gcloud").then(sample_login_command);
    Report {
        id: match id {
            "instabox" => "instabox",
            "stripe" => "stripe",
            "github" => "github",
            "rclone" => "rclone",
            _ => "gcloud",
        },
        name,
        state,
        summary: format!("{} sample", state.label()),
        details: vec!["docs: https://example.test".to_owned()],
        actions,
        install,
        login,
        docs: "https://example.test",
    }
}

/// The application under test: plain ASCII, canned probe, no config file.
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
    app
}

/// Opens the overlay and waits for every canned check to land.
fn open(app: &mut App) {
    app.execute(CommandId::Integrations);
    app.integrations.settle();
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
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("sheeps-tui-int-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&dir).expect("dir");
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).expect("mode");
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
fn checks_run_in_the_background_and_show_checking_until_they_land() {
    let mut app = app();
    app.execute(CommandId::Integrations);
    let early = frame(&mut app, 80, 24);
    assert!(early.contains("checking..."), "rows wait for their checks");
    app.integrations.settle();
    let done = frame(&mut app, 80, 24);
    assert!(!done.contains("checking..."), "every check landed");
}

#[test]
fn list_fits_80x24_in_plain_ascii_and_names_every_state() {
    let mut app = app();
    open(&mut app);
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
    open(&mut app);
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
    open(&mut app);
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
fn a_confirmation_opens_with_cancel_focused_and_enter_cancels() {
    let mut app = app();
    open(&mut app);
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Enter);
    assert!(app.integrations.pending().is_some());
    assert_eq!(app.overlay_selected, 1, "focus starts on cancel");
    press(&mut app, KeyCode::Enter);
    assert!(
        app.integrations.pending().is_none(),
        "enter on cancel cancels"
    );
    assert!(app.take_external().is_none());
}

#[test]
fn install_is_shown_and_runs_only_after_an_explicit_y_once_the_grace_passes() {
    let mut app = app();
    open(&mut app);
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Enter);
    assert!(
        app.integrations.pending().is_some(),
        "install waits for confirmation"
    );
    assert!(app.take_external().is_none(), "nothing ran yet");
    assert!(
        app.take_drain_input(),
        "queued input is discarded when confirming"
    );

    let text = frame(&mut app, 80, 24);
    assert!(text.contains("confirm: install github"));
    // The command wraps over rows; joining the rows without borders and spaces
    // shows the whole command, with nothing cut.
    let joined: String = text
        .chars()
        .filter(|ch| !matches!(ch, '│' | ' ' | '\n'))
        .collect();
    assert!(
        joined.contains("installgh"),
        "the exact command is shown: {text}"
    );

    // A key already in flight cannot confirm before the grace period ends.
    press(&mut app, KeyCode::Char('y'));
    assert!(app.take_external().is_none(), "too early to confirm");
    assert!(app.integrations.pending().is_some());

    std::thread::sleep(Duration::from_millis(350));
    press(&mut app, KeyCode::Char('y'));
    let command = app
        .take_external()
        .expect("confirmed install is handed over");
    assert!(command.display().ends_with("install gh"));
}

/// The top row of the clickable entry `index` in the last drawn frame.
fn entry_y(app: &App, index: usize) -> Option<u16> {
    app.hits
        .areas()
        .iter()
        .rev()
        .find(|area| area.target == HitTarget::OverlayEntry { index })
        .map(|area| area.rect.y)
}

#[test]
fn the_run_button_is_not_where_a_button_of_the_screen_underneath_was() {
    let mut app = app();
    open(&mut app);
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Enter);
    frame(&mut app, 80, 24);
    let install_y = entry_y(&app, 0).expect("the detail's install row is clickable");
    press(&mut app, KeyCode::Enter);
    frame(&mut app, 80, 24);
    let run_y = entry_y(&app, 0).expect("run is clickable");
    let cancel_y = entry_y(&app, 1).expect("cancel is clickable");
    assert_ne!(
        run_y, install_y,
        "run does not sit on the previous screen's button"
    );
    assert_eq!(cancel_y, run_y + 1, "run sits above cancel");
}

#[test]
fn activation_records_a_grant_only_after_confirmation_and_never_reprobes() {
    let dir = scratch_dir();
    let path = onboarded_config(&dir);
    let mut app = app();
    app.integrations.config_file = Some(path.clone());
    open(&mut app);
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Enter);
    let loaded = store::load(Some(&path)).expect("loads");
    assert!(
        loaded.integrations.grant("stripe").is_none(),
        "no grant before confirmation"
    );

    std::thread::sleep(Duration::from_millis(350));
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
    let stripe = app.integrations.report(1).expect("stripe row");
    assert_eq!(
        stripe.state,
        State::Active,
        "the row changed without a probe"
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn refresh_checks_only_the_selected_integration() {
    let mut app = app();
    open(&mut app);
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.integrations.view(), View::Detail(0));
    // instabox offers refresh (row 0) and then back (row 1).
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.integrations.message(), Some("checking..."));
    assert!(
        app.integrations.report(0).is_none(),
        "instabox is checking again"
    );
    assert!(
        app.integrations.report(1).is_some(),
        "stripe was not touched"
    );
    app.integrations.settle();
    // A drawn frame resynchronizes the overlay's entry count, as the event loop does.
    frame(&mut app, 80, 24);
    assert_eq!(app.integrations.view(), View::Detail(0));
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.integrations.view(), View::List);
    assert_eq!(app.overlay_selected, 0);
}

#[test]
fn detail_frame_fits_80x24_and_keeps_the_back_row() {
    let mut app = app();
    open(&mut app);
    for _ in 0..4 {
        press(&mut app, KeyCode::Down);
    }
    press(&mut app, KeyCode::Enter);
    let text = frame(&mut app, 80, 24);
    assert!(
        text.contains("google cloud"),
        "detail of gcloud is drawn:\n{text}"
    );
    assert!(text.contains("reauthenticate"));
    assert!(text.contains("back to list"));
    assert!(text.contains("esc back"));
}

#[test]
fn a_finished_login_checks_only_its_own_integration_again() {
    let mut app = app();
    open(&mut app);
    for _ in 0..4 {
        press(&mut app, KeyCode::Down);
    }
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Enter);
    std::thread::sleep(Duration::from_millis(350));
    press(&mut app, KeyCode::Char('y'));
    let command = app.take_external().expect("login is handed over");
    assert!(command.display().ends_with("auth login"));
    app.finish_external(Ok(Some(0)));
    assert!(
        app.integrations.report(4).is_none(),
        "gcloud is checking again"
    );
    assert!(
        app.integrations.report(0).is_some(),
        "instabox was not touched"
    );
    assert!(
        app.integrations
            .message()
            .is_some_and(|message| message.contains("exit 0"))
    );
    app.integrations.settle();
}

#[test]
fn closing_the_overlay_drops_its_reports_so_their_handles_are_released() {
    let mut app = app();
    open(&mut app);
    assert!(
        app.integrations.report(0).is_some(),
        "reports are held while open"
    );
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.overlay, Overlay::None);
    assert!(
        app.integrations.slots().is_empty(),
        "no slot keeps a handle"
    );
    assert!(app.integrations.report(0).is_none());
}

#[test]
fn results_that_arrive_after_close_are_dropped_not_applied() {
    let mut app = app();
    app.execute(CommandId::Integrations);
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.overlay, Overlay::None);
    // Let the canned checks finish; their results are still in the channel.
    std::thread::sleep(Duration::from_millis(100));
    assert!(
        !app.integrations.poll(),
        "nothing is applied to a closed overlay"
    );
    assert!(app.integrations.slots().is_empty());

    // Reopening starts fresh checks, and only those results are applied.
    open(&mut app);
    assert!(app.integrations.report(0).is_some());
}

#[test]
fn finished_command_with_an_error_reports_it() {
    let mut app = app();
    open(&mut app);
    app.finish_external(Err("could not start".to_owned()));
    assert!(
        app.integrations
            .message()
            .is_some_and(|message| message.contains("did not start"))
    );
}
