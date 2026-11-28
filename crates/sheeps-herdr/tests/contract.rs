//! Offline contract tests against the official `hc 0.1.22` fixtures.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::sync::{Mutex, mpsc};

use sheeps_herdr::transport::Transport;
use sheeps_herdr::{
    ApplyOutcome, BlockedKind, EventFilter, EventReducer, HerdrClient, HerdrConfig, HerdrPort,
    LabelPatch, ReadRequest, RunOwnership, SendRequest, SpawnRequest, TerminalFilter, TerminalRef,
    TerminalState, TerminalStatus, WaitRequest, event_from_wire,
};

const FIXTURE_DIR: &str = "tests/fixtures/herdr/0.1.22";

fn fixture_path(name: &str) -> PathBuf {
    [env!("CARGO_MANIFEST_DIR"), FIXTURE_DIR, name]
        .iter()
        .collect()
}

fn fixture_lines(name: &str) -> Vec<Value> {
    let raw = std::fs::read_to_string(fixture_path(name)).expect("JSONL fixture exists");
    raw.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).expect("fixture contains valid JSONL"))
        .collect()
}

/// Transport that answers each request with the fixture response with the same ID.
///
/// Simulates a Core that responds immediately; never delivers responses before the
/// matching request, so correlation by ID is truly exercised.
#[derive(Debug, Clone)]
struct ScriptedTransport {
    inner: Arc<ScriptedInner>,
}

#[derive(Debug)]
struct ScriptedInner {
    replies: StdMutex<BTreeMap<u64, Value>>,
    inbound: Mutex<mpsc::UnboundedReceiver<Value>>,
    inbound_tx: mpsc::UnboundedSender<Value>,
    sent: StdMutex<Vec<Value>>,
}

impl ScriptedTransport {
    fn from_fixture(name: &str) -> Self {
        let replies: BTreeMap<u64, Value> = fixture_lines(name)
            .into_iter()
            .filter_map(|message| {
                let id = message["id"].as_u64()?;
                Some((id, message))
            })
            .collect();
        let (inbound_tx, inbound) = mpsc::unbounded_channel();
        Self {
            inner: Arc::new(ScriptedInner {
                replies: StdMutex::new(replies),
                inbound: Mutex::new(inbound),
                inbound_tx,
                sent: StdMutex::new(Vec::new()),
            }),
        }
    }

    fn sent(&self) -> Vec<Value> {
        self.inner.sent.lock().expect("sent lock").clone()
    }
}

#[async_trait]
impl Transport for ScriptedTransport {
    async fn send(&self, message: Value) -> Result<(), sheeps_herdr::HerdrError> {
        let id = message["id"].as_u64();
        self.inner.sent.lock().expect("sent lock").push(message);
        if let Some(id) = id {
            let reply = self.inner.replies.lock().expect("replies lock").remove(&id);
            if let Some(reply) = reply {
                self.inner
                    .inbound_tx
                    .send(reply)
                    .map_err(|_| sheeps_herdr::HerdrError::Transport("script ended".into()))?;
            }
        }
        Ok(())
    }

    async fn recv(&self) -> Result<Value, sheeps_herdr::HerdrError> {
        self.inner
            .inbound
            .lock()
            .await
            .recv()
            .await
            .ok_or_else(|| sheeps_herdr::HerdrError::Transport("script ended".into()))
    }

    async fn close(&self) -> Result<(), sheeps_herdr::HerdrError> {
        Ok(())
    }
}

fn ownership() -> RunOwnership {
    RunOwnership {
        herd_id: "herd-contract".into(),
        bot_id: "01ARZ3NDEKTSV4RRFFQ69G5FAV".into(),
        run_id: "01ARZ3NDEKTSV4RRFFQ69G5FAW".into(),
        attempt: 1,
        spawn_id: "01ARZ3NDEKTSV4RRFFQ69G5FAX".into(),
    }
}

fn transport_with_fixture() -> ScriptedTransport {
    ScriptedTransport::from_fixture("contract.jsonl")
}

fn config() -> HerdrConfig {
    HerdrConfig {
        session: Some("sheeps-contract".into()),
        request_timeout: Duration::from_secs(2),
        ..HerdrConfig::default()
    }
}

