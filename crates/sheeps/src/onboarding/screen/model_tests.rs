//! State-machine tests for the onboarding screen.

use super::*;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use sheeps_core::onboarding::{EngineEvidence, assess};
use sheeps_core::project::{ProjectFacts, ProjectKind};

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
    screen.cli_ids = selectable_ids(&screen.report);
    for id in &screen.cli_ids {
        let mut models = EngineModels::new(id);
        models.configure(Some(format!("{id}/real-model")));
        screen.catalogs.insert(id.clone(), models);
    }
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
fn accepting_the_cli_and_the_tiers_only_writes_the_draft() {
    let mut screen = screen(&["opencode", "claude"]);
    screen.cli_selected = screen
        .cli_ids
        .iter()
        .position(|id| id == "opencode")
        .unwrap();
    screen.confirm_cli();
    assert_eq!(screen.stage, Stage::Brain);
    assert_eq!(screen.engine.as_deref(), Some("opencode"));
    assert_eq!(screen.plan.medium.as_deref(), Some("opencode/real-model"));
    screen.accept_brain();
    assert_eq!(screen.stage, Stage::Activating);
    assert!(
        !screen.ctx.config_path.exists(),
        "no domain object before confirmation"
    );
    let draft = std::fs::read_to_string(&screen.ctx.draft_path).unwrap();
    assert!(draft.contains("opencode/real-model"));
    assert!(!draft.contains("api_key"));
}

#[test]
fn existing_bento_model_plan_is_preserved() {
    let mut screen = screen(&["opencode"]);
    let plan = ModelPlan::uniform(Some("existing/provider-model".to_owned()));
    screen.ctx.existing = Some(sheeps_core::config::SheepsConfig {
        bento: Some(sheeps_core::config::BentoConfig::f0("opencode").with_models(&plan)),
        ..sheeps_core::config::SheepsConfig::default()
    });
    let resumed = Screen::new(screen.ctx, false, true);
    assert_eq!(resumed.plan, plan);
}

#[test]
fn confirmation_rechecks_authentication_and_writes_nothing_on_failure() {
    let mut screen = test_screen(Stage::Confirming);
    if let Some(engine) = screen
        .report
        .engines
        .iter_mut()
        .find(|engine| engine.id() == "opencode")
    {
        engine.evidence.authenticated = false;
    }
    screen.confirm_create();
    assert_eq!(screen.stage, Stage::Failed);
    assert!(!screen.ctx.config_path.exists());
}

#[test]
fn every_sheep_is_asked_for_cli_model_and_channel() {
    let mut screen = test_screen(Stage::Proposal);
    screen.ctx.draft.bots_asked = false;
    screen.proposal_create();
    screen.answer_bots(false);
    let count = screen.proposal().unwrap().sheep.len();
    for index in 0..count {
        assert_eq!(screen.sheep_question, index);
        assert_eq!(screen.stage, Stage::SheepBrain);
        screen.skip_sheep();
        assert_eq!(screen.stage, Stage::SheepModel);
        screen.skip_sheep();
        assert_eq!(screen.stage, Stage::SheepChannel);
        screen.skip_sheep();
    }
    assert_eq!(screen.stage, Stage::Confirming);
    assert!(!screen.ctx.config_path.exists());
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
    screen.input.set_text("a terminal control plane");
    screen.send_composer();
    assert_eq!(screen.stage, Stage::Proposal);
    let proposal = screen.proposal().cloned().expect("proposal");
    assert_eq!(proposal.sheep.len(), 1);
    assert!(
        !screen.ctx.config_path.exists(),
        "no config before confirmation"
    );
    let draft = std::fs::read_to_string(&screen.ctx.draft_path).unwrap();
    assert!(draft.contains("a terminal control plane"));
    assert!(!draft.contains("state = \"done\""));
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
        assert_eq!(screen.stage, Stage::SheepModel);
        let model = screen.proposal().unwrap().sheep[screen.sheep_question]
            .model
            .clone();
        screen.answer_sheep_model(model);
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
    let store = sheeps_store::Store::open(screen.ctx.workspace_path.join("state.sqlite3"))
        .expect("open flock store");
    assert!(
        store.bot_by_name("bento").unwrap().is_some(),
        "bento should be registered in sheeps-store"
    );
    assert!(
        store.bot_by_name("scout").unwrap().is_some(),
        "confirmed sheep should be registered in sheeps-store"
    );
}

