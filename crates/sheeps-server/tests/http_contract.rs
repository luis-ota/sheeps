mod common;

use std::sync::Arc;

use common::{Fixture, SECRET, TS};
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
