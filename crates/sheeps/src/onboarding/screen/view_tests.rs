//! Rendering and interaction tests for the onboarding screen.

use super::super::model::{FrameLayout, Stage, test_screen};
use super::*;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use std::time::{Duration, Instant};

fn render_layout(screen: &Screen, width: u16, height: u16) -> (String, FrameLayout, Buffer) {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("test terminal");
    let mut layout = FrameLayout::default();
    terminal
        .draw(|frame| {
            let area = frame.area();
            layout = draw_layout(screen, area, frame.buffer_mut());
        })
        .expect("draw");
    let buffer = terminal.backend().buffer().clone();
    let mut text = String::new();
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            text.push_str(buffer[(x, y)].symbol());
        }
        text.push('\n');
    }
    (text, layout, buffer)
}

fn render_size(screen: &Screen, width: u16, height: u16) -> (String, Vec<HitArea>) {
    let (text, layout, _) = render_layout(screen, width, height);
    (text, layout.hits)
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

#[test]
fn composer_click_to_cursor_and_drag_select_delete() {
    let mut screen = test_screen(Stage::TeamChat);
    screen.input.set_text("alpha beta gamma");
    let (_, layout, buf) = render_layout(&screen, 80, 24);
    let text_rect = layout.composer_text_rect.expect("composer text rect");
    screen.publish_layout(layout, buf);

    let now = Instant::now();
    screen.handle_mouse(
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: text_rect.x + 6,
            row: text_rect.y,
            modifiers: KeyModifiers::NONE,
        },
        now,
    );
    assert_eq!(screen.input.cursor_char_index(), 6);

    screen.handle_mouse(
        MouseEvent {
            kind: MouseEventKind::Drag(MouseButton::Left),
            column: text_rect.x + 10,
            row: text_rect.y,
            modifiers: KeyModifiers::NONE,
        },
        now,
    );
    assert_eq!(screen.input.selected_text().as_deref(), Some("beta"));

    screen.handle_mouse(
        MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column: text_rect.x + 10,
            row: text_rect.y,
            modifiers: KeyModifiers::NONE,
        },
        now,
    );
    screen.handle_key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
    assert_eq!(screen.input.text(), "alpha  gamma");
}

#[test]
fn composer_soft_wrap_grows_up_to_five_lines_and_scrolls_beyond_five() {
    let mut screen = test_screen(Stage::TeamChat);

    let (_, layout1, _) = render_layout(&screen, 80, 24);
    assert_eq!(layout1.composer_text_rect.expect("rect").height, 1);

    screen.input.set_text("line one\nline two\nline three");
    let (_, layout3, _) = render_layout(&screen, 80, 24);
    assert_eq!(layout3.composer_text_rect.expect("rect").height, 3);

    screen.input.set_text("r0\nr1\nr2\nr3\nr4\nr5\nr6");
    let (_, layout7, buf7) = render_layout(&screen, 80, 24);
    let text_rect = layout7.composer_text_rect.expect("rect");
    assert_eq!(text_rect.height, 5);
    screen.publish_layout(layout7, buf7);
    screen.ensure_composer_cursor_visible();
    assert_eq!(screen.input.scroll_offset(), 2);

    let (rendered, layout_scrolled, buf_scrolled) = render_layout(&screen, 80, 24);
    assert!(
        rendered.contains('↑'),
        "missing scroll-up indicator:\n{rendered}"
    );
    assert!(
        rendered.contains("line 7/7"),
        "missing line counter:\n{rendered}"
    );
    let composer_rect = layout_scrolled.composer_rect.expect("composer rect");
    screen.publish_layout(layout_scrolled, buf_scrolled);

    // Mouse wheel up over composer scrolls composer, not timeline.
    screen.handle_mouse(
        MouseEvent {
            kind: MouseEventKind::ScrollUp,
            column: composer_rect.x + 3,
            row: composer_rect.y,
            modifiers: KeyModifiers::NONE,
        },
        Instant::now(),
    );
    assert_eq!(screen.input.scroll_offset(), 1);
    assert_eq!(screen.timeline_scroll, 0);

    let (after_wheel, _, _) = render_layout(&screen, 80, 24);
    assert!(
        after_wheel.contains('↓'),
        "missing scroll-down indicator:\n{after_wheel}"
    );
}

#[test]
fn screen_drag_selection_copies_outside_composer_and_shows_brief_toast() {
    let mut screen = test_screen(Stage::TeamChat);
    let (rendered, layout, buf) = render_layout(&screen, 80, 24);
    screen.publish_layout(layout, buf);

    let target_row = rendered
        .lines()
        .position(|line| line.contains("let's configure your team"))
        .expect("bento intro line") as u16;
    let start_col = rendered
        .lines()
        .nth(usize::from(target_row))
        .unwrap()
        .find("configure")
        .expect("configure column") as u16;
    let end_col = start_col + 8;

    let now = Instant::now();
    screen.handle_mouse(
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: start_col,
            row: target_row,
            modifiers: KeyModifiers::NONE,
        },
        now,
    );
    screen.handle_mouse(
        MouseEvent {
            kind: MouseEventKind::Drag(MouseButton::Left),
            column: end_col,
            row: target_row,
            modifiers: KeyModifiers::NONE,
        },
        now,
    );
    assert!(screen.screen_selection.has_drag());

    screen.handle_mouse(
        MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column: end_col,
            row: target_row,
            modifiers: KeyModifiers::NONE,
        },
        now,
    );
    assert_eq!(screen.take_pending_copy().as_deref(), Some("configure"));
    assert!(
        screen.toast.is_none(),
        "toast must wait for clipboard::copy outcome"
    );

    screen.report_copy_result(Ok(()), now);
    assert_eq!(screen.toast.as_deref(), Some("copied to clipboard"));

    let (with_toast, _, _) = render_layout(&screen, 80, 24);
    assert!(
        with_toast.contains("copied to clipboard"),
        "toast missing:\n{with_toast}"
    );

    screen.tick(now + Duration::from_secs(3));
    assert!(screen.toast.is_none(), "toast should expire automatically");

    screen.report_copy_result(Err("clipboard copy failed: no tool".to_owned()), now);
    assert_eq!(
        screen.toast.as_deref(),
        Some("clipboard copy failed: no tool")
    );
}

