//! Contract and unit tests for Wave 1 `sheeps-herdr` deliverables:
//! - `HerdrPort::resize` and `HerdrPort::send_raw` over mock `hc` JSON-RPC
//! - `HerdrCoreRuntimePort` implementing `sheeps_core::ports::RuntimePort`
//! - `HerdrChatAdapter` manifest loading/SHA-256 hash/minimal degradation,
//!   `events.subscribe` cursor & `Missed`/`events_lost` gap handling,
//!   `core_id` reporting, and capability-aware `tokens`/`cost`/`context` metrics.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use sheeps_core::chat::{
    AdapterErrorClass, AdapterHealth, ApprovalMode, Capabilities, ChatAdapter, InterruptMode,
    Manifest, StreamMode, TurnEndMode,
};
use sheeps_core::ids::{AttemptId, BotId, RunId};
use sheeps_core::model::IdempotencyKey;
use sheeps_core::ports::{
    BlockedReason, RuntimePort, RuntimeStatus, SpawnRequest as CoreSpawnRequest,
};
use sheeps_herdr::capabilities::REQUIRED_METHODS;
use sheeps_herdr::chat::{
    ChatAdapterConfig, EventPollOutcome, HerdrChatAdapter, load_manifest_from_path,
    load_manifest_from_str, parse_metrics,
};
use sheeps_herdr::events::{EventEnvelope, EventUpdate, HerdrEvent, SnapshotCause};
use sheeps_herdr::model::{
    BlockedKind, EventFilter, ProgramStatus, TerminalRecord, TerminalRef, TerminalState,
    TerminalStatus,
};
use sheeps_herdr::transport::Transport;
use sheeps_herdr::{
    EventSubscription, HerdrClient, HerdrConfig, HerdrCoreRuntimePort, HerdrError, HerdrPort,
    PROTOCOL_GENERATION, SUPPORTED_CORE_VERSION,
};
use tokio::sync::{Mutex, mpsc};
use ulid::Ulid;

type HandlerFn = Arc<dyn Fn(u64, &str, &Value) -> Value + Send + Sync>;

#[derive(Clone)]
struct MockHcTransport {
    sent: Arc<StdMutex<Vec<Value>>>,
    inbound_tx: mpsc::UnboundedSender<Value>,
    inbound_rx: Arc<Mutex<mpsc::UnboundedReceiver<Value>>>,
    responder: HandlerFn,
}

impl std::fmt::Debug for MockHcTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MockHcTransport")
            .field("sent", &self.sent)
            .finish_non_exhaustive()
    }
}

impl MockHcTransport {
    fn new(responder: impl Fn(u64, &str, &Value) -> Value + Send + Sync + 'static) -> Self {
        let (inbound_tx, inbound_rx) = mpsc::unbounded_channel();
        Self {
            sent: Arc::new(StdMutex::new(Vec::new())),
            inbound_tx,
            inbound_rx: Arc::new(Mutex::new(inbound_rx)),
            responder: Arc::new(responder),
        }
    }

    fn sent(&self) -> Vec<Value> {
        self.sent.lock().expect("sent lock").clone()
    }
}

#[async_trait]
impl Transport for MockHcTransport {
    async fn send(&self, message: Value) -> Result<(), HerdrError> {
        let id = message["id"].as_u64();
        let method = message["method"].as_str().unwrap_or_default().to_owned();
        let params = message["params"].clone();
        self.sent.lock().expect("sent lock").push(message);
        if let Some(id) = id {
            let reply = (self.responder)(id, &method, &params);
            self.inbound_tx
                .send(reply)
                .map_err(|_| HerdrError::Transport("mock hc closed".into()))?;
        }
        Ok(())
    }

    async fn recv(&self) -> Result<Value, HerdrError> {
        self.inbound_rx
            .lock()
            .await
            .recv()
            .await
            .ok_or_else(|| HerdrError::Transport("EOF".into()))
    }

    async fn close(&self) -> Result<(), HerdrError> {
        Ok(())
    }
}

fn hello_reply(id: u64, core_id: &str, extra_methods: &[&str]) -> Value {
    let mut methods: Vec<&str> = REQUIRED_METHODS.to_vec();
    methods.extend_from_slice(extra_methods);
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": {
            "generation": PROTOCOL_GENERATION,
            "version": SUPPORTED_CORE_VERSION,
            "core": { "id": core_id, "name": "mock-host" },
            "framed": false,
            "methods": methods,
            "features": []
        }
    })
}