#[test]
fn denying_the_card_creates_no_team() {
    let mut screen = test_screen(Stage::Confirming);
    screen.deny_confirmation();
    assert_eq!(screen.stage, Stage::Proposal);
    assert!(!screen.ctx.config_path.exists(), "denial creates no config");
    assert!(screen.ctx.draft_path.exists(), "the draft is kept");
}

/// Regression: the draft is saved before `config.toml` is written, and a draft
/// that cannot be saved stops the confirmation with no config on disk.
#[test]
fn an_unsaved_draft_stops_the_confirmation_before_any_config_write() {
    let mut screen = test_screen(Stage::Confirming);
    let blocker = screen.ctx.workspace_path.join("blocker");
    std::fs::write(&blocker, "a file where the draft directory should be").unwrap();
    screen.ctx.draft_path = blocker.join("onboarding.toml");
    screen.confirm_create();
    assert_eq!(screen.stage, Stage::Failed);
    assert!(
        !screen.ctx.config_path.exists(),
        "no config without a saved draft"
    );
    let problem = screen.problem.clone().unwrap_or_default();
    assert!(problem.contains("could not save"), "{problem}");
}

/// Regression: the confirmation card re-reads the project facts, so a file
/// added after the suggestion changes the facts the draft is saved with.
#[test]
fn rescan_refreshes_the_project_facts() {
    let mut screen = test_screen(Stage::Proposal);
    screen.facts = Some(ProjectFacts::plain("sheeps"));
    std::fs::write(
        screen.ctx.workspace_path.join("Cargo.toml"),
        "[package]\nname = \"sheeps\"\n",
    )
    .unwrap();
    screen.refresh_environment();
    assert!(
        screen
            .facts
            .as_ref()
            .is_some_and(|facts| facts.kind == ProjectKind::Rust),
        "facts were not rescanned"
    );
}

#[test]
fn the_suggestion_card_edits_the_sheep_model() {
    let mut screen = test_screen(Stage::Proposal);
    screen.handle_key(key(KeyCode::Char('m')));
    assert_eq!(
        screen.picker.as_ref().map(|picker| picker.kind.clone()),
        Some(PickerKind::SheepModel(0))
    );
}

#[test]
fn explanations_name_config_files_without_absolute_paths() {
    let mut screen = test_screen(Stage::Brain);
    let mut models = EngineModels::new("opencode");
    models.configure(Some("provider/model".to_owned()));
    models
        .sources
        .push("/home/someone/.config/opencode/opencode.json".to_owned());
    screen.catalogs.insert("opencode".to_owned(), models);
    screen.explain_brain();
    let detail = screen.detail.clone().expect("detail");
    assert!(
        detail
            .lines
            .iter()
            .any(|line| line == "model config: opencode.json"),
        "{:?}",
        detail.lines
    );
    assert!(
        detail.lines.iter().all(|line| !line.contains("/home/")),
        "{:?}",
        detail.lines
    );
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
    let mut input = TextEditor::new();
    input.insert_char('b');
    input.insert_char('o');
    input.move_left(false);
    input.insert_char('e');
    assert_eq!(input.text(), "beo");
    input.backspace();
    assert_eq!(input.text(), "bo");
    input.move_end(false);
    input.insert_newline();
    assert!(input.text().contains('\n'));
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
        assert_eq!(screen.stage, Stage::SheepModel);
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
        Stage::SheepModel,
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
        Stage::SheepModel,
        Stage::SheepChannel,
        Stage::Confirming,
        Stage::Done,
    ] {
        assert!(!stage.has_composer(), "{stage:?} must not draw a composer");
    }
}

