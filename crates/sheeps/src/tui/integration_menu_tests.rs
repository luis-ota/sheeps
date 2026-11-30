//! Menu and overlay routing for the two overlays that share the top menu: the
//! canvas (leader `c`) and integrations (leader `i`). Also the confirmation
//! focus after a refused run, the footer of a confirmation and the `r` key on a
//! row that is still checking.

#![cfg(unix)]

use std::time::Instant;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{Terminal, backend::TestBackend};
use sheeps_core::integrations::IntegrationsConfig;

use super::app::{App, TuiOptions};
use super::commands::{self, CommandId};
use super::input::{Gesture, HitTarget, InputEvent};
use super::leader::Leader;
use super::runtime::MockRuntime;
use super::state::Overlay;
use super::theme::ColorLevel;
use super::ui;
use crate::integrations::tests::sample_install_command;
use crate::integrations::{Action, Report, State};

fn canned(id: &str, _: &IntegrationsConfig) -> Report {
    let install = (id == "github").then(sample_install_command);
    let (name, state, actions) = match id {
        "github" => (
            "github",
            State::NotInstalled,
            vec![Action::Install, Action::Refresh],
        ),
        _ => (
            "stripe",
            State::Inactive,
            vec![Action::Activate, Action::Refresh],
        ),
    };
    Report {
        id: if id == "github" { "github" } else { "stripe" },
        name,
        state,
        summary: "sample".to_owned(),
        details: Vec::new(),
        actions,
        install,
        login: None,
        docs: "https://example.test",
    }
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
    app
}

fn press(app: &mut App, code: KeyCode) {
    app.handle_event(
        InputEvent::Key(KeyEvent::new(code, KeyModifiers::NONE)),
        Instant::now(),
    );
}

fn frame(app: &mut App, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("terminal");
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

fn index_of(id: CommandId) -> usize {
    commands::APP_MENU_COMMANDS
        .iter()
        .position(|entry| *entry == id)
        .expect("the top menu lists the command")
}

#[test]
fn the_top_menu_lists_integrations_and_canvas_with_the_real_count() {
    assert_eq!(commands::APP_MENU_COMMANDS.len(), 8);
    assert_eq!(commands::COMMANDS.len(), 36);
    assert!(commands::APP_MENU_COMMANDS.contains(&CommandId::Integrations));
    assert!(commands::APP_MENU_COMMANDS.contains(&CommandId::Canvas));
}

#[test]
fn leader_c_and_leader_i_resolve_to_their_own_overlays() {
    let key = |ch| KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE);
    assert_eq!(
        commands::resolve_prefixed(key('c')),
        Some(Some(CommandId::Canvas))
    );
    assert_eq!(
        commands::resolve_prefixed(key('i')),
        Some(Some(CommandId::Integrations))
    );
}

#[test]
fn f10_keyboard_reaches_integrations_and_canvas_one_after_the_other() {
    let mut app = app();
    press(&mut app, KeyCode::F(10));
    assert_eq!(app.overlay, Overlay::AppMenu);
    for _ in 0..index_of(CommandId::Integrations) {
        press(&mut app, KeyCode::Down);
    }
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.overlay, Overlay::Integrations);

    press(&mut app, KeyCode::Esc);
    assert_eq!(app.overlay, Overlay::None);
    press(&mut app, KeyCode::F(10));
    for _ in 0..index_of(CommandId::Canvas) {
        press(&mut app, KeyCode::Down);
    }
    press(&mut app, KeyCode::Enter);
    assert_eq!(
        app.overlay,
        Overlay::Canvas,
        "the canvas opens from the same menu"
    );
}

#[test]
fn f10_mouse_reaches_integrations_and_canvas() {
    let mut app = app();
    press(&mut app, KeyCode::F(10));
    frame(&mut app, 80, 24);
    app.handle_gesture(Gesture::Click(HitTarget::OverlayEntry {
        index: index_of(CommandId::Integrations),
    }));
    assert_eq!(app.overlay, Overlay::Integrations);

    app.close_overlay();
    press(&mut app, KeyCode::F(10));
    frame(&mut app, 80, 24);
    app.handle_gesture(Gesture::Click(HitTarget::OverlayEntry {
        index: index_of(CommandId::Canvas),
    }));
    assert_eq!(app.overlay, Overlay::Canvas);
}

#[test]
fn clicks_on_the_canvas_never_reach_the_integrations_state() {
    let mut app = app();
    app.execute(CommandId::Canvas);
    assert_eq!(app.overlay, Overlay::Canvas);
    frame(&mut app, 80, 24);
    app.handle_gesture(Gesture::Click(HitTarget::OverlayEntry { index: 0 }));
    assert!(
        app.integrations.pending().is_none(),
        "no confirmation was opened"
    );
    assert_eq!(
        app.overlay,
        Overlay::Canvas,
        "the canvas still owns the overlay"
    );
}

#[test]
fn a_run_refused_inside_the_grace_period_puts_focus_back_on_cancel() {
    let mut app = app();
    app.execute(CommandId::Integrations);
    app.integrations.settle();
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Enter);
    assert!(app.integrations.pending().is_some());

    press(&mut app, KeyCode::Char('y'));
    assert!(
        app.integrations.pending().is_some(),
        "still pending after the refusal"
    );
    assert_eq!(app.overlay_selected, 1, "focus is back on cancel");
    assert!(app.take_external().is_none());

    let text = frame(&mut app, 80, 24);
    assert!(
        !text.contains("enter run"),
        "the footer does not promise enter runs while cancel is focused"
    );
    assert!(text.contains("y run"), "the footer names the explicit key");
}

#[test]
fn r_is_ignored_on_a_row_that_is_still_checking() {
    let mut app = app();
    app.execute(CommandId::Integrations);
    // Not settled: every row is still checking.
    press(&mut app, KeyCode::Enter);
    assert!(app.integrations.report(0).is_none(), "row 0 is checking");
    press(&mut app, KeyCode::Char('r'));
    assert_eq!(app.integrations.message(), Some("already checking"));
    app.integrations.settle();
    assert!(
        app.integrations.report(0).is_some(),
        "the single check still lands"
    );
}
