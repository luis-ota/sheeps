mod common;

use std::sync::Arc;

use common::{Fixture, SECRET, TOKEN, TS, persisted_run};
use sheeps_core::ports::{IdGenerator, TerminalRef, UlidIdGenerator};
use sheeps_core::secret::SecretValue;
use sheeps_server::runtime::{
    CoordinatorApi, Fence, InvocationRequest, RecordingInvoker, SheepSpec, StoreCoordinator,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

async fn start(fixture: Fixture) -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let state = Arc::new(fixture.state);
    let handle = tokio::spawn(async move {
        let _ = sheeps_server::serve(state, listener, sheeps_server::ListenerPolicy::LoopbackOnly)
            .await;
    });
    (address, handle)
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

fn hook_request(body: &str) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let signature = sheeps_server::crypto::sign(
        SECRET.as_bytes(),
        now,
        "github.push",
        "github:push:1",
        body.as_bytes(),
    )
    .unwrap();
    format!(
        "POST /v1/hooks/hk_1 HTTP/1.1\r\nHost: test\r\nContent-Type: application/json\r\n\
         Sheeps-Key-Id: key_1\r\nSheeps-Timestamp: {now}\r\n\
         Sheeps-Signature: t={now},v2={signature}\r\n\
         Sheeps-Event: github.push\r\nIdempotency-Key: github:push:1\r\n\
         Content-Length: {length}\r\n\r\n{body}",
        length = body.len()
    )
}

#[tokio::test]
async fn tcp_server_accepts_webhook_and_replay() {
    let (address, handle) = start(Fixture::new()).await;
    let first = exchange(address, &hook_request("{\"ref\":\"main\"}")).await;
    assert!(first.starts_with("HTTP/1.1 202 Accepted"), "{first}");
    assert!(first.contains("\"duplicate\":false"));

    let second = exchange(address, &hook_request("{\"ref\":\"main\"}")).await;
    assert!(second.starts_with("HTTP/1.1 200 OK"), "{second}");
    assert!(second.contains("\"duplicate\":true"));
    handle.abort();
}

#[tokio::test]
async fn tcp_server_rejects_ambiguous_framing() {
    let (address, handle) = start(Fixture::new()).await;
    let duplicate_length = "POST /v1/hooks/hk_1 HTTP/1.1\r\nHost: test\r\n\
        Content-Length: 2\r\nContent-Length: 3\r\n\r\n{}";
    let response = exchange(address, duplicate_length).await;
    assert!(response.starts_with("HTTP/1.1 400"), "{response}");

    let transfer_encoding = "POST /v1/hooks/hk_1 HTTP/1.1\r\nHost: test\r\n\
        Transfer-Encoding: chunked\r\n\r\n0\r\n\r\n";
    let response = exchange(address, transfer_encoding).await;
    assert!(response.starts_with("HTTP/1.1 400"), "{response}");
    handle.abort();
}

