mod common;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use common::{TOKEN, TS, open_store};
use sheeps_core::DomainResult;
use sheeps_core::ports::runtime::{RuntimeObservation, RuntimeStatus};
use sheeps_core::ports::{IdGenerator, RuntimePort, SpawnRequest, TerminalRef, UlidIdGenerator};
use sheeps_server::auth::{ApiToken, Scope, TokenRegistry};
use sheeps_server::automation::AutomationRegistry;
use sheeps_server::hooks::HookRegistry;
use sheeps_server::runtime::{
    Fence, RuntimePortInvoker, SheepRegistry, SheepSpec, StoreCoordinator,
};
use sheeps_server::server::{ListenerPolicy, ServerConfig, ServerState};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

const CONTROL_TOKEN: &str = "tok_control_secret";
const READ_ONLY_TOKEN: &str = "tok_read_secret";

#[derive(Debug)]
struct ScriptedRuntime {
    status: Mutex<RuntimeStatus>,
    spawns: Mutex<Vec<SpawnRequest>>,
    sends: Mutex<Vec<(String, String)>>,
    stops: Mutex<Vec<String>>,
}

impl ScriptedRuntime {
    fn new(initial: RuntimeStatus) -> Self {
        Self {
            status: Mutex::new(initial),
            spawns: Mutex::new(Vec::new()),
            sends: Mutex::new(Vec::new()),
            stops: Mutex::new(Vec::new()),
        }
    }

    fn set_status(&self, status: RuntimeStatus) {
        *self.status.lock().expect("lock") = status;
    }

    fn spawns(&self) -> Vec<SpawnRequest> {
        self.spawns.lock().expect("lock").clone()
    }

    fn sends(&self) -> Vec<(String, String)> {
        self.sends.lock().expect("lock").clone()
    }
}

impl RuntimePort for ScriptedRuntime {
    fn spawn(&self, request: SpawnRequest) -> DomainResult<TerminalRef> {
        let idx = {
            let mut spawns = self.spawns.lock().expect("lock");
            spawns.push(request);
            spawns.len()
        };
        TerminalRef::new(format!("term_scripted_{idx}"), None)
    }

    fn send(&self, terminal: &TerminalRef, input: &str) -> DomainResult<()> {
        self.sends
            .lock()
            .expect("lock")
            .push((terminal.terminal_id.clone(), input.to_owned()));
        Ok(())
    }

    fn observe(&self, _terminal: &TerminalRef) -> DomainResult<RuntimeObservation> {
        Ok(RuntimeObservation::new(
            self.status.lock().expect("lock").clone(),
        ))
    }

    fn stop(&self, terminal: &TerminalRef) -> DomainResult<()> {
        self.stops
            .lock()
            .expect("lock")
            .push(terminal.terminal_id.clone());
        Ok(())
    }
}

#[derive(Clone, Debug)]
struct SharedRuntime(Arc<ScriptedRuntime>);

impl RuntimePort for SharedRuntime {
    fn spawn(&self, request: SpawnRequest) -> DomainResult<TerminalRef> {
        self.0.spawn(request)
    }

    fn send(&self, terminal: &TerminalRef, input: &str) -> DomainResult<()> {
        self.0.send(terminal, input)
    }

    fn observe(&self, terminal: &TerminalRef) -> DomainResult<RuntimeObservation> {
        self.0.observe(terminal)
    }

    fn stop(&self, terminal: &TerminalRef) -> DomainResult<()> {
        self.0.stop(terminal)
    }
}

fn seed_bot(state: &ServerState, name: &str, fence: sheeps_core::policy::Fence) {
    let mut ids = UlidIdGenerator;
    let bot_id = ids.bot_id().unwrap();
    let bot = sheeps_core::model::Bot::new(
        bot_id,
        name.into(),
        sheeps_core::model::HumanId::new("user-1").unwrap(),
        "review the push".into(),
        sheeps_core::model::ProviderConfig::new(
            "generic".into(),
            vec!["provider".into(), "--model".into(), "small".into()],
            "small".into(),
        )
        .unwrap(),
        PathBuf::from("/tmp/pasture"),
        sheeps_core::policy::PolicySnapshot::new(
            sheeps_core::policy::PolicyVersion::new(1),
            fence,
            std::collections::BTreeSet::new(),
        ),
        sheeps_core::model::RunLimits::default(),
        sheeps_core::time::Timestamp::from_millis((TS * 1_000) as u64),
    )
    .unwrap();
    state
        .with_store(|store| {
            use sheeps_core::ports::StorePort;
            let mut port = sheeps_store::DomainStore::new(store.connection_mut());
            let mut tx = port.transaction().unwrap();
            tx.save_bot(&bot).unwrap();
            tx.commit().unwrap();
        })
        .unwrap();
}