#[tokio::test]
async fn offline_contract_negotiates_hello_machines_spawn_get_list_send_read_wait_label_keep_interrupt_kill()
 {
    let transport = transport_with_fixture();
    let transport_ref: Arc<dyn Transport> = Arc::new(transport.clone());
    let client = HerdrClient::connect_with(config(), transport_ref)
        .await
        .expect("handshake with fixture");

    let caps = client.connect().await.expect("valid capabilities");
    assert_eq!(caps.core_id(), "core-contract");
    assert_eq!(caps.core_version, "0.1.22");
    assert_eq!(caps.protocol_generation, 1);
    assert!(caps.supports_method("terminal.run"));
    assert!(caps.supports_feature("future-feature"));

    let owner = ownership();
    let labels = owner.labels().unwrap();
    let spawn = SpawnRequest {
        argv: vec![
            "/usr/bin/contract-agent".into(),
            "--task".into(),
            "fixed".into(),
        ],
        cwd: Some("/workspace".into()),
        environment: BTreeMap::new(),
        labels,
        parent: None,
        keep: false,
        size: Default::default(),
        machine_id: None,
        name: Some("contract-name".into()),
        outlive_parent: false,
    };
    let terminal = client.spawn(spawn).await.expect("valid spawn");
    assert_eq!(terminal.core_id, "core-contract");
    assert_eq!(terminal.terminal_id, "t7");

    let record = client.get(&terminal).await.expect("valid terminal.get");
    assert_eq!(record.turn, 1);
    assert_eq!(
        record.status.as_ref().unwrap().state,
        TerminalStatus::Working
    );
    assert!(record.reported);

    let snapshot = client
        .list(TerminalFilter::sheeps("herd-contract"))
        .await
        .expect("valid terminal.list");
    assert_eq!(snapshot.terminals.len(), 1);
    assert!(snapshot.machine_aliases().is_empty());

    let sent = client
        .send(SendRequest {
            terminal: terminal.clone(),
            text: "continue the task".into(),
            caller: Some("sheeps-contract".into()),
            if_status: Some(TerminalStatus::Working),
        })
        .await
        .expect("valid terminal.send");
    assert_eq!(sent.turn, 2);
    assert_eq!(sent.started, Some(true));

    let read = client
        .read(ReadRequest::screen(terminal.clone()))
        .await
        .expect("valid terminal.read");
    assert!(!read.complete);
    assert_eq!(read.how, "screen");
    assert_eq!(read.why.as_deref(), Some("working"));

    let waited = client
        .wait(WaitRequest::for_turn(
            terminal.clone(),
            "sheeps-contract".into(),
            2,
        ))
        .await
        .expect("valid terminal.wait");
    assert!(waited.ended);
    assert_eq!(waited.reason, "status");
    assert_eq!(waited.turn, 2);

    let labeled = client
        .set_labels(
            &terminal,
            LabelPatch::from(BTreeMap::from([("phase".into(), "review".into())])),
        )
        .await
        .expect("valid terminal.label");
    assert_eq!(
        labeled.labels.get("phase").map(String::as_str),
        Some("review")
    );

    let kept = client
        .set_keep(&terminal, true)
        .await
        .expect("valid terminal.keep");
    assert!(kept.keep);

    let interrupted = client
        .interrupt(&terminal, Duration::from_secs(1))
        .await
        .expect("valid terminal.interrupt");
    assert_eq!(interrupted.key, "esc");

    let killed = client.kill(&terminal).await.expect("valid terminal.kill");
    assert_eq!(killed.state, TerminalState::Finished);
    assert_eq!(killed.reason.as_deref(), Some("killed"));
    assert_eq!(killed.signal, Some(15));

    let sent = transport.sent();
    let methods: Vec<_> = sent
        .iter()
        .map(|request| request["method"].as_str().expect("method").to_owned())
        .collect();
    assert_eq!(
        methods,
        vec![
            "hello",
            "machine.list",
            "terminal.run",
            "terminal.get",
            "terminal.list",
            "terminal.send",
            "terminal.read",
            "terminal.wait",
            "terminal.get",
            "terminal.label",
            "terminal.get",
            "terminal.keep",
            "terminal.get",
            "terminal.interrupt",
            "terminal.get",
            "terminal.kill"
        ]
    );
    assert_eq!(sent[0]["params"]["generation"], 1);
    assert_eq!(sent[0]["params"]["framed"], false);
    assert_eq!(sent[2]["method"], "terminal.run");
    assert_eq!(sent[2]["params"]["no_parent"], true);
    assert_eq!(
        sent[2]["params"]["labels"][sheeps_herdr::RUN_LABEL],
        owner.run_id
    );
    assert_eq!(sent[2]["params"]["size"], json!({"cols": 120, "rows": 40}));
}

#[test]
fn openrpc_fixtures_pin_version_and_required_methods() {
    let hc = std::fs::read_to_string(fixture_path("hc.openrpc.json")).expect("current schema");
    let released =
        std::fs::read_to_string(fixture_path("released.openrpc.json")).expect("schema released");
    assert_eq!(
        hc, released,
        "tag 0.1.22 has not yet broken the released API"
    );

    let schema: Value = serde_json::from_str(&hc).unwrap();
    assert_eq!(schema["info"]["title"], "herdr-core");
    assert_eq!(schema["info"]["version"], "0.1.22");
    let methods: Vec<&str> = schema["methods"]
        .as_array()
        .unwrap()
        .iter()
        .map(|method| method["name"].as_str().expect("method name"))
        .collect();
    for required in [
        "hello",
        "terminal.run",
        "terminal.get",
        "terminal.list",
        "terminal.send",
        "terminal.read",
        "terminal.wait",
        "terminal.interrupt",
        "terminal.kill",
        "terminal.label",
        "events.subscribe",
    ] {
        assert!(
            methods.contains(&required),
            "required method missing: {required}"
        );
    }
    assert!(
        methods.len() >= 36,
        "API 0.1.22 expected at least 36 methods"
    );
}

#[test]
fn event_fixtures_feed_the_reducer_without_losing_events() {
    let mut cache = EventReducer::new("core-contract", EventFilter::sheeps("herd-contract"));
    cache.replace_snapshot(1, 40, vec![]).unwrap();

    let lines = fixture_lines("contract.jsonl");
    for line in lines.iter().skip(16) {
        match line["method"].as_str() {
            Some("event") => {
                let event =
                    event_from_wire(line["params"].clone(), "core-contract", &BTreeMap::new())
                        .unwrap();
                assert_eq!(
                    cache.apply(event).expect("valid event"),
                    ApplyOutcome::Changed
                );
            }
            Some("heartbeat") => {
                assert_eq!(line["params"]["seq"], 42);
            }
            Some("missed") => {
                assert_eq!(line["params"]["seq"], 50);
                assert_eq!(line["params"]["terminals"].as_array().unwrap().len(), 1);
            }
            other => panic!("unexpected notification in the fixture: {other:?}"),
        }
    }

    let created = cache
        .get(&TerminalRef::local("core-contract", "t7"))
        .expect("created entered the cache");
    assert_eq!(
        created.status.as_ref().unwrap().state,
        TerminalStatus::Blocked
    );
    assert_eq!(
        created.status.as_ref().unwrap().kind,
        Some(BlockedKind::Question)
    );
}
