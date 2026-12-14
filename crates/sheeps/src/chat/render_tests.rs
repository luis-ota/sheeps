use super::*;
use crate::chat::view::{ActiveView, GateView, Metric, QueueRow, RenderMessage, RenderPart};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use sheeps_core::chat::{ActionCommand, ActionKind, ChatApprovalId};

fn snapshot() -> ChatSnapshot {
    let active = ActiveView {
        id: sheeps_core::chat::SessionId::from_ulid(ulid::Ulid::new()),
        bot: "mimosa".into(),
        role: "implementer".into(),
        title: "fix retry".into(),
        state: sheeps_core::chat::SessionState::Ready,
        state_reason: None,
        gate_count: 0,
        queue_depth: 0,
        turn_elapsed: Metric::unreported("no turn running"),
        tokens: Metric::unreported("adapter does not report"),
        cost: Metric::unreported("adapter does not report"),
        context: Metric::unreported("adapter does not report"),
        adapter_id: "opencode".into(),
        limited_adapter: false,
        ungated: false,
        unconfirmed_note: None,
        timeline: vec![RenderMessage {
            author: "you".into(),
            time: "14:02".into(),
            parts: vec![RenderPart {
                style: PartStyle::Text,
                lines: vec!["fix the retry in the client and run the tests".into()],
            }],
            is_human: true,
        }],
        gate: None,
        auto_continue_prompt: None,
        queue: Vec::new(),
        artifacts: Vec::new(),
        pending_attachments: Vec::new(),
        draft_body: String::new(),
        draft_cursor: 0,
        palette: crate::chat::view::palette_for(
            false,
            sheeps_core::chat::SessionState::Ready,
            false,
            false,
        ),
    };
    ChatSnapshot {
        flock_id: "local".into(),
        sessions: vec![SessionSummary {
            id: active.id,
            bot: active.bot.clone(),
            role: active.role.clone(),
            state: active.state,
            gate_count: 0,
            queue_depth: 0,
            active: true,
            archived: false,
        }],
        active,
    }
}

fn test_command(argv: Vec<String>, cwd: &str, paths: Vec<String>) -> ActionCommand {
    ActionCommand::new(ActionKind::Exec, argv, cwd, paths).unwrap()
}

fn ui(mode: Mode) -> UiState {
    UiState {
        composer: TextEditor::new(),
        mode,
        sidebar: true,
        scroll_from_bottom: 0,
        palette_query: String::new(),
        palette_selected: 0,
        queue_selected: 0,
        sessions_selected: 0,
        diag_selected: 0,
        artifact_title: String::new(),
        artifact_body: String::new(),
        artifact_scroll: 0,
        quit_prompt: None,
        notice: None,
        plain: true,
        diag: String::new(),
    }
}

fn render_at(width: u16, height: u16, state: &UiState, snapshot: &ChatSnapshot) -> String {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| {
            draw(snapshot, state, frame);
        })
        .unwrap();
    terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|cell| cell.symbol())
        .collect()
}

#[test]
fn draws_at_80x24_without_panic() {
    let text = render_at(80, 24, &ui(Mode::Composer), &snapshot());
    assert!(text.contains("mimosa"));
    assert!(text.contains("enter send"));
    assert!(text.contains("compose"));
}

#[test]
fn gate_replaces_composer() {
    let mut snap = snapshot();
    snap.active.gate_count = 1;
    snap.active.state = sheeps_core::chat::SessionState::Gate;
    snap.active.gate = Some(GateView {
        id: ChatApprovalId::from_ulid(ulid::Ulid::new()),
        command: test_command(
            vec!["git".into(), "push".into(), "origin".into()],
            "/dev/sheeps",
            vec!["branch:fix/retry".into()],
        ),
        risk: "network".into(),
        reason: Some("tests passed".into()),
        expires_in: "8m".into(),
        index: 1,
        total: 1,
        nonce: "shown_test".into(),
    });
    let text = render_at(80, 24, &ui(Mode::Gate), &snap);
    assert!(text.contains(&format!("gate {}", snap.active.gate.as_ref().unwrap().id)));
    assert!(text.contains("approve once"));
    assert!(!text.contains("compose"));
}