#[tokio::test]
async fn healthz_and_readyz_need_no_token_and_404_is_stable() {
    let (address, handle) = start(Fixture::new()).await;
    let health = exchange(
        address,
        "GET /healthz HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(health.starts_with("HTTP/1.1 200 OK"), "{health}");
    let ready = exchange(
        address,
        "GET /readyz HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(ready.starts_with("HTTP/1.1 200 OK"), "{ready}");
    let unknown = exchange(
        address,
        "GET /v1/nope HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(unknown.starts_with("HTTP/1.1 404"), "{unknown}");
    handle.abort();
}

#[tokio::test]
async fn hook_body_above_limit_is_413() {
    let (address, handle) = start(Fixture::new()).await;
    // The limit is checked before reading the body; the client need not send it.
    let raw = format!(
        "POST /v1/hooks/hk_1 HTTP/1.1\r\nHost: test\r\nContent-Type: application/json\r\n\
         Sheeps-Key-Id: key_1\r\nSheeps-Timestamp: {TS}\r\nSheeps-Event: github.push\r\n\
         Content-Length: 300000\r\n\r\n"
    );
    let response = exchange(address, &raw).await;
    assert!(response.starts_with("HTTP/1.1 413"), "{response}");
    handle.abort();
}

fn json_body(raw_response: &str) -> serde_json::Value {
    let (_, body) = raw_response.split_once("\r\n\r\n").unwrap();
    serde_json::from_str(body).unwrap()
}

#[tokio::test]
async fn deliveries_events_and_method_not_allowed_routes() {
    let fixture = Fixture::new();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let state = Arc::new(fixture.state);
    let server_state = Arc::clone(&state);
    let handle = tokio::spawn(async move {
        let _ = sheeps_server::serve(
            server_state,
            listener,
            sheeps_server::ListenerPolicy::LoopbackOnly,
        )
        .await;
    });

    let accepted = exchange(address, &hook_request("{\"ref\":\"main\"}")).await;
    assert!(accepted.starts_with("HTTP/1.1 202 Accepted"), "{accepted}");
    let delivery_id = json_body(&accepted)["delivery_id"]
        .as_str()
        .unwrap()
        .to_owned();

    let unauth = exchange(
        address,
        &format!(
            "GET /v1/deliveries/{delivery_id} HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    assert!(unauth.starts_with("HTTP/1.1 401"), "{unauth}");

    let delivery = exchange(
        address,
        &format!(
            "GET /v1/deliveries/{delivery_id} HTTP/1.1\r\nHost: test\r\n\
             Authorization: Bearer {TOKEN}\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    assert!(delivery.starts_with("HTTP/1.1 200 OK"), "{delivery}");
    assert_eq!(json_body(&delivery)["delivery_id"], delivery_id);

    let missing = exchange(
        address,
        &format!(
            "GET /v1/deliveries/del_missing HTTP/1.1\r\nHost: test\r\n\
             Authorization: Bearer {TOKEN}\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    assert!(missing.starts_with("HTTP/1.1 404"), "{missing}");

    let invoker = RecordingInvoker::new(persisted_run());
    let tick = state.tick(&invoker, TS * 1_000 + 1).unwrap();
    assert!(tick.run_id.is_some());

    let events = exchange(
        address,
        &format!(
            "GET /v1/events HTTP/1.1\r\nHost: test\r\n\
             Authorization: Bearer {TOKEN}\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    assert!(events.starts_with("HTTP/1.1 200 OK"), "{events}");
    let events_json = json_body(&events);
    assert!(!events_json["events"].as_array().unwrap().is_empty());
    let next_seq = events_json["next_seq"].as_i64().unwrap();

    let after = exchange(
        address,
        &format!(
            "GET /v1/events?after={next_seq} HTTP/1.1\r\nHost: test\r\n\
             Authorization: Bearer {TOKEN}\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    assert!(after.starts_with("HTTP/1.1 200 OK"), "{after}");
    assert!(json_body(&after)["events"].as_array().unwrap().is_empty());

    let bad_hook_method = exchange(
        address,
        "GET /v1/hooks/hk_1 HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(
        bad_hook_method.starts_with("HTTP/1.1 405"),
        "{bad_hook_method}"
    );

    let bad_delivery_method = exchange(
        address,
        "POST /v1/deliveries/del_1 HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(
        bad_delivery_method.starts_with("HTTP/1.1 405"),
        "{bad_delivery_method}"
    );

    handle.abort();
}

#[tokio::test]
async fn approvals_list_and_decision_over_http() {
    let fixture = Fixture::with_approval();
    let now_s = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let now_ms = now_s * 1_000;
    let body = br#"{"ref":"main"}"#;
    fixture
        .state
        .accept_webhook("hk_1", &fixture.headers(now_s, body), body, now_ms)
        .unwrap();
    let invoker = RecordingInvoker::new(persisted_run());
    let report = fixture.state.tick(&invoker, now_ms + 1).unwrap();
    let approval_id = report.approval_id.unwrap();

    let (address, handle) = start(fixture).await;

    let pending = exchange(
        address,
        &format!(
            "GET /v1/approvals HTTP/1.1\r\nHost: test\r\n\
             Authorization: Bearer {TOKEN}\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    assert!(pending.starts_with("HTTP/1.1 200 OK"), "{pending}");
    let list = json_body(&pending);
    assert_eq!(list["approvals"].as_array().unwrap().len(), 1);
    assert_eq!(list["approvals"][0]["approval_id"], approval_id);

    let decision_body = r#"{"decision":"approve","reason":"looks good"}"#;
    let decided = exchange(
        address,
        &format!(
            "POST /v1/approvals/{approval_id}/decision HTTP/1.1\r\nHost: test\r\n\
             Content-Type: application/json\r\nX-Sheeps-Actor: human:pastor\r\n\
             Content-Length: {len}\r\nConnection: close\r\n\r\n{decision_body}",
            len = decision_body.len()
        ),
    )
    .await;
    assert!(decided.starts_with("HTTP/1.1 200 OK"), "{decided}");
    assert_eq!(json_body(&decided)["state"], "approved");

    let empty = exchange(
        address,
        &format!(
            "GET /v1/approvals HTTP/1.1\r\nHost: test\r\n\
             Authorization: Bearer {TOKEN}\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    assert!(empty.starts_with("HTTP/1.1 200 OK"), "{empty}");
    assert!(
        json_body(&empty)["approvals"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    handle.abort();
}

#[tokio::test]
async fn serve_with_shutdown_checkpoints_and_allows_healthz_with_operator_token() {
    let fixture = Fixture::new();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let state = Arc::new(fixture.state);
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let server_state = Arc::clone(&state);
    let handle = tokio::spawn(async move {
        sheeps_server::serve_with_shutdown(
            server_state,
            listener,
            sheeps_server::ListenerPolicy::OperatorToken(SecretValue::new("operator-secret")),
            async move {
                let _ = rx.await;
            },
        )
        .await
    });

    let health = exchange(
        address,
        "GET /healthz HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(health.starts_with("HTTP/1.1 200 OK"), "{health}");

    let _ = tx.send(());
    let result = handle.await.unwrap();
    assert!(result.is_ok(), "{result:?}");
}

#[test]
fn store_coordinator_persists_and_transitions_runs() {
    let fixture = Fixture::new();
    let mut ids = UlidIdGenerator;
    let bot_id = ids.bot_id().unwrap();
    let bot2_id = ids.bot_id().unwrap();
    let make_bot = |id, name: &str| {
        sheeps_core::model::Bot::new(
            id,
            name.into(),
            sheeps_core::model::HumanId::new("user-1").unwrap(),
            "review the push".into(),
            sheeps_core::model::ProviderConfig::new(
                "generic".into(),
                vec!["provider".into(), "--model".into(), "small".into()],
                "small".into(),
            )
            .unwrap(),
            std::path::PathBuf::from("/tmp/pasture"),
            sheeps_core::policy::PolicySnapshot::new(
                sheeps_core::policy::PolicyVersion::new(1),
                sheeps_core::policy::Fence::Read,
                std::collections::BTreeSet::new(),
            ),
            sheeps_core::model::RunLimits::default(),
            sheeps_core::time::Timestamp::from_millis((TS * 1_000) as u64),
        )
        .unwrap()
    };
    let bot = make_bot(bot_id, "reviewer");
    let bot2 = make_bot(bot2_id, "reviewer-2");
    fixture
        .state
        .with_store(|store| {
            use sheeps_core::ports::StorePort;
            let mut port = sheeps_store::DomainStore::new(store.connection_mut());
            let mut tx = port.transaction().unwrap();
            tx.save_bot(&bot).unwrap();
            tx.save_bot(&bot2).unwrap();
            tx.commit().unwrap();
        })
        .unwrap();

    let sheep = SheepSpec::new(
        "reviewer",
        "ws",
        vec!["provider".into(), "--model".into(), "small".into()],
        std::path::PathBuf::from("/tmp/pasture"),
        Fence::Read,
    )
    .unwrap();
    let coordinator = StoreCoordinator::new(&fixture.state);

    let req1 = InvocationRequest {
        workspace_id: "ws".to_owned(),
        automation_id: "auto_1".to_owned(),
        work_item_id: "wi_coord_1".to_owned(),
        sheep: sheep.clone(),
        task: "review the push".to_owned(),
    };
    let persisted1 = coordinator.create_automation_run(&req1).unwrap();
    assert_eq!(persisted1.bot_id, bot_id);
    let terminal = TerminalRef::new("term_coord_1", None).unwrap();
    coordinator.confirm_start(&persisted1, &terminal).unwrap();

    let sheep2 = SheepSpec::new(
        "reviewer-2",
        "ws",
        vec!["provider".into(), "--model".into(), "small".into()],
        std::path::PathBuf::from("/tmp/pasture"),
        Fence::Read,
    )
    .unwrap();
    let req2 = InvocationRequest {
        workspace_id: "ws".to_owned(),
        automation_id: "auto_1".to_owned(),
        work_item_id: "wi_coord_2".to_owned(),
        sheep: sheep2,
        task: "review another push".to_owned(),
    };
    let persisted2 = coordinator.create_automation_run(&req2).unwrap();
    assert_eq!(persisted2.bot_id, bot2_id);
    coordinator
        .fail_run(persisted2.run_id, "runtime_unavailable")
        .unwrap();
}
