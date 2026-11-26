//! Rendering and interaction tests for the onboarding screen.

use super::super::model::{Stage, test_screen};
use super::*;
use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use std::time::Instant;

fn render(screen: &Screen) -> (String, Vec<HitArea>) {
    let backend = TestBackend::new(80, 24);
    let mut terminal = Terminal::new(backend).expect("test terminal");
    let mut hits = Vec::new();
    terminal
        .draw(|frame| {
            let area = frame.area();
            hits = draw(screen, area, frame.buffer_mut());
        })
        .expect("draw");
    let buffer = terminal.backend().buffer();
    let mut text = String::new();
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            text.push_str(buffer[(x, y)].symbol());
        }
        text.push('\n');
    }
    (text, hits)
}

const STAGES: [Stage; 17] = [
    Stage::Arriving,
    Stage::Welcome,
    Stage::CliSelect,
    Stage::Blocked,
    Stage::WaitingInput,
    Stage::Brain,
    Stage::Activating,
    Stage::TeamChat,
    Stage::Proposal,
    Stage::Adjusting,
    Stage::BotsTalk,
    Stage::SheepBrain,
    Stage::SheepModel,
    Stage::SheepChannel,
    Stage::Confirming,
    Stage::Done,
    Stage::Failed,
];

#[test]
fn every_state_renders_at_80x24_with_lowercase_copy() {
    for stage in STAGES {
        let screen = test_screen(stage);
        let (text, _) = render(&screen);
        for line in text.lines() {
            if line.contains('/') || line.contains('~') {
                continue;
            }
            assert!(
                !line.chars().any(char::is_uppercase),
                "{stage:?} rendered uppercase: {line:?}"
            );
        }
    }
}

#[test]
fn literal_copy_is_on_screen() {
    let (welcome, _) = render(&test_screen(Stage::Welcome));
    assert!(welcome.contains("let's configure sheeps"));

    let (cli, _) = render(&test_screen(Stage::CliSelect));
    assert!(cli.contains("which cli do you use most? it will be my brain"));
    assert!(cli.contains("opencode"));

    let (brain, _) = render(&test_screen(Stage::Brain));
    assert!(brain.contains("simple"));
    assert!(brain.contains("fallback"));
    assert!(brain.contains("provider/model"));

    let (activation, _) = render(&test_screen(Stage::Activating));
    assert!(activation.contains("bento is awake"));

    let (proposal, _) = render(&test_screen(Stage::Proposal));
    assert!(proposal.contains("suggestion"));
    assert!(proposal.contains("[a] create"));

    let (confirm, _) = render(&test_screen(Stage::Confirming));
    assert!(confirm.contains("create 3 sheep"));
    assert!(confirm.contains("bots talk: no"));

    let (done, _) = render(&test_screen(Stage::Done));
    assert!(done.contains("done."));
}

#[test]
fn every_screen_publishes_hit_areas() {
    for stage in STAGES {
        let (_, hits) = render(&test_screen(stage));
        match stage {
            Stage::Activating => {}
            _ => assert!(!hits.is_empty(), "{stage:?} has no click target"),
        }
    }
}

#[test]
fn clicking_a_cli_selects_and_double_click_confirms() {
    let mut screen = test_screen(Stage::CliSelect);
    let (_, hits) = render(&screen);
    screen.publish_frame(Rect::new(0, 0, 80, 24), hits.clone());
    let row = hits
        .iter()
        .find(|hit| matches!(hit.action, Action::CliRow(_)))
        .expect("cli row");
    let column = row.rect.x + 1;
    let line = row.rect.y;
    let down = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column,
        row: line,
        modifiers: KeyModifiers::NONE,
    };
    let now = Instant::now();
    screen.handle_mouse(down, now);
    assert_eq!(screen.cli_selected, 0);
    screen.handle_mouse(down, now + std::time::Duration::from_millis(100));
    assert_eq!(screen.stage, Stage::Brain);
}

#[test]
fn clicking_the_proposal_button_opens_the_bots_question() {
    let mut screen = test_screen(Stage::Proposal);
    screen.ctx.draft.bots_asked = false;
    let (_, hits) = render(&screen);
    screen.publish_frame(Rect::new(0, 0, 80, 24), hits.clone());
    let button = hits
        .iter()
        .find(|hit| hit.action == Action::ProposalCreate)
        .expect("create button");
    let down = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: button.rect.x + 1,
        row: button.rect.y,
        modifiers: KeyModifiers::NONE,
    };
    screen.handle_mouse(down, Instant::now());
    assert_eq!(screen.stage, Stage::BotsTalk);
}

#[test]
fn a_narrow_terminal_does_not_panic() {
    let screen = test_screen(Stage::Proposal);
    let backend = TestBackend::new(40, 12);
    let mut terminal = Terminal::new(backend).expect("test terminal");
    terminal
        .draw(|frame| {
            let area = frame.area();
            draw(&screen, area, frame.buffer_mut());
        })
        .expect("narrow draw");
}