fn terminal_wire(
    address: &str,
    state: &str,
    status: Option<Value>,
    exit_code: Option<i32>,
    labels: Value,
) -> Value {
    json!({
        "address": address,
        "labels": labels,
        "argv": ["claude"],
        "cwd": "/repo",
        "state": state,
        "created_ms": 1,
        "screen": "",
        "cols": 120,
        "rows": 40,
        "status": status,
        "records": {},
        "reported": true,
        "turn": 1,
        "exit_code": exit_code,
        "keep": false
    })
}

#[tokio::test]
async fn client_resize_and_send_raw_over_mock_hc() {
    let transport = MockHcTransport::new(|id, method, _params| match method {
        "hello" => hello_reply(id, "core-mock", &["terminal.resize"]),
        "terminal.resize" => json!({"jsonrpc": "2.0", "id": id, "result": {}}),
        "terminal.send" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": { "turn": 2, "status": "working", "started": true }
        }),
        other => panic!("unexpected RPC method: {other}"),
    });

    let client = HerdrClient::connect_with(HerdrConfig::default(), Arc::new(transport.clone()))
        .await
        .expect("connect");
    let terminal = TerminalRef::local("core-mock", "t7");

    client
        .resize(&terminal, 48, 160)
        .await
        .expect("resize succeeds");

    // SGR mouse press sequence + trailing newline must NOT be mangled or trimmed.
    let raw_mouse = b"\x1b[<0;12;34M\n";
    client
        .send_raw(&terminal, raw_mouse)
        .await
        .expect("send_raw succeeds");

    // Empty slice is a no-op.
    client.send_raw(&terminal, b"").await.expect("empty noop");

    // Zero dimensions and invalid UTF-8 are rejected locally.
    assert!(matches!(
        client.resize(&terminal, 0, 80).await,
        Err(HerdrError::InvalidParams(_))
    ));
    assert!(matches!(
        client.send_raw(&terminal, &[0xff, 0xfe]).await,
        Err(HerdrError::InvalidParams(_))
    ));

    let sent = transport.sent();
    let resize_req = sent
        .iter()
        .find(|m| m["method"] == "terminal.resize")
        .expect("resize RPC sent");
    assert_eq!(resize_req["params"]["terminal"], "t7");
    assert_eq!(resize_req["params"]["rows"], 48);
    assert_eq!(resize_req["params"]["cols"], 160);

    let send_reqs: Vec<&Value> = sent
        .iter()
        .filter(|m| m["method"] == "terminal.send")
        .collect();
    assert_eq!(send_reqs.len(), 1);
    assert_eq!(send_reqs[0]["params"]["terminal"], "t7");
    assert_eq!(send_reqs[0]["params"]["text"], "\x1b[<0;12;34M\n");
}

#[tokio::test]
async fn client_resize_requires_capability() {
    let transport = MockHcTransport::new(|id, method, _params| match method {
        "hello" => hello_reply(id, "core-mock", &[]),
        other => panic!("unexpected RPC method: {other}"),
    });
    let client = HerdrClient::connect_with(HerdrConfig::default(), Arc::new(transport))
        .await
        .expect("connect");
    let terminal = TerminalRef::local("core-mock", "t7");
    assert!(matches!(
        client.resize(&terminal, 24, 80).await,
        Err(HerdrError::MissingCapability(m)) if m == "terminal.resize"
    ));
}