#[test]
fn unchecked_login_is_selectable_only_after_verified_engines() {
    let mut agy = EngineEvidence::new("agy");
    agy.version = None;
    agy.login_unchecked = true;
    let mut claude = EngineEvidence::new("claude");
    claude.authenticated = true;

    let report = assess(&[agy, claude], now(), 0);
    assert_eq!(selectable_ids(&report), vec!["claude", "agy"]);

    let lines = super::super::persist::login_lines(&report);
    let expected = "login not checked: agy - ";
    assert!(
        lines.iter().any(|line| line.starts_with(expected)),
        "{lines:?}"
    );
    assert!(!lines.iter().any(|line| line.contains("needs login: agy")));
}

#[test]
fn unchecked_login_alone_is_offered_but_never_preselected_as_verified() {
    let mut agy = EngineEvidence::new("agy");
    agy.version = None;
    agy.login_unchecked = true;

    let report = assess(&[agy], now(), 0);
    assert_eq!(selectable_ids(&report), vec!["agy"]);
    assert_eq!(
        report.state,
        sheeps_core::onboarding::DetectionState::WaitingInput
    );
}

#[test]
fn picker_search_resets_selection_when_query_narrows_list() {
    let mut screen = test_screen(Stage::Brain);
    let mut models = EngineModels::new("opencode");
    models.configure(Some("alpha/model".to_owned()));
    models.add_model("beta/model");
    models.add_model("gamma/model");
    screen.catalogs.insert("opencode".to_owned(), models);
    screen.handle_key(key(KeyCode::Char('2')));
    screen.handle_key(key(KeyCode::Down));
    screen.handle_key(key(KeyCode::Down));
    assert_eq!(screen.picker.as_ref().unwrap().selected, 2);
    for ch in "gamma".chars() {
        screen.handle_key(key(KeyCode::Char(ch)));
    }
    assert_eq!(screen.picker.as_ref().unwrap().selected, 0);
    screen.handle_key(key(KeyCode::Enter));
    assert!(screen.picker.is_none());
    assert_eq!(screen.plan.medium.as_deref(), Some("gamma/model"));
}

#[test]
fn timeline_page_up_scrolls_up_and_page_down_scrolls_down() {
    let mut screen = test_screen(Stage::Proposal);
    assert_eq!(screen.timeline_scroll, 0);
    screen.handle_key(key(KeyCode::PageUp));
    assert_eq!(screen.timeline_scroll, 5);
    screen.handle_key(key(KeyCode::PageDown));
    assert_eq!(screen.timeline_scroll, 0);
}

#[test]
fn ask_sheep_brain_and_channel_focus_suggested_values() {
    let mut screen = test_screen(Stage::Proposal);
    assert_eq!(screen.cli_ids, vec!["claude", "opencode"]);
    screen.sheep_question = 0;
    if let Some(proposal) = screen.ctx.draft.proposal.as_mut() {
        proposal.sheep[0].cli = "opencode".to_owned();
        proposal.sheep[0].channel = "reviews".to_owned();
    }
    screen.ask_sheep_brain();
    assert_eq!(screen.sheep_focus, 1);
    screen.ask_sheep_channel();
    assert_eq!(screen.sheep_focus, 1);
}

#[test]
fn explain_cli_omits_trailing_separator_when_no_positive_signals() {
    let mut screen = test_screen(Stage::CliSelect);
    let mut agy = EngineEvidence::new("agy");
    agy.login_unchecked = true;
    screen.report = assess(&[agy], now(), 0);
    screen.cli_ids = selectable_ids(&screen.report);
    screen.explain_cli();
    let detail = screen.detail.as_ref().expect("detail");
    assert!(
        detail.lines.iter().any(|line| line == "agy · score 0"),
        "{:?}",
        detail.lines
    );
}

