//! State-machine tests for the onboarding screen.

use super::*;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use sheeps_core::onboarding::{EngineEvidence, assess};

use super::super::persist::{Draft, now};

fn report(auth: &[&str]) -> DetectionReport {
    let now = now();
    let evidence = ["opencode", "claude", "codex"]
        .iter()
        .map(|id| {
            let mut item = EngineEvidence::new(id);
            item.authenticated = auth.contains(id);
            if item.authenticated {
                item.sessions_30d = 4;
                item.sessions_7d = 1;
                item.last_session = Some(now);
            }
            item
        })
        .collect::<Vec<_>>();
    assess(&evidence, now, 10)
}

fn screen(auth: &[&str]) -> Screen {
    let dir = std::env::temp_dir().join(format!(
        "sheeps-screen-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let ctx = Context::synthetic(dir, None, Draft::default());
    let mut screen = Screen::new(ctx, false, true);
    screen.report = report(auth);
    screen.cli_ids = authenticated_ids(&screen.report);
    screen.engine = screen.report.recommended_id().map(str::to_owned);
    screen.stage = Stage::CliSelect;
    screen.sync_selection();
    screen
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

#[test]
fn arrival_frame_ends_in_under_one_point_two_seconds() {
    let start = Instant::now();
    let arrival = Arrival::new(start, false);
    let end = start + Duration::from_millis(1_140);
    let frame = arrival.frame(end, chat::WELCOME);
    assert_eq!(frame.x, WALK_CELLS as u16);
    assert_eq!(frame.hop, 0);
    assert!(arrival.motion_done(end));
    assert!(
        arrival
            .frame(end + Duration::from_secs(2), chat::WELCOME)
            .typed
            > 0
    );
}

#[test]
fn reduced_motion_renders_the_final_frame_directly() {
    let arrival = Arrival::new(Instant::now(), true);
    let frame = arrival.frame(Instant::now(), chat::WELCOME);
    assert_eq!(frame.typed, chat::WELCOME.chars().count());
    assert!(arrival.motion_done(Instant::now()));
}

#[test]
fn cli_rows_are_only_authenticated_engines() {
    let screen = screen(&["opencode", "claude"]);
    assert_eq!(screen.cli_ids, vec!["claude", "opencode"]);
    assert!(!screen.cli_ids.iter().any(|id| id == "codex"));
}

#[test]
fn accepting_the_cli_and_the_tiers_writes_the_config() {
    let mut screen = screen(&["opencode", "claude"]);
    screen.cli_selected = screen
        .cli_ids
        .iter()
        .position(|id| id == "opencode")
        .unwrap();
    screen.confirm_cli();
    assert_eq!(screen.stage, Stage::Brain);
    assert_eq!(screen.engine.as_deref(), Some("opencode"));
    screen.accept_brain();
    assert_eq!(screen.stage, Stage::Activating);
    let config = std::fs::read_to_string(&screen.ctx.config_path).unwrap();
    assert!(config.contains("state = \"team_chat\""), "{config}");
    assert!(config.contains("simple"));
    assert!(config.contains("deepseek-v4.1-flash"));
    assert!(!config.contains("api_key"));
}

#[test]
fn fallback_requires_an_authenticated_catalog() {
    let screen = screen(&["opencode", "aider"]);
    let candidates = screen.fallback_candidates();
    assert!(!candidates.iter().any(|id| id == "aider"));
}

#[test]
fn the_suggestion_is_a_draft_until_the_card_is_accepted() {
    let mut screen = screen(&["opencode"]);
    screen.confirm_cli();
    screen.accept_brain();
    screen.open_chat();
    screen.input.text = "a terminal control plane".to_owned();
    screen.send_composer();
    assert_eq!(screen.stage, Stage::Proposal);
    let proposal = screen.proposal().cloned().expect("proposal");
    assert_eq!(proposal.sheep.len(), 1);
    let config = std::fs::read_to_string(&screen.ctx.config_path).unwrap();
    assert!(config.contains("state = \"team_chat\""), "{config}");
    assert!(!config.contains("state = \"done\""));
    assert!(!config.contains("scout"));
    screen.proposal_create();
    screen.answer_bots(false);
    loop {
        if screen.stage != Stage::SheepBrain {
            break;
        }
        let cli = screen.proposal().unwrap().sheep[screen.sheep_question]
            .cli
            .clone();
        screen.answer_sheep_cli(&cli);
        let channel = screen.proposal().unwrap().sheep[screen.sheep_question]
            .channel
            .clone();
        screen.answer_sheep_channel(&channel);
    }
    assert_eq!(screen.stage, Stage::Confirming);
    screen.confirm_create();
    assert_eq!(
        screen.stage,
        Stage::Done,
        "confirm failed: {:?} · {:?}",
        screen.problem,
        screen
            .messages
            .iter()
            .map(|message| message.text.as_str())
            .collect::<Vec<_>>()
    );
    let config = std::fs::read_to_string(&screen.ctx.config_path).unwrap();
    assert!(config.contains("state = \"done\""), "{config}");
    assert!(config.contains("channels"));
}

#[test]
fn denying_the_card_creates_no_team() {
    let mut screen = screen(&["opencode"]);
    screen.confirm_cli();
    screen.accept_brain();
    screen.open_chat();
    screen.input.text = "a terminal control plane".to_owned();
    screen.send_composer();
    screen.deny_confirmation();
    assert_eq!(screen.stage, Stage::Proposal);
    let config = std::fs::read_to_string(&screen.ctx.config_path).unwrap();
    assert!(config.contains("state = \"team_chat\""), "{config}");
    assert!(!config.contains("state = \"done\""));
    assert!(!config.contains("scout"));
}

#[test]
fn blocking_states_explain_themselves() {
    let mut screen = screen(&[]);
    screen.report = report(&[]);
    screen.stage = Stage::Blocked;
    screen.setup_problem();
    assert!(
        screen
            .problem
            .as_deref()
            .unwrap()
            .contains("no supported cli")
    );
    assert!(screen.cli_engines().is_empty());
}

#[test]
fn esc_twice_exits_and_keeps_the_resume_point() {
    let mut screen = screen(&["opencode"]);
    screen.confirm_cli();
    screen.handle_key(key(KeyCode::Esc));
    assert!(!screen.quit);
    assert_eq!(screen.ctx.draft.state, Some(OnboardingState::Brain));
    screen.handle_key(key(KeyCode::Esc));
    assert!(screen.quit);
}

#[test]
fn text_input_edits_by_grapheme_boundary() {
    let mut input = TextInput::default();
    input.insert('b');
    input.insert('o');
    input.left();
    input.insert('e');
    assert_eq!(input.text, "beo");
    input.backspace();
    assert_eq!(input.text, "bo");
    input.end();
    input.insert('\n');
    assert!(input.text.contains('\n'));
}

#[test]
fn keyboard_completes_the_whole_first_run() {
    let mut screen = test_screen(Stage::Welcome);
    screen.start();
    assert_eq!(screen.stage, Stage::CliSelect);
    screen.handle_key(key(KeyCode::Enter));
    assert_eq!(screen.stage, Stage::Brain);
    screen.handle_key(key(KeyCode::Enter));
    assert_eq!(screen.stage, Stage::Activating);
    let now = Instant::now();
    screen.activating_at = Some(now - Duration::from_secs(1));
    screen.tick(now);
    assert_eq!(screen.stage, Stage::TeamChat);
    for ch in "a terminal control plane".chars() {
        screen.handle_key(key(KeyCode::Char(ch)));
    }
    screen.handle_key(key(KeyCode::Enter));
    assert_eq!(screen.stage, Stage::Proposal);
    screen.handle_key(key(KeyCode::Char('a')));
    assert_eq!(screen.stage, Stage::BotsTalk);
    screen.handle_key(key(KeyCode::Enter));
    while screen.stage == Stage::SheepBrain {
        screen.handle_key(key(KeyCode::Enter));
        assert_eq!(screen.stage, Stage::SheepChannel);
        screen.handle_key(key(KeyCode::Enter));
    }
    assert_eq!(screen.stage, Stage::Confirming);
    screen.handle_key(key(KeyCode::Char('a')));
    assert_eq!(screen.stage, Stage::Done);
    let config = std::fs::read_to_string(&screen.ctx.config_path).unwrap();
    assert!(config.contains("state = \"done\""), "{config}");
    screen.handle_key(key(KeyCode::Enter));
    assert!(screen.quit);
}

#[test]
fn adjusting_renames_the_workspace_and_its_channel() {
    let mut screen = test_screen(Stage::Proposal);
    screen.ctx.draft.bots_asked = false;
    screen.handle_key(key(KeyCode::Char('e')));
    assert_eq!(screen.stage, Stage::Adjusting);
    for ch in "rename the workspace to flocks".chars() {
        screen.handle_key(key(KeyCode::Char(ch)));
    }
    screen.handle_key(key(KeyCode::Enter));
    let proposal = screen.proposal().expect("proposal");
    assert_eq!(proposal.workspace, "flocks");
    assert!(proposal.channels.contains(&"flocks".to_owned()));
    assert!(!proposal.channels.contains(&"sheeps".to_owned()));
    assert_eq!(screen.stage, Stage::BotsTalk);
}

#[test]
fn every_stage_maps_to_one_persisted_state() {
    let stages = [
        Stage::Arriving,
        Stage::Welcome,
        Stage::CliSelect,
        Stage::Blocked,
        Stage::WaitingInput,
        Stage::Brain,
        Stage::Activating,
        Stage::TeamChat,
        Stage::Adjusting,
        Stage::Proposal,
        Stage::BotsTalk,
        Stage::SheepBrain,
        Stage::SheepChannel,
        Stage::Confirming,
        Stage::Creating,
        Stage::Done,
    ];
    let mut seen = Vec::new();
    for stage in stages {
        let state = stage.state();
        assert!(!state.as_str().is_empty());
        assert_eq!(state.as_str(), state.as_str().to_lowercase());
        assert_eq!(Stage::from_state(state).state(), state);
        if !seen.contains(&state) {
            seen.push(state);
        }
    }
    assert_eq!(seen.len(), 7, "every onboarding state is reachable");
}

#[test]
fn only_the_text_stages_have_a_composer() {
    assert!(Stage::TeamChat.has_composer());
    assert!(Stage::Adjusting.has_composer());
    for stage in [
        Stage::Welcome,
        Stage::CliSelect,
        Stage::Brain,
        Stage::Proposal,
        Stage::BotsTalk,
        Stage::SheepBrain,
        Stage::SheepChannel,
        Stage::Confirming,
        Stage::Done,
    ] {
        assert!(!stage.has_composer(), "{stage:?} must not draw a composer");
    }
}