#[tokio::test]
async fn runtime_port_lifecycle_over_mock_hc() {
    let status_seq = Arc::new(StdMutex::new(0_usize));
    let status_seq_clone = Arc::clone(&status_seq);
    let stored_labels = Arc::new(StdMutex::new(json!({ "sheeps": "true" })));
    let stored_labels_clone = Arc::clone(&stored_labels);
    let transport = MockHcTransport::new(move |id, method, params| match method {
        "hello" => hello_reply(id, "core-prod", &[]),
        "terminal.run" => {
            let labels = params["labels"].clone();
            *stored_labels_clone.lock().unwrap() = labels.clone();
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": terminal_wire(
                    "t42",
                    "live",
                    Some(json!({"state": "working"})),
                    None,
                    labels,
                )
            })
        }
        "terminal.send" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": { "turn": 1, "status": "working", "started": true }
        }),
        "terminal.get" => {
            let labels = stored_labels_clone.lock().unwrap().clone();
            let mut seq = status_seq_clone.lock().unwrap();
            *seq += 1;
            let result = match *seq {
                1 => terminal_wire(
                    "t42",
                    "live",
                    Some(json!({"state": "working"})),
                    None,
                    labels,
                ),
                2 => terminal_wire(
                    "t42",
                    "live",
                    Some(json!({"state": "blocked", "kind": "question"})),
                    None,
                    labels,
                ),
                3 => terminal_wire("t42", "live", Some(json!({"state": "done"})), None, labels),
                _ => terminal_wire("t42", "finished", None, Some(0), labels),
            };
            json!({ "jsonrpc": "2.0", "id": id, "result": result })
        }
        "terminal.list" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": { "terminals": [], "hidden_finished": 0, "machines": [] }
        }),
        "terminal.interrupt" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": { "key": "ctrl+c", "outcome": "stopped" }
        }),
        other => panic!("unexpected RPC method: {other}"),
    });

    let client = Arc::new(
        HerdrClient::connect_with(HerdrConfig::default(), Arc::new(transport.clone()))
            .await
            .expect("connect"),
    );

    let (run_id, sent) = tokio::task::spawn_blocking(move || {
        let runtime_port = HerdrCoreRuntimePort::new(client).expect("runtime port");

        let run_id = RunId::from_ulid(Ulid::from_parts(10, 1));
        let attempt_id = AttemptId::from_ulid(Ulid::from_parts(10, 2));
        let bot_id = BotId::from_ulid(Ulid::from_parts(10, 3));
        let spawn_req = CoreSpawnRequest::new(
            run_id,
            attempt_id,
            bot_id,
            vec!["claude".into(), "--print".into()],
            PathBuf::from("/repo"),
            IdempotencyKey::new("idem-1").unwrap(),
        )
        .unwrap();

        let terminal = runtime_port.spawn(spawn_req).expect("spawn");
        assert_eq!(terminal.terminal_id, "t42");
        assert_eq!(runtime_port.core_id().as_deref(), Some("core-prod"));

        runtime_port.send(&terminal, "hello sheep").expect("send");

        assert_eq!(
            runtime_port.observe(&terminal).unwrap().status,
            RuntimeStatus::Working
        );
        assert_eq!(
            runtime_port.observe(&terminal).unwrap().status,
            RuntimeStatus::Blocked(BlockedReason::Question)
        );
        assert_eq!(
            runtime_port.observe(&terminal).unwrap().status,
            RuntimeStatus::Done
        );
        assert_eq!(
            runtime_port.observe(&terminal).unwrap().status,
            RuntimeStatus::Exited { code: 0 }
        );

        runtime_port.stop(&terminal).expect("stop");

        (run_id, transport.sent())
    })
    .await
    .expect("runtime port lifecycle task");

    let run_msg = sent
        .iter()
        .find(|m| m["method"] == "terminal.run")
        .expect("terminal.run");
    assert_eq!(run_msg["params"]["labels"]["sheeps"], "true");
    assert_eq!(
        run_msg["params"]["labels"]["sheeps.run_id"],
        run_id.to_string()
    );
}

#[test]
fn manifest_loading_sha256_hash_and_minimal_degrade() {
    // Absent manifest degrades cleanly to Manifest::minimal with SHA-256 hash.
    let missing = load_manifest_from_str("claude-code", None).expect("degrades cleanly");
    assert!(missing.degraded);
    assert_eq!(missing.manifest, Manifest::minimal("claude-code"));
    assert_eq!(
        missing.manifest_hash,
        Manifest::minimal("claude-code").hash().unwrap()
    );

    // Absent file path also degrades cleanly.
    let missing_file = load_manifest_from_path(
        "claude-code",
        Some(std::path::Path::new("/nonexistent/path/manifest.json")),
    )
    .expect("missing file degrades");
    assert!(missing_file.degraded);

    // Valid manifest preserves capabilities and computes deterministic SHA-256 hash.
    let manifest = Manifest {
        schema_version: 1,
        adapter_id: "claude-code".into(),
        adapter_version: "1.2.3".into(),
        core_generation: PROTOCOL_GENERATION,
        capabilities: Capabilities {
            stream: StreamMode::Chunked,
            turn_end: TurnEndMode::Status,
            steer: false,
            steer_protocol: String::new(),
            interrupt: InterruptMode::Signal,
            tokens: true,
            cost: true,
            context: true,
            approvals: ApprovalMode::Sheeps,
            artifacts: vec!["log".into()],
            actions: Vec::new(),
        },
    };
    let json = serde_json::to_string(&manifest).unwrap();
    let loaded = load_manifest_from_str("claude-code", Some(&json)).expect("valid manifest");
    assert!(!loaded.degraded);
    assert_eq!(loaded.manifest, manifest);
    assert_eq!(loaded.manifest_hash, manifest.hash().unwrap());

    // Incompatible core_generation fails with Incompatible.
    let mut bad_gen = manifest;
    bad_gen.core_generation = PROTOCOL_GENERATION + 1;
    let err = load_manifest_from_str(
        "claude-code",
        Some(&serde_json::to_string(&bad_gen).unwrap()),
    )
    .unwrap_err();
    assert_eq!(err.class, AdapterErrorClass::Incompatible);
}