#[test]
fn confirm_cli_reconciles_stale_fallback() {
    let mut screen = test_screen(Stage::CliSelect);
    screen.engine = Some("opencode".to_owned());
    screen.fallback = Some("claude".to_owned());
    screen.cli_ids = vec!["opencode".to_owned()];
    screen.cli_selected = 0;
    screen.confirm_cli();
    assert_eq!(screen.fallback, None);
}

#[test]
fn bento_pose_animates_over_time_when_motion_is_enabled() {
    let mut screen = test_screen(Stage::Welcome);
    screen.motion = false;
    assert_eq!(screen.bento_pose(), Pose::default());

    screen.motion = true;
    let start = screen.anim_start;
    let mut saw_blink = false;
    let mut saw_hop = false;
    let mut fx_phases = std::collections::BTreeSet::new();
    for step in 0..=45 {
        let now = start + Duration::from_millis(step * 110);
        screen.tick(now);
        let pose = screen.bento_pose();
        if pose.blink {
            saw_blink = true;
        }
        if pose.hop > 0 {
            saw_hop = true;
        }
        if let Fx::Sparkle(phase) = pose.fx {
            fx_phases.insert(phase);
        }
    }
    assert!(saw_blink, "bento should blink periodically");
    assert!(saw_hop, "bento should gently hop periodically");
    assert!(fx_phases.len() >= 2, "bento sparkle fx should cycle");
}

#[test]
fn spinner_glyph_advances_and_respects_plain_and_no_motion() {
    let mut screen = test_screen(Stage::Activating);
    screen.motion = false;
    screen.unicode = true;
    let static_unicode = screen.spinner_glyph();
    screen.unicode = false;
    assert!(screen.spinner_glyph().is_ascii());

    screen.motion = true;
    screen.unicode = true;
    let start = screen.anim_start;
    screen.tick(start + Duration::from_millis(250));
    assert_ne!(screen.spinner_glyph(), static_unicode);
    screen.unicode = false;
    assert!(screen.spinner_glyph().is_ascii());
}

#[test]
fn composer_ctrl_a_and_backspace_deletes_all_and_shift_select_replaces() {
    let mut screen = test_screen(Stage::TeamChat);
    screen.input.set_text("hello world");

    // Shift+Left selects "ld", typing '!' replaces the selection.
    screen.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::SHIFT));
    screen.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::SHIFT));
    assert_eq!(screen.input.selected_text().as_deref(), Some("ld"));
    screen.handle_key(key(KeyCode::Char('!')));
    assert_eq!(screen.input.text(), "hello wor!");

    // Ctrl+A selects all and Backspace deletes the entire buffer.
    screen.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL));
    assert_eq!(screen.input.selected_text().as_deref(), Some("hello wor!"));
    screen.handle_key(key(KeyCode::Backspace));
    assert!(screen.input.is_empty());
    assert_eq!(screen.input.cursor_char_index(), 0);
}

#[test]
fn composer_ctrl_c_clears_non_empty_input_and_defers_when_empty() {
    let mut screen = test_screen(Stage::TeamChat);
    screen.input.set_text("draft message\nsecond line");
    screen.input.select_all();

    screen.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
    assert!(screen.input.is_empty());
    assert_eq!(screen.input.selected_range(), None);
    assert_eq!(screen.input.scroll_offset(), 0);
    assert!(
        !screen.quit,
        "ctrl+c with text must clear instead of quitting"
    );

    screen.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
    assert!(screen.quit, "ctrl+c on empty composer should exit/defer");
}

#[test]
fn composer_bracketed_paste_replaces_selection_and_normalizes_crlf() {
    let mut screen = test_screen(Stage::TeamChat);
    screen.input.set_text("build app");
    screen.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::SHIFT));
    screen.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::SHIFT));
    screen.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::SHIFT));
    assert_eq!(screen.input.selected_text().as_deref(), Some("app"));

    screen.handle_paste("tui\r\ncli".to_owned());
    assert_eq!(screen.input.text(), "build tui\ncli");
}
