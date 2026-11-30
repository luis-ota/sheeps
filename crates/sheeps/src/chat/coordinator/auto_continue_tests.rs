//! Auto-continue prompt and rate-limit detection tests for `ChatCoordinator`.

use std::sync::{Arc, Mutex};

use sheeps_core::accounts::AutoContinueChoice;
use sheeps_core::chat::{SessionId, TurnOutcome};
use sheeps_core::time::Timestamp;
use sheeps_store::Store;
use ulid::Ulid;

use super::detect_rate_limit_label;
use super::tests::{FakeState, open_mediating, seed_queued};

#[test]
fn detect_rate_limit_recognizes_5h_weekly_and_tool_limits() {
    assert_eq!(
        detect_rate_limit_label("Hit 5h usage limit; resets at 18:00"),
        Some("5h limit")
    );
    assert_eq!(
        detect_rate_limit_label("weekly quota exceeded for this account"),
        Some("weekly limit")
    );
    assert_eq!(
        detect_rate_limit_label("HTTP 429 Too Many Requests"),
        Some("rate limit")
    );
    assert_eq!(detect_rate_limit_label("all tests passed"), None);
}

#[test]
fn chat_auto_continue_prompt_supports_once_always_and_manual() {
    let directory = tempfile::tempdir().unwrap();
    let config_path = directory.path().join("cfg").join("config.toml");
    let mut store = Store::open(directory.path().join("state.sqlite3")).unwrap();
    let session = SessionId::from_ulid(Ulid::new());
    seed_queued(&mut store, session, Timestamp::from_millis(1));
    let state = Arc::new(Mutex::new(FakeState {
        ready: true,
        ..FakeState::default()
    }));
    let mut coordinator = open_mediating(directory.path(), session, state, None, store);
    coordinator.set_config_path(config_path.clone());

    // Initially off: hitting a limit opens the prompt.
    assert!(
        coordinator
            .observe_limit_text("5h limit reached", None)
            .unwrap()
    );
    let snap = coordinator.snapshot().unwrap();
    let prompt = snap
        .active
        .auto_continue_prompt
        .expect("prompt is exposed in snapshot");
    assert_eq!(
        prompt.prompt_line(),
        "mimosa: hit 5h limit. auto-continue when it resets? [1] this time · [2] always · [3] keep manual"
    );

    // [3] keep manual leaves config untouched and auto-continue disarmed.
    coordinator
        .decide_auto_continue(AutoContinueChoice::Manual)
        .unwrap();
    assert!(!coordinator.auto_continue_armed());
    assert!(!config_path.exists());
    assert!(
        coordinator
            .snapshot()
            .unwrap()
            .active
            .auto_continue_prompt
            .is_none()
    );

    // [1] this time arms one-shot without writing config.toml.
    assert!(coordinator.notify_rate_limit("weekly limit", None).unwrap());
    coordinator
        .decide_auto_continue(AutoContinueChoice::Once)
        .unwrap();
    assert!(coordinator.auto_continue_armed());
    assert!(!config_path.exists());
    // Subsequent limit hit in the same armed session does not re-prompt.
    assert!(!coordinator.notify_rate_limit("5h limit", None).unwrap());

    // Re-open or test [2] always: persists [limits] auto_continue = true.
    let directory2 = tempfile::tempdir().unwrap();
    let config_path2 = directory2.path().join("cfg").join("config.toml");
    let mut store2 = Store::open(directory2.path().join("state.sqlite3")).unwrap();
    let session2 = SessionId::from_ulid(Ulid::new());
    seed_queued(&mut store2, session2, Timestamp::from_millis(1));
    let state2 = Arc::new(Mutex::new(FakeState {
        ready: true,
        ..FakeState::default()
    }));
    let mut coordinator2 = open_mediating(directory2.path(), session2, state2, None, store2);
    coordinator2.set_config_path(config_path2.clone());
    assert!(coordinator2.notify_rate_limit("5h limit", None).unwrap());
    coordinator2
        .decide_auto_continue(AutoContinueChoice::Always)
        .unwrap();
    assert!(coordinator2.auto_continue_armed());
    assert!(
        crate::config_store::auto_continue_enabled(Some(&config_path2)).unwrap(),
        "always persists [limits] auto_continue = true"
    );
}

#[test]
fn decide_auto_continue_keeps_pending_prompt_intact_on_error() {
    let directory = tempfile::tempdir().unwrap();
    let config_path = directory.path().join("cfg").join("config.toml");
    let mut store = Store::open(directory.path().join("state.sqlite3")).unwrap();
    let session = SessionId::from_ulid(Ulid::new());
    seed_queued(&mut store, session, Timestamp::from_millis(1));
    let state = Arc::new(Mutex::new(FakeState {
        ready: true,
        ..FakeState::default()
    }));
    let mut coordinator = open_mediating(directory.path(), session, state, None, store);
    coordinator.set_config_path(config_path.clone());

    assert!(
        coordinator
            .notify_rate_limit("5h limit", Some("wait_missing_ticket".to_owned()))
            .unwrap()
    );
    let error = coordinator
        .decide_auto_continue(AutoContinueChoice::Always)
        .unwrap_err();
    assert!(error.contains("wait ticket"), "unexpected error: {error}");

    let prompt = coordinator
        .snapshot()
        .unwrap()
        .active
        .auto_continue_prompt
        .expect("pending prompt must remain intact after a store error");
    assert_eq!(prompt.limit, "5h limit");
    assert!(
        !config_path.exists(),
        "config.toml must not be mutated when the store update fails"
    );
    assert!(!coordinator.auto_continue_armed());
}

#[test]
fn failed_turn_detects_rate_limit_in_latest_messages_past_twenty() {
    let directory = tempfile::tempdir().unwrap();
    let config_path = directory.path().join("cfg").join("config.toml");
    let mut store = Store::open(directory.path().join("state.sqlite3")).unwrap();
    let session = SessionId::from_ulid(Ulid::new());
    seed_queued(&mut store, session, Timestamp::from_millis(1));
    let state = Arc::new(Mutex::new(FakeState {
        ready: true,
        ..FakeState::default()
    }));
    let mut coordinator = open_mediating(directory.path(), session, state, None, store);
    coordinator.set_config_path(config_path);
    coordinator.tick().unwrap();

    let turn = coordinator
        .store
        .running_chat_turn(session)
        .unwrap()
        .expect("dispatched turn is running")
        .id;
    for index in 0..25 {
        coordinator
            .system_message(&format!("progress message {index}"), Some(turn))
            .unwrap();
    }
    coordinator
        .system_message("Hit 5h usage limit; resets at 18:00", Some(turn))
        .unwrap();

    coordinator
        .finish_turn(turn, TurnOutcome::Failed, None, Some("adapter_failed"))
        .unwrap();

    let prompt = coordinator
        .snapshot()
        .unwrap()
        .active
        .auto_continue_prompt
        .expect("latest rate-limit message beyond message 20 must open prompt");
    assert_eq!(prompt.limit, "5h limit");
}
