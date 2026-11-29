//! Sheep identity through the coordinator: opening a session pins the
//! registered identity, dispatch hands it to the adapter, and a human message
//! written by the real path becomes a foreman-to-tile canvas event.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use sheeps_core::chat::{
    AckEvidence, AckKind, AdapterError, AdapterHealth, AdapterObservation, ChatAdapter,
    DeliveryEnvelope, DeliveryReceipt, EnsureTerminalRequest, Manifest, RequestedAction,
    TerminalBinding, TurnState,
};
use sheeps_core::ids::BotId;
use sheeps_core::time::Timestamp;
use sheeps_store::model::NewBot;
use sheeps_store::{ReaderStore, Store};
use ulid::Ulid;

use super::{ChatCoordinator, ChatOptions};
use crate::tui::canvas::{Endpoint, MessageEvent};
use crate::tui::message_feed::Tracker;

type Requests = Arc<Mutex<Vec<EnsureTerminalRequest>>>;

/// Adapter that is always ready, records what it was asked to ensure and
/// reports every turn as running.
struct RecordingAdapter {
    requests: Requests,
    manifest: Manifest,
}

impl ChatAdapter for RecordingAdapter {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn health(&mut self) -> AdapterHealth {
        AdapterHealth::Ready {
            core_id: "fake-core".into(),
        }
    }

    fn ensure_terminal(
        &mut self,
        request: EnsureTerminalRequest,
    ) -> Result<TerminalBinding, AdapterError> {
        let generation = request.generation.max(1);
        self.requests.lock().unwrap().push(request);
        TerminalBinding::new("fake-core", None, "term-1", generation)
    }

    fn send(&mut self, _binding: &TerminalBinding, envelope: &DeliveryEnvelope) -> DeliveryReceipt {
        DeliveryReceipt::Accepted {
            evidence: AckEvidence {
                kind: AckKind::TurnStarted,
                source: "fake".into(),
                observed: "started=true".into(),
                nonce: Some(envelope.nonce.clone()),
                observed_at: Timestamp::from_millis(0),
            },
        }
    }

    fn observe(&mut self, _binding: &TerminalBinding, _nonce: &str) -> AdapterObservation {
        AdapterObservation::State(TurnState::Running)
    }

    fn read_tail(
        &mut self,
        _binding: &TerminalBinding,
        _lines: u64,
    ) -> Result<String, AdapterError> {
        Ok(String::new())
    }

    fn interrupt(&mut self, _binding: &TerminalBinding) -> Result<(), AdapterError> {
        Ok(())
    }

    fn take_requested_actions(&mut self) -> Vec<RequestedAction> {
        Vec::new()
    }
}

fn register(store: &mut Store, name: &str) -> BotId {
    let bot_id = BotId::from_ulid(Ulid::new());
    store
        .create_bot(NewBot {
            bot_id,
            name: name.to_owned(),
            role: None,
            provider: None,
            workspace: None,
            policy_version: None,
            created_at_ms: 1,
        })
        .expect("register bot");
    bot_id
}

fn coordinator_for(
    directory: &tempfile::TempDir,
    store: Store,
    bot: &str,
) -> (ChatCoordinator, Requests) {
    let requests: Requests = Arc::new(Mutex::new(Vec::new()));
    let adapter = RecordingAdapter {
        requests: requests.clone(),
        manifest: Manifest::minimal("fake"),
    };
    let options = ChatOptions {
        bot: bot.to_owned(),
        role: "implementer".into(),
        cwd: directory.path().to_path_buf(),
        command: vec!["fake".into()],
        flock_id: "flock_test".into(),
        adapter_id: "fake".into(),
        session: None,
        plain: true,
        action_policy: None,
    };
    let coordinator =
        ChatCoordinator::open(options, Box::new(adapter), store).expect("open coordinator");
    (coordinator, requests)
}

fn open_store(directory: &tempfile::TempDir) -> Store {
    Store::open(directory.path().join("state.sqlite3")).expect("open store")
}

#[test]
fn a_registered_sheep_reaches_the_adapter_with_its_identity() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open_store(&directory);
    let sheep = register(&mut store, "mimosa");
    let (mut coordinator, requests) = coordinator_for(&directory, store, "mimosa");

    coordinator.submit("hello", false).unwrap();
    coordinator.tick().unwrap();

    let requests = requests.lock().unwrap();
    assert!(!requests.is_empty(), "dispatch ensures a terminal");
    assert!(
        requests
            .iter()
            .all(|request| request.sheep_bot_id == Some(sheep)),
        "every ensure carries the pinned identity: {requests:?}"
    );
}