#[test]
fn gate_decision_requires_a_fully_visible_command() {
    let mut snap = snapshot();
    snap.active.gate = Some(GateView {
        id: ChatApprovalId::from_ulid(ulid::Ulid::new()),
        command: test_command(vec!["x".repeat(100)], "/repo", Vec::new()),
        risk: "execute".into(),
        reason: None,
        expires_in: "1m".into(),
        index: 1,
        total: 1,
        nonce: "shown_test".into(),
    });
    let backend = TestBackend::new(80, 24);
    let mut terminal = Terminal::new(backend).unwrap();
    let mut visible = None;
    terminal
        .draw(|frame| visible = draw(&snap, &ui(Mode::Gate), frame))
        .unwrap();
    assert_eq!(visible, None);
    snap.active.gate.as_mut().unwrap().command =
        test_command(vec!["git".into(), "status".into()], "/repo", Vec::new());
    terminal
        .draw(|frame| visible = draw(&snap, &ui(Mode::Gate), frame))
        .unwrap();
    assert!(visible.is_some());
    terminal
        .draw(|frame| visible = draw(&snap, &ui(Mode::Help), frame))
        .unwrap();
    assert_eq!(visible, None);
}

#[test]
fn gate_evidence_requires_the_cwd_and_paths_lines_to_fit() {
    let mut snap = snapshot();
    snap.active.gate = Some(GateView {
        id: ChatApprovalId::from_ulid(ulid::Ulid::new()),
        command: test_command(
            vec!["git".into(), "push".into()],
            "/repo",
            vec![format!("file:{}", "p".repeat(120))],
        ),
        risk: "execute".into(),
        reason: None,
        expires_in: "1m".into(),
        index: 1,
        total: 1,
        nonce: "shown_test".into(),
    });
    let backend = TestBackend::new(80, 24);
    let mut terminal = Terminal::new(backend).unwrap();
    let mut visible = None;
    terminal
        .draw(|frame| visible = draw(&snap, &ui(Mode::Gate), frame))
        .unwrap();
    assert_eq!(
        visible, None,
        "a paths line that does not fit leaves the command unseen"
    );

    snap.active.gate.as_mut().unwrap().command =
        test_command(vec!["git".into(), "push".into()], "/repo", Vec::new());
    terminal
        .draw(|frame| visible = draw(&snap, &ui(Mode::Gate), frame))
        .unwrap();
    assert!(visible.is_some());
}

#[test]
fn gate_shows_env_refs_and_requires_them_to_fit() {
    let mut snap = snapshot();
    let mut command = test_command(vec!["deploy".into()], "/repo", Vec::new());
    command.env_refs.push("DEPLOY_ENV".into());
    snap.active.gate = Some(GateView {
        id: ChatApprovalId::from_ulid(ulid::Ulid::new()),
        command,
        risk: "execute".into(),
        reason: None,
        expires_in: "1m".into(),
        index: 1,
        total: 1,
        nonce: "shown_test".into(),
    });
    let text = render_at(80, 24, &ui(Mode::Gate), &snap);
    assert!(text.contains("env: DEPLOY_ENV"));

    let backend = TestBackend::new(80, 24);
    let mut terminal = Terminal::new(backend).unwrap();
    let mut visible = None;
    terminal
        .draw(|frame| visible = draw(&snap, &ui(Mode::Gate), frame))
        .unwrap();
    assert!(visible.is_some());
    assert_eq!(
        visible.as_ref().unwrap().command().env_refs,
        vec!["DEPLOY_ENV".to_owned()]
    );

    snap.active.gate.as_mut().unwrap().command.env_refs = vec!["E".repeat(120)];
    terminal
        .draw(|frame| visible = draw(&snap, &ui(Mode::Gate), frame))
        .unwrap();
    assert_eq!(
        visible, None,
        "an env-ref line that does not fit leaves the command unseen"
    );
}