struct MockChatPort {
    core_id: StdMutex<String>,
    events_tx: StdMutex<Option<mpsc::Sender<EventUpdate>>>,
}

#[async_trait]
impl HerdrPort for MockChatPort {
    async fn connect(&self) -> Result<sheeps_herdr::HerdrCapabilities, HerdrError> {
        let mut caps = sheeps_herdr::HerdrCapabilities::default();
        caps.core.id = self.core_id.lock().unwrap().clone();
        Ok(caps)
    }

    async fn spawn(&self, _request: sheeps_herdr::SpawnRequest) -> Result<TerminalRef, HerdrError> {
        unimplemented!()
    }

    async fn get(&self, _terminal: &TerminalRef) -> Result<TerminalRecord, HerdrError> {
        unimplemented!()
    }

    async fn list(
        &self,
        _filter: sheeps_herdr::TerminalFilter,
    ) -> Result<sheeps_herdr::TerminalSnapshot, HerdrError> {
        unimplemented!()
    }

    async fn send(
        &self,
        _request: sheeps_herdr::SendRequest,
    ) -> Result<sheeps_herdr::SendOutcome, HerdrError> {
        unimplemented!()
    }

    async fn read(
        &self,
        _request: sheeps_herdr::ReadRequest,
    ) -> Result<sheeps_herdr::TerminalRead, HerdrError> {
        unimplemented!()
    }

    async fn wait(
        &self,
        _request: sheeps_herdr::WaitRequest,
    ) -> Result<sheeps_herdr::WaitOutcome, HerdrError> {
        unimplemented!()
    }

    async fn set_labels(
        &self,
        _terminal: &TerminalRef,
        _labels: sheeps_herdr::LabelPatch,
    ) -> Result<TerminalRecord, HerdrError> {
        unimplemented!()
    }

    async fn set_keep(
        &self,
        _terminal: &TerminalRef,
        _keep: bool,
    ) -> Result<TerminalRecord, HerdrError> {
        unimplemented!()
    }

    async fn interrupt(
        &self,
        _terminal: &TerminalRef,
        _timeout: Duration,
    ) -> Result<sheeps_herdr::InterruptOutcome, HerdrError> {
        unimplemented!()
    }

    async fn kill(&self, _terminal: &TerminalRef) -> Result<TerminalRecord, HerdrError> {
        unimplemented!()
    }

    async fn cancel_tree(
        &self,
        _root: &TerminalRef,
        _policy: sheeps_herdr::CancelPolicy,
    ) -> Result<sheeps_herdr::CancelOutcome, HerdrError> {
        unimplemented!()
    }

    async fn subscribe(&self, _filter: EventFilter) -> Result<EventSubscription, HerdrError> {
        let (tx, sub) = EventSubscription::in_memory(16);
        *self.events_tx.lock().unwrap() = Some(tx);
        Ok(sub)
    }

    fn attach_plan(
        &self,
        _terminal: &TerminalRef,
        _mode: sheeps_herdr::AttachMode,
    ) -> Result<sheeps_herdr::AttachPlan, HerdrError> {
        unimplemented!()
    }
}