fn build_state(config: ServerConfig) -> Arc<ServerState> {
    let mut tokens = TokenRegistry::new();
    tokens.add(ApiToken::new(
        "ci",
        TOKEN,
        "ws",
        vec![Scope::Read, Scope::RunCreate],
    ));
    tokens.add(ApiToken::new(
        "ctrl",
        CONTROL_TOKEN,
        "ws",
        vec![Scope::Read, Scope::RunCreate, Scope::RunControl],
    ));
    tokens.add(ApiToken::new(
        "reader",
        READ_ONLY_TOKEN,
        "ws",
        vec![Scope::Read],
    ));
    let mut sheep = SheepRegistry::new();
    sheep
        .add(
            SheepSpec::new(
                "reviewer",
                "ws",
                vec!["provider".into(), "--model".into(), "small".into()],
                PathBuf::from("/tmp/pasture"),
                Fence::Read,
            )
            .unwrap(),
        )
        .unwrap();
    sheep
        .add(
            SheepSpec::new(
                "deployer",
                "ws",
                vec!["provider".into(), "--deploy".into()],
                PathBuf::from("/tmp/pasture"),
                Fence::Act,
            )
            .unwrap(),
        )
        .unwrap();

    let state = Arc::new(ServerState::new(
        open_store(),
        HookRegistry::new(),
        tokens,
        AutomationRegistry::new(),
        sheep,
        config,
    ));
    seed_bot(&state, "reviewer", sheeps_core::policy::Fence::Read);
    seed_bot(&state, "deployer", sheeps_core::policy::Fence::Act);
    state
}

async fn start_server(
    state: Arc<ServerState>,
) -> (
    std::net::SocketAddr,
    tokio::sync::oneshot::Sender<()>,
    tokio::task::JoinHandle<()>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let handle = tokio::spawn(async move {
        let _ = sheeps_server::serve_with_shutdown(
            state,
            listener,
            ListenerPolicy::LoopbackOnly,
            async {
                let _ = rx.await;
            },
        )
        .await;
    });
    (address, tx, handle)
}

async fn exchange(address: std::net::SocketAddr, raw: &str) -> String {
    let mut stream = TcpStream::connect(address).await.unwrap();
    stream.write_all(raw.as_bytes()).await.unwrap();
    let mut buffer = Vec::new();
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        stream.read_to_end(&mut buffer),
    )
    .await
    .unwrap()
    .unwrap();
    String::from_utf8_lossy(&buffer).into_owned()
}

fn json_body(raw_response: &str) -> serde_json::Value {
    let (_, body) = raw_response.split_once("\r\n\r\n").unwrap();
    serde_json::from_str(body).unwrap()
}

fn post_runs_http(token: &str, key: Option<&str>, body: &str) -> String {
    let key_header = key
        .map(|k| format!("Idempotency-Key: {k}\r\n"))
        .unwrap_or_default();
    format!(
        "POST /v1/runs HTTP/1.1\r\nHost: test\r\n\
         Authorization: Bearer {token}\r\n\
         Content-Type: application/json\r\n\
         {key_header}\
         Content-Length: {len}\r\n\r\n{body}",
        len = body.len()
    )
}