#[test]
fn an_unregistered_name_runs_without_an_identity() {
    let directory = tempfile::tempdir().unwrap();
    let store = open_store(&directory);
    let (mut coordinator, requests) = coordinator_for(&directory, store, "ghost");

    coordinator.submit("hello", false).unwrap();
    coordinator.tick().unwrap();

    let requests = requests.lock().unwrap();
    assert!(!requests.is_empty(), "the session still dispatches");
    assert!(
        requests
            .iter()
            .all(|request| request.sheep_bot_id.is_none())
    );
}

/// The path a person takes: `sheeps bots add mimosa`, then `sheeps chat --bot
/// mimosa`. The session pins the new identity at open, the human message becomes
/// the foreman-to-tile event, and archiving afterwards keeps the pin.
#[test]
fn bots_add_then_a_chat_pins_the_sheep_and_its_event_reaches_the_tile() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("state.sqlite3");
    let mut store = open_store(&directory);
    let sheep = crate::bots::add(&mut store, "mimosa", Timestamp::from_millis(1))
        .expect("bots add mimosa")
        .bot_id;
    let (mut coordinator, requests) = coordinator_for(&directory, store, "mimosa");
    let session = coordinator.session();

    coordinator.submit("before the feed", false).unwrap();
    coordinator.tick().unwrap();
    let requests = requests.lock().unwrap();
    assert!(!requests.is_empty(), "dispatch ensures a terminal");
    assert!(
        requests
            .iter()
            .all(|request| request.sheep_bot_id == Some(sheep)),
        "dispatch carries the identity added by bots add: {requests:?}"
    );
    drop(requests);

    let reader = ReaderStore::open(&path).unwrap();
    let roster: HashSet<BotId> = HashSet::from([sheep]);
    let mut tracker = Tracker::default();
    let mut out: Vec<MessageEvent> = Vec::new();
    tracker.step(&reader, &roster, &mut out).unwrap();
    assert!(out.is_empty(), "history is not replayed");

    coordinator.submit("after the feed", false).unwrap();
    tracker.step(&reader, &roster, &mut out).unwrap();
    let expected = MessageEvent {
        from: Endpoint::Foreman,
        to: Endpoint::Sheep(sheep),
        gate: false,
    };
    assert!(out.contains(&expected), "missing {expected:?} in {out:?}");
    drop(coordinator);

    let mut store = open_store(&directory);
    assert_eq!(
        store.get_chat_session(session).unwrap().sheep_bot_id,
        Some(sheep),
        "the session is pinned when it opens"
    );
    crate::bots::archive(&mut store, "mimosa", Timestamp::from_millis(2))
        .expect("bots archive mimosa");
    assert_eq!(
        store.get_chat_session(session).unwrap().sheep_bot_id,
        Some(sheep),
        "archiving keeps the pinned identity"
    );
}

#[test]
fn a_human_message_becomes_a_foreman_to_tile_event() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("state.sqlite3");
    let mut store = open_store(&directory);
    let sheep = register(&mut store, "mimosa");
    let (mut coordinator, _requests) = coordinator_for(&directory, store, "mimosa");

    // Written before the feed starts: the feed starts at the end, not before.
    coordinator.submit("before the feed", false).unwrap();
    let reader = ReaderStore::open(&path).unwrap();
    let roster: HashSet<BotId> = HashSet::from([sheep]);
    let mut tracker = Tracker::default();
    let mut out: Vec<MessageEvent> = Vec::new();
    tracker.step(&reader, &roster, &mut out).unwrap();
    assert!(out.is_empty(), "history is not replayed");

    coordinator.submit("after the feed", false).unwrap();
    tracker.step(&reader, &roster, &mut out).unwrap();

    let expected = MessageEvent {
        from: Endpoint::Foreman,
        to: Endpoint::Sheep(sheep),
        gate: false,
    };
    assert!(out.contains(&expected), "missing {expected:?} in {out:?}");
    assert!(
        out.iter().all(|event| event.to == Endpoint::Sheep(sheep)),
        "no event names another endpoint: {out:?}"
    );
}