#[test]
fn clicking_interactive_action_does_not_start_screen_selection() {
    let mut screen = test_screen(Stage::Welcome);
    let (_, layout, buf) = render_layout(&screen, 80, 24);
    let start_hit = layout
        .hits
        .iter()
        .find(|hit| hit.action == Action::Start)
        .expect("start action hit")
        .rect;
    screen.publish_layout(layout, buf);

    let now = Instant::now();
    screen.handle_mouse(
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: start_hit.x,
            row: start_hit.y,
            modifiers: KeyModifiers::NONE,
        },
        now,
    );
    assert_eq!(screen.stage, Stage::CliSelect);
    assert!(!screen.screen_selection.has_drag());

    screen.handle_mouse(
        MouseEvent {
            kind: MouseEventKind::Drag(MouseButton::Left),
            column: start_hit.x + 10,
            row: start_hit.y,
            modifiers: KeyModifiers::NONE,
        },
        now,
    );
    screen.handle_mouse(
        MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column: start_hit.x + 10,
            row: start_hit.y,
            modifiers: KeyModifiers::NONE,
        },
        now,
    );
    assert!(screen.take_pending_copy().is_none());
}

#[test]
fn opencode_chat_and_scrolled_composer_plain_mode_is_pure_ascii() {
    let mut screen = test_screen(Stage::TeamChat);
    screen.unicode = false;
    screen.messages.push(super::super::chat::Message::human(
        "build a small rust flock",
    ));
    screen
        .messages
        .push(super::super::chat::Message::system("draft saved"));
    screen.input.set_text("l0\nl1\nl2\nl3\nl4\nl5\nl6");
    screen.ensure_composer_cursor_visible();

    let (text, _, _) = render_layout(&screen, 80, 24);
    assert!(
        text.is_ascii(),
        "plain chat rendered non-ascii: {:?}",
        text.chars().find(|ch| !ch.is_ascii())
    );
    assert!(
        text.contains("* bento"),
        "plain bento header missing:\n{text}"
    );
    assert!(
        text.contains("| build a small rust flock"),
        "plain human accent bar missing:\n{text}"
    );
    assert!(
        text.contains("enter send | shift+enter newline | ctrl+v paste | ctrl+c clear"),
        "plain shortcut bar missing:\n{text}"
    );
    for line in text.lines() {
        assert!(
            !line.chars().any(char::is_uppercase),
            "plain chat rendered uppercase: {line:?}"
        );
    }
}

#[test]
fn detail_overlay_clears_bold_modifier_from_underlying_welcome_card() {
    use ratatui::style::Modifier;

    let mut screen = test_screen(Stage::Welcome);
    screen.explain_welcome();
    let (_, _, buffer) = render_layout(&screen, 120, 36);
    for y in 0..buffer.area.height {
        let row: String = (0..buffer.area.width)
            .map(|x| buffer[(x, y)].symbol())
            .collect();
        if let Some(col) = row.find("sheeps is a terminal control plane") {
            let len = "sheeps is a terminal control plane".chars().count() as u16;
            for x in col as u16..col as u16 + len {
                assert!(
                    !buffer[(x, y)].modifier.contains(Modifier::BOLD),
                    "detail body cell ({x}, {y}) inherited BOLD modifier"
                );
            }
            return;
        }
    }
    panic!("expected welcome detail line in rendered buffer");
}

#[test]
fn degraded_model_banner_is_gated_to_brain_stage() {
    for stage in [Stage::Welcome, Stage::CliSelect, Stage::TeamChat] {
        let mut screen = test_screen(stage);
        screen.degraded_models = true;
        screen.setup_problem();
        assert!(
            screen.problem.is_none(),
            "{stage:?} should not show model config warning"
        );
    }

    let mut brain = test_screen(Stage::Brain);
    brain.degraded_models = true;
    brain.setup_problem();
    assert!(
        brain
            .problem
            .as_deref()
            .is_some_and(|line| line.contains("no local model config")),
        "Brain stage should show model config warning"
    );
}

#[test]
fn activating_without_fallback_avoids_redundant_fallback_copy() {
    let mut screen = test_screen(Stage::Activating);
    screen.fallback = None;
    let (text, _) = render_size(&screen, 100, 30);
    assert!(
        text.contains("no fallback"),
        "expected 'no fallback' in activating card:\n{text}"
    );
    assert!(
        !text.contains("fallback no fallback"),
        "redundant 'fallback no fallback' in activating card:\n{text}"
    );
}