#[tokio::test]
async fn post_runs_idempotency_get_readyz_and_cancel() {
    let state = build_state(ServerConfig::default());
    let (address, shutdown_tx, handle) = start_server(Arc::clone(&state)).await;

    // Missing Idempotency-Key -> 400 E_BAD_REQUEST.
    let missing_key = exchange(
        address,
        &post_runs_http(TOKEN, None, r#"{"sheep":"reviewer","task":"check diff"}"#),
    )
    .await;
    assert!(missing_key.starts_with("HTTP/1.1 400"), "{missing_key}");

    // Read-only token -> 403 E_SCOPE.
    let scope_denied = exchange(
        address,
        &post_runs_http(
            READ_ONLY_TOKEN,
            Some("run-key-0"),
            r#"{"sheep":"reviewer","task":"check diff"}"#,
        ),
    )
    .await;
    assert!(scope_denied.starts_with("HTTP/1.1 403"), "{scope_denied}");
    assert_eq!(json_body(&scope_denied)["error"]["code"], "E_SCOPE");

    // Valid POST /v1/runs -> 202 Accepted with run_id.
    let body = r#"{"sheep":"reviewer","task":"check diff"}"#;
    let created = exchange(address, &post_runs_http(TOKEN, Some("run-key-1"), body)).await;
    assert!(created.starts_with("HTTP/1.1 202 Accepted"), "{created}");
    let created_json = json_body(&created);
    let run_id = created_json["run_id"].as_str().unwrap().to_owned();
    assert_eq!(created_json["duplicate"], false);
    assert_eq!(created_json["state"], "queued");

    // Replay with same key & body -> 200 OK with same run_id.
    let replayed = exchange(address, &post_runs_http(TOKEN, Some("run-key-1"), body)).await;
    assert!(replayed.starts_with("HTTP/1.1 200 OK"), "{replayed}");
    let replayed_json = json_body(&replayed);
    assert_eq!(replayed_json["run_id"], run_id);
    assert_eq!(replayed_json["duplicate"], true);

    // Same key & different body -> 409 E_IDEMPOTENCY_CONFLICT.
    let conflict = exchange(
        address,
        &post_runs_http(
            TOKEN,
            Some("run-key-1"),
            r#"{"sheep":"reviewer","task":"different task"}"#,
        ),
    )
    .await;
    assert!(conflict.starts_with("HTTP/1.1 409 Conflict"), "{conflict}");
    assert_eq!(
        json_body(&conflict)["error"]["code"],
        "E_IDEMPOTENCY_CONFLICT"
    );

    // GET /v1/runs/{id} -> 200 OK.
    let fetched = exchange(
        address,
        &format!(
            "GET /v1/runs/{run_id} HTTP/1.1\r\nHost: test\r\n\
             Authorization: Bearer {READ_ONLY_TOKEN}\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    assert!(fetched.starts_with("HTTP/1.1 200 OK"), "{fetched}");
    let fetched_json = json_body(&fetched);
    assert_eq!(fetched_json["run_id"], run_id);
    assert_eq!(fetched_json["observed_state"], "queued");

    // POST /v1/runs/{id}/cancel without RunControl scope -> 403 E_SCOPE.
    let cancel_denied = exchange(
        address,
        &format!(
            "POST /v1/runs/{run_id}/cancel HTTP/1.1\r\nHost: test\r\n\
             Authorization: Bearer {TOKEN}\r\nIdempotency-Key: cancel-1\r\n\
             Content-Length: 0\r\n\r\n"
        ),
    )
    .await;
    assert!(cancel_denied.starts_with("HTTP/1.1 403"), "{cancel_denied}");

    // POST /v1/runs/{id}/cancel with RunControl scope -> 202 Accepted.
    let cancelled = exchange(
        address,
        &format!(
            "POST /v1/runs/{run_id}/cancel HTTP/1.1\r\nHost: test\r\n\
             Authorization: Bearer {CONTROL_TOKEN}\r\nIdempotency-Key: cancel-1\r\n\
             Content-Length: 0\r\n\r\n"
        ),
    )
    .await;
    assert!(
        cancelled.starts_with("HTTP/1.1 202 Accepted"),
        "{cancelled}"
    );
    assert_eq!(json_body(&cancelled)["state"], "cancelled");

    // GET /readyz -> 200 OK.
    let readyz = exchange(
        address,
        "GET /readyz HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(readyz.starts_with("HTTP/1.1 200 OK"), "{readyz}");

    let _ = shutdown_tx.send(());
    handle.await.unwrap();
}

#[tokio::test]
async fn worker_tick_runtime_port_invoker_and_reconciliation() {
    let state = build_state(ServerConfig::default());
    let (address, shutdown_tx, handle) = start_server(Arc::clone(&state)).await;

    let created = exchange(
        address,
        &post_runs_http(
            TOKEN,
            Some("run-exec-1"),
            r#"{"sheep":"reviewer","task":"inspect commit"}"#,
        ),
    )
    .await;
    assert!(created.starts_with("HTTP/1.1 202 Accepted"), "{created}");
    let run_id = json_body(&created)["run_id"].as_str().unwrap().to_owned();

    let runtime = Arc::new(ScriptedRuntime::new(RuntimeStatus::Working));
    let invoker = RuntimePortInvoker::new(
        SharedRuntime(Arc::clone(&runtime)),
        StoreCoordinator::new(&state),
    );

    // Tick 1: claims work item, prepares run, spawns terminal, sends task.
    let now = sheeps_server::store::now_ms();
    let report = state.tick(&invoker, now + 10).unwrap();
    assert_eq!(report.run_id.as_deref(), Some(run_id.as_str()));
    assert_eq!(runtime.spawns().len(), 1);
    assert_eq!(
        runtime.spawns()[0].argv,
        vec!["provider", "--model", "small"]
    );
    assert_eq!(runtime.sends().len(), 1);
    assert_eq!(runtime.sends()[0].1, "inspect commit");

    // Run is now observed as running.
    let running = exchange(
        address,
        &format!(
            "GET /v1/runs/{run_id} HTTP/1.1\r\nHost: test\r\n\
             Authorization: Bearer {TOKEN}\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    assert_eq!(json_body(&running)["observed_state"], "running");

    // Runtime transitions to Done -> next tick reconciles run to needs_review.
    runtime.set_status(RuntimeStatus::Done);
    let reconcile_tick = state.tick(&invoker, now + 20).unwrap();
    assert!(reconcile_tick.run_id.is_none());

    let after = exchange(
        address,
        &format!(
            "GET /v1/runs/{run_id} HTTP/1.1\r\nHost: test\r\n\
             Authorization: Bearer {TOKEN}\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    assert_eq!(json_body(&after)["observed_state"], "needs_review");

    let _ = shutdown_tx.send(());
    handle.await.unwrap();
}

#[tokio::test]
async fn approval_gate_rejects_bearer_403_and_runs_after_human_approval() {
    let config = ServerConfig {
        allow_local_approvals: true,
        ..ServerConfig::default()
    };
    let state = build_state(config);
    let (address, shutdown_tx, handle) = start_server(Arc::clone(&state)).await;

    // Fence::Act sheep requires human approval.
    let created = exchange(
        address,
        &post_runs_http(
            TOKEN,
            Some("run-act-1"),
            r#"{"sheep":"deployer","task":"deploy release"}"#,
        ),
    )
    .await;
    assert!(created.starts_with("HTTP/1.1 202 Accepted"), "{created}");

    let runtime = Arc::new(ScriptedRuntime::new(RuntimeStatus::Working));
    let invoker = RuntimePortInvoker::new(
        SharedRuntime(Arc::clone(&runtime)),
        StoreCoordinator::new(&state),
    );

    let gate_tick = state
        .tick(&invoker, sheeps_server::store::now_ms() + 10)
        .unwrap();
    assert!(gate_tick.blocked);
    let approval_id = gate_tick.approval_id.unwrap();
    assert!(runtime.spawns().is_empty());

    // Bearer token cannot decide approval -> 403 E_APPROVAL_HUMAN_ONLY.
    let token_attempt = exchange(
        address,
        &format!(
            "POST /v1/approvals/{approval_id}/decision HTTP/1.1\r\nHost: test\r\n\
             Authorization: Bearer {CONTROL_TOKEN}\r\n\
             Content-Type: application/json\r\n\
             Content-Length: 22\r\n\r\n{{\"decision\":\"approve\"}}"
        ),
    )
    .await;
    assert!(token_attempt.starts_with("HTTP/1.1 403"), "{token_attempt}");
    assert_eq!(
        json_body(&token_attempt)["error"]["code"],
        "E_APPROVAL_HUMAN_ONLY"
    );

    // Loopback human approves -> 200 OK.
    let human_approve = exchange(
        address,
        &format!(
            "POST /v1/approvals/{approval_id}/decision HTTP/1.1\r\nHost: test\r\n\
             Content-Type: application/json\r\nX-Sheeps-Actor: human:pastor\r\n\
             Content-Length: 22\r\n\r\n{{\"decision\":\"approve\"}}"
        ),
    )
    .await;
    assert!(
        human_approve.starts_with("HTTP/1.1 200 OK"),
        "{human_approve}"
    );

    // Next tick consumes approval and invokes RuntimePort.
    let run_tick = state
        .tick(&invoker, sheeps_server::store::now_ms() + 20)
        .unwrap();
    assert!(run_tick.run_id.is_some());
    assert_eq!(runtime.spawns().len(), 1);

    let _ = shutdown_tx.send(());
    handle.await.unwrap();
}

async fn connect_sse(
    address: std::net::SocketAddr,
    path: &str,
    last_event_id: Option<&str>,
) -> (String, BufReader<TcpStream>) {
    let mut stream = TcpStream::connect(address).await.unwrap();
    let last_id_header = last_event_id
        .map(|id| format!("Last-Event-ID: {id}\r\n"))
        .unwrap_or_default();
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: test\r\n\
         Authorization: Bearer {TOKEN}\r\n\
         Accept: text/event-stream\r\n\
         {last_id_header}\r\n"
    );
    stream.write_all(req.as_bytes()).await.unwrap();

    let mut reader = BufReader::new(stream);
    let mut head = String::new();
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).await.unwrap();
        assert!(n > 0, "unexpected EOF reading SSE headers: {head}");
        head.push_str(&line);
        if line == "\r\n" {
            break;
        }
    }
    (head, reader)
}

async fn read_sse_frame(reader: &mut BufReader<TcpStream>) -> String {
    let mut frame = String::new();
    loop {
        let mut line = String::new();
        let n = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            reader.read_line(&mut line),
        )
        .await
        .expect("SSE frame timeout")
        .unwrap();
        assert!(n > 0, "unexpected EOF in SSE stream: {frame}");
        if line == "\n" || line == "\r\n" {
            if !frame.trim().is_empty() {
                return frame;
            }
        } else {
            frame.push_str(&line);
        }
    }
}

#[tokio::test]
async fn sse_stream_resume_cursor_expired_and_slow_client() {
    let config = ServerConfig {
        sse_broadcast_capacity: 2,
        sse_retention_window: 3,
        ..ServerConfig::default()
    };
    let state = build_state(config);
    let (address, shutdown_tx, handle) = start_server(Arc::clone(&state)).await;

    // 1. Connect SSE stream on /v1/events/stream and receive live event.
    let (head, mut reader) = connect_sse(address, "/v1/events/stream", None).await;
    assert!(head.starts_with("HTTP/1.1 200 OK"), "{head}");
    assert!(head.contains("Content-Type: text/event-stream"), "{head}");

    let created = exchange(
        address,
        &post_runs_http(
            TOKEN,
            Some("sse-run-1"),
            r#"{"sheep":"reviewer","task":"stream me"}"#,
        ),
    )
    .await;
    let run_id = json_body(&created)["run_id"].as_str().unwrap().to_owned();

    let frame1 = read_sse_frame(&mut reader).await;
    assert!(frame1.contains("id: ws:1\n"), "{frame1}");
    assert!(frame1.contains("event: run.created\n"), "{frame1}");
    assert!(frame1.contains(&run_id), "{frame1}");

    // 2. Publish 2 more events for the run, then resume /v1/runs/{id}/events with Last-Event-ID: ws:1.
    state
        .publish_event(
            "ws",
            "run.progress",
            &run_id,
            &serde_json::json!({"step": 2}),
            TS * 1_000 + 2,
        )
        .unwrap();
    state
        .publish_event(
            "ws",
            "run.completed",
            &run_id,
            &serde_json::json!({"step": 3}),
            TS * 1_000 + 3,
        )
        .unwrap();
    drop(reader);

    let (run_head, mut run_reader) =
        connect_sse(address, &format!("/v1/runs/{run_id}/events"), Some("ws:1")).await;
    assert!(run_head.starts_with("HTTP/1.1 200 OK"), "{run_head}");
    let resumed_2 = read_sse_frame(&mut run_reader).await;
    let resumed_3 = read_sse_frame(&mut run_reader).await;
    assert!(resumed_2.contains("id: ws:2\n"), "{resumed_2}");
    assert!(resumed_2.contains("event: run.progress\n"), "{resumed_2}");
    assert!(resumed_3.contains("id: ws:3\n"), "{resumed_3}");
    assert!(resumed_3.contains("event: run.completed\n"), "{resumed_3}");
    drop(run_reader);

    // 3. Slow client test: connect a paused client (never reads) and a fast client,
    //    then publish > sse_broadcast_capacity (2) events. Fast client still receives them!
    let (_slow_head, _slow_reader) = connect_sse(address, "/v1/events/stream", Some("ws:3")).await;
    let (_fast_head, mut fast_reader) =
        connect_sse(address, "/v1/events/stream", Some("ws:3")).await;

    for seq in 4..=8 {
        state
            .publish_event(
                "ws",
                "run.tick",
                &run_id,
                &serde_json::json!({"seq": seq}),
                TS * 1_000 + seq,
            )
            .unwrap();
        let f = read_sse_frame(&mut fast_reader).await;
        assert!(f.contains(&format!("id: ws:{seq}\n")), "{f}");
    }
    drop(fast_reader);

    // 4. Cursor behind retention window (max=8, retention=3, cursor=ws:1 -> 8 - 1 > 3) -> 410 E_CURSOR_EXPIRED.
    let expired = exchange(
        address,
        &format!(
            "GET /v1/events/stream HTTP/1.1\r\nHost: test\r\n\
             Authorization: Bearer {TOKEN}\r\n\
             Last-Event-ID: ws:1\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    assert!(expired.starts_with("HTTP/1.1 410 Gone"), "{expired}");
    assert_eq!(json_body(&expired)["error"]["code"], "E_CURSOR_EXPIRED");

    let _ = shutdown_tx.send(());
    handle.await.unwrap();
}