#[test]
fn unknown_has_no_success_style() {
    assert_ne!(state_style("unknown", false), state_style("ready", false));
    assert_eq!(state_style("unknown", true), Style::default());
}

#[test]
fn queue_overlay_fits_80x24() {
    let mut snap = snapshot();
    snap.active.queue.push(QueueRow {
        seq: 7,
        state: sheeps_core::chat::QueueState::Queued,
        age: "2m".into(),
        preview: "run the tests again".into(),
        retry_of: None,
    });
    let text = render_at(80, 24, &ui(Mode::Queue), &snap);
    assert!(text.contains("queue"));
    assert!(text.contains("run the tests"));
}

#[test]
fn auto_continue_prompt_renders_inline_lowercase() {
    let mut snap = snapshot();
    snap.active.auto_continue_prompt = Some(crate::chat::view::AutoContinuePromptView {
        bot: "Mimosa".into(),
        limit: "5h Limit".into(),
    });
    let text = render_at(140, 24, &ui(Mode::AutoContinuePrompt), &snap);
    assert!(
        text.contains(
            "mimosa: hit 5h limit. auto-continue when it resets? [1] this time · [2] always · [3] keep manual"
        ),
        "{text}"
    );
    assert!(text.contains("1 this time · 2 always · 3 / esc keep manual"));
}

#[test]
fn composer_auto_grows_one_to_five_and_scrolls() {
    let snap = snapshot();
    let mut state = ui(Mode::Composer);
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();

    let mut layout = ChatLayout::default();
    terminal
        .draw(|frame| layout = draw_with_layout(&snap, &state, frame).1)
        .unwrap();
    assert_eq!(layout.composer_visible_rows, 1);

    state.composer.set_text("l1\nl2\nl3");
    terminal
        .draw(|frame| layout = draw_with_layout(&snap, &state, frame).1)
        .unwrap();
    assert_eq!(layout.composer_visible_rows, 3);

    state.composer.set_text("l1\nl2\nl3\nl4\nl5\nl6\nl7");
    state
        .composer
        .ensure_cursor_visible(layout.wrap_width, DEFAULT_MAX_VISIBLE_ROWS);
    terminal
        .draw(|frame| layout = draw_with_layout(&snap, &state, frame).1)
        .unwrap();
    assert_eq!(layout.composer_visible_rows, 5);
    assert_eq!(state.composer.scroll_offset(), 2);

    let rendered: String = terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    assert!(rendered.contains("l7"));
    assert!(rendered.contains("3-7/7"));
}

#[test]
fn composer_click_to_cursor_and_accent_bar_render() {
    let snap = snapshot();
    let mut state = ui(Mode::Composer);
    state.plain = false;
    state.composer.set_text("first line\nsecond line");

    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    let mut layout = ChatLayout::default();
    terminal
        .draw(|frame| layout = draw_with_layout(&snap, &state, frame).1)
        .unwrap();

    state.composer.click_at(1, 3, layout.wrap_width);
    assert_eq!(state.composer.cursor_char_index(), 14); // 'o' in "second"

    state.composer.drag_to(1, 6, layout.wrap_width);
    assert_eq!(state.composer.selected_text().as_deref(), Some("ond"));

    terminal
        .draw(|frame| layout = draw_with_layout(&snap, &state, frame).1)
        .unwrap();

    let buf = terminal.backend().buffer();
    let rendered: String = buf.content().iter().map(|cell| cell.symbol()).collect();
    assert!(rendered.contains("┃"));

    let sel_y = layout.composer_text_area.y + 1;
    let sel_x = layout.composer_text_area.x + 3;
    assert_eq!(buf[(sel_x, sel_y)].bg, Color::Cyan);
    assert_eq!(buf[(sel_x, sel_y)].fg, Color::Black);
}
