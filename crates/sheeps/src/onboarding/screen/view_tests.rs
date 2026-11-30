//! Rendering and interaction tests for the onboarding screen.

use super::super::model::{Stage, test_screen};
use super::*;
use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use std::time::Instant;

fn render_size(screen: &Screen, width: u16, height: u16) -> (String, Vec<HitArea>) {
    let backend = TestBackend::new(width, height);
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

fn render(screen: &Screen) -> (String, Vec<HitArea>) {
    render_size(screen, 80, 24)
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
    for (w, h) in [(40, 12), (20, 6)] {
        for stage in [
            Stage::Welcome,
            Stage::CliSelect,
            Stage::Brain,
            Stage::Proposal,
            Stage::Confirming,
        ] {
            let mut screen = test_screen(stage);
            let _ = render_size(&screen, w, h);
            screen.explain_welcome();
            let _ = render_size(&screen, w, h);
            screen.close_detail();
            screen.picker = Some(super::super::model::Picker {
                kind: super::super::model::PickerKind::Tier(sheeps_core::models::ModelTier::Medium),
                query: String::new(),
                selected: 0,
                scroll: 0,
            });
            let _ = render_size(&screen, w, h);
        }
    }
}

#[test]
fn welcome_screen_has_no_overlap_between_sheep_label_bubble_and_buttons() {
    for (w, h) in [(80, 24), (120, 36)] {
        let screen = test_screen(Stage::Welcome);
        let (text, _) = render_size(&screen, w, h);
        let lines: Vec<&str> = text.lines().collect();

        let bubble_row = lines
            .iter()
            .position(|line| line.contains("let's configure sheeps"))
            .expect("welcome bubble");
        let subtitle_row = lines
            .iter()
            .position(|line| line.contains("three steps: your cli, my brain, your team."))
            .expect("welcome subtitle");
        let bento_row = lines
            .iter()
            .position(|line| line.contains("bento"))
            .expect("bento label");
        let button_row = lines[..lines.len() - 1]
            .iter()
            .position(|line| line.contains("enter start"))
            .expect("inline welcome button");

        assert!(
            lines[bubble_row].contains("██▀▀▀▀██"),
            "top of sheep should sit cleanly beside bubble: {:?}",
            lines[bubble_row]
        );
        assert!(
            lines[subtitle_row].contains("█▄▀  ▀▄█"),
            "middle of sheep should sit cleanly beside subtitle: {:?}",
            lines[subtitle_row]
        );
        assert!(
            !lines[bento_row].contains('█') && !lines[bento_row].contains('▀'),
            "bento label must not overlap sheep face: {:?}",
            lines[bento_row]
        );
        assert!(
            button_row > bento_row,
            "inline buttons (row {button_row}) must appear below bento label (row {bento_row})"
        );
    }
}

#[test]
fn confirm_card_bottom_border_is_not_overwritten_by_disclaimer() {
    for (w, h) in [(80, 24), (120, 36)] {
        let screen = test_screen(Stage::Confirming);
        let (text, _) = render_size(&screen, w, h);
        let lines: Vec<&str> = text.lines().collect();

        let top_row = lines
            .iter()
            .position(|line| line.contains("╭ create"))
            .expect("confirm top border");
        let bottom_row = lines
            .iter()
            .enumerate()
            .skip(top_row + 1)
            .find(|(_, line)| line.contains('╰') && line.contains('╯'))
            .map(|(index, _)| index)
            .expect("confirm bottom border");
        let note_row = lines
            .iter()
            .position(|line| line.contains("nothing is created until you accept"))
            .expect("confirm disclaimer");

        assert!(bottom_row > top_row);
        assert!(
            note_row > bottom_row,
            "disclaimer (row {note_row}) must sit below bottom border (row {bottom_row})"
        );
        for (row, line) in lines.iter().enumerate().take(bottom_row).skip(top_row + 1) {
            assert!(
                line.contains('│'),
                "confirm card row {row} missing side border: {line:?}"
            );
        }
    }
}

#[test]
fn brain_footer_fits_at_80_columns_and_renders_toast() {
    let mut screen = test_screen(Stage::Brain);
    screen.clear_fallback();
    let (text, _) = render_size(&screen, 80, 24);
    let footer = text.lines().last().expect("footer");
    assert!(footer.contains("enter accept"), "footer: {footer:?}");
    assert!(footer.contains("esc defer"), "footer truncated: {footer:?}");
    assert!(
        text.contains("no fallback cli"),
        "brain screen should render toast after clearing fallback"
    );
}

#[test]
fn plain_mode_renders_pure_ascii_on_every_stage() {
    for stage in STAGES {
        let mut screen = test_screen(stage);
        screen.unicode = false;
        let (text, _) = render_size(&screen, 80, 24);
        assert!(
            text.is_ascii(),
            "{stage:?} in plain mode rendered non-ascii: {:?}",
            text.chars().find(|ch| !ch.is_ascii())
        );
    }
}

#[test]
fn bento_animates_across_frames_when_motion_is_enabled() {
    for stage in [
        Stage::Welcome,
        Stage::CliSelect,
        Stage::Activating,
        Stage::Done,
    ] {
        let mut screen = test_screen(stage);
        screen.motion = true;
        let start = screen.anim_start;
        let mut frames = Vec::new();
        for ms in [0_u64, 300, 700, 1_100, 3_450] {
            screen.tick(start + std::time::Duration::from_millis(ms));
            let (text, _) = render_size(&screen, 80, 24);
            frames.push(text);
        }
        let distinct = frames
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len();
        assert!(
            distinct >= 2,
            "{stage:?} should visibly animate across frames when motion is enabled"
        );
    }
}

#[test]
fn no_motion_keeps_bento_still_and_avoids_idle_deadlines() {
    for stage in [Stage::Welcome, Stage::CliSelect, Stage::Brain] {
        let mut screen = test_screen(stage);
        screen.motion = false;
        assert!(screen.next_deadline().is_none());
        let (first, _) = render_size(&screen, 80, 24);
        let later = screen.anim_start + std::time::Duration::from_secs(4);
        screen.tick(later);
        let (second, _) = render_size(&screen, 80, 24);
        assert_eq!(first, second, "{stage:?} changed despite --no-motion");
    }
}

#[test]
fn wide_terminal_centers_shell_and_renders_stepper() {
    let screen = test_screen(Stage::CliSelect);
    let (text, _) = render_size(&screen, 120, 36);
    let top_line = text
        .lines()
        .find(|line| line.contains("sheeps · first run"))
        .expect("header line");
    let leading_spaces = top_line.chars().take_while(|ch| *ch == ' ').count();
    assert!(
        leading_spaces >= 10,
        "expected centered shell at 120 cols, got leading_spaces={leading_spaces}: {top_line:?}"
    );
    for step in ["welcome", "cli", "brain", "team", "confirm"] {
        assert!(
            top_line.contains(step),
            "stepper missing {step:?} on header: {top_line:?}"
        );
    }
}

#[test]
fn sheep_face_never_overwrites_card_borders_or_summary_copy() {
    let cli = test_screen(Stage::CliSelect);
    let (cli_text, _) = render_size(&cli, 80, 24);
    let cli_lines: Vec<&str> = cli_text.lines().collect();
    let companion_bottom = cli_lines
        .iter()
        .position(|line| line.contains('╰') && line.contains('╯'))
        .expect("companion bottom border");
    assert!(
        !cli_lines[companion_bottom].contains('█') && !cli_lines[companion_bottom].contains('▀'),
        "bento overwrote companion bottom border: {:?}",
        cli_lines[companion_bottom]
    );

    let done = test_screen(Stage::Done);
    let (done_text, _) = render_size(&done, 80, 24);
    let done_lines: Vec<&str> = done_text.lines().collect();
    let chin_row = done_lines
        .iter()
        .position(|line| line.contains("▀██▄▄██▀"))
        .expect("done bento chin");
    let summary_row = done_lines
        .iter()
        .position(|line| line.contains("workspace sheeps"))
        .expect("done summary");
    assert!(
        summary_row > chin_row,
        "done summary (row {summary_row}) overlapped bento chin (row {chin_row})"
    );
}

#[test]
fn overlays_have_side_borders_and_block_background_hits() {
    let mut screen = test_screen(Stage::Brain);
    screen.explain_brain();
    let (text, hits) = render(&screen);
    assert!(text.contains('│'), "detail overlay missing side borders");
    assert!(
        hits.iter().all(|hit| hit.action == Action::CloseDetail),
        "detail overlay leaked background hits: {hits:?}"
    );

    screen.close_detail();
    screen.picker = Some(super::super::model::Picker {
        kind: super::super::model::PickerKind::Tier(sheeps_core::models::ModelTier::Medium),
        query: String::new(),
        selected: 0,
        scroll: 0,
    });
    let (text, hits) = render(&screen);
    assert!(text.contains('│'), "picker overlay missing side borders");
    assert!(
        hits.iter()
            .all(|hit| matches!(hit.action, Action::PickerRow(_) | Action::PickerClose)),
        "picker overlay leaked background hits: {hits:?}"
    );
}