#[test]
fn chat_adapter_cursor_gap_and_core_id_reporting() {
    let port = Arc::new(MockChatPort {
        core_id: StdMutex::new("core-a".into()),
        events_tx: StdMutex::new(None),
    });
    let loaded = load_manifest_from_str("fake", None).unwrap();
    let config = ChatAdapterConfig::from_loaded("herd-1", loaded);
    let mut adapter = HerdrChatAdapter::new(port.clone(), config).unwrap();
    assert!(adapter.is_limited_adapter());
    assert!(adapter.manifest_hash().is_some());

    // Initial health reports core_id = "core-a".
    assert_eq!(
        adapter.health(),
        AdapterHealth::Ready {
            core_id: "core-a".into()
        }
    );
    assert_eq!(adapter.core_id(), Some("core-a"));
    assert_eq!(adapter.take_core_id_changed(), None);

    // Core restart changes core_id to "core-b".
    *port.core_id.lock().unwrap() = "core-b".into();
    assert_eq!(
        adapter.health(),
        AdapterHealth::Ready {
            core_id: "core-b".into()
        }
    );
    assert_eq!(
        adapter.take_core_id_changed(),
        Some(("core-a".into(), "core-b".into()))
    );

    // Subscribe and test cursor tracking + Missed (events_lost) + seq_gap.
    adapter
        .subscribe_events(EventFilter::sheeps("herd-1"))
        .unwrap();
    let tx = port.events_tx.lock().unwrap().clone().unwrap();
    tx.try_send(EventUpdate::Snapshot {
        epoch: 1,
        seq: 10,
        cause: SnapshotCause::Initial,
        terminals: Vec::new(),
    })
    .unwrap();
    tx.try_send(EventUpdate::Event {
        epoch: 1,
        event: EventEnvelope {
            seq: 11,
            terminal: Some(TerminalRef::local("core-b", "t1")),
            event: HerdrEvent::Title { title: "ok".into() },
        },
    })
    .unwrap();
    // Gap: jumps from 11 -> 14.
    tx.try_send(EventUpdate::Event {
        epoch: 1,
        event: EventEnvelope {
            seq: 14,
            terminal: Some(TerminalRef::local("core-b", "t1")),
            event: HerdrEvent::Title {
                title: "gap".into(),
            },
        },
    })
    .unwrap();
    // Missed snapshot (`events_lost`).
    tx.try_send(EventUpdate::Snapshot {
        epoch: 1,
        seq: 20,
        cause: SnapshotCause::Missed,
        terminals: Vec::new(),
    })
    .unwrap();

    let outcomes = adapter.poll_event_updates();
    assert_eq!(adapter.event_cursor().epoch, 1);
    assert_eq!(adapter.event_cursor().seq, 20);
    assert!(outcomes.contains(&EventPollOutcome::Applied { seq: 11 }));
    assert!(outcomes.contains(&EventPollOutcome::GapDetected {
        reason: "seq_gap".into(),
        expected_seq: 12,
        observed_seq: Some(14),
    }));
    assert!(outcomes.contains(&EventPollOutcome::GapDetected {
        reason: "events_lost".into(),
        expected_seq: 15,
        observed_seq: Some(20),
    }));
}

#[test]
fn capability_aware_metrics_parsing() {
    let mut record = TerminalRecord {
        terminal: TerminalRef::local("core-1", "t1"),
        state: TerminalState::Live,
        state_word: "live".into(),
        status: Some(ProgramStatus {
            state: TerminalStatus::Working,
            word: "working".into(),
            kind: Some(BlockedKind::Unknown),
            msg: Some("tokens=1500 cost=0.045 context=8192/128000".into()),
            app: Some("claude".into()),
            progress: None,
            title: None,
        }),
        records: BTreeMap::new(),
        reported: true,
        turn: 1,
        parent: None,
        labels: BTreeMap::new(),
        name: None,
        title: "claude".into(),
        reason: None,
        exit_code: None,
        signal: None,
        pid: None,
        foreground: None,
        keep: false,
        cols: 120,
        rows: 40,
        created_ms: 1,
        finished_ms: None,
        status_ms: None,
        screen: String::new(),
        argv: vec!["claude".into()],
        cwd: "/repo".into(),
    };

    // Minimal manifest has tokens=false, cost=false, context=false -> nothing parsed.
    let minimal = Manifest::minimal("opaque");
    let empty = parse_metrics(&minimal, &record);
    assert_eq!(empty.tokens, None);
    assert_eq!(empty.cost_usd, None);
    assert_eq!(empty.context_used, None);
    assert_eq!(empty.context_limit, None);

    // Enabled capabilities parse all 3 fields.
    let mut capable = minimal;
    capable.capabilities.tokens = true;
    capable.capabilities.cost = true;
    capable.capabilities.context = true;
    let parsed = parse_metrics(&capable, &record);
    assert_eq!(parsed.tokens, Some(1500));
    assert_eq!(parsed.cost_usd, Some(0.045));
    assert_eq!(parsed.context_used, Some(8192));
    assert_eq!(parsed.context_limit, Some(128000));

    // JSON payload in OSC 7501 `metrics` record also works.
    record.status.as_mut().unwrap().msg = None;
    record.records.insert(
        "metrics".into(),
        ProgramStatus {
            state: TerminalStatus::Working,
            word: "working".into(),
            kind: None,
            msg: Some(r#"{"tokens": 4200, "cost_usd": 0.12, "context_used": 10000, "context_limit": 200000}"#.into()),
            app: None,
            progress: None,
            title: None,
        },
    );
    let json_parsed = parse_metrics(&capable, &record);
    assert_eq!(json_parsed.tokens, Some(4200));
    assert_eq!(json_parsed.cost_usd, Some(0.12));
    assert_eq!(json_parsed.context_used, Some(10000));
    assert_eq!(json_parsed.context_limit, Some(200000));
}
