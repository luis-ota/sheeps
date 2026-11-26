mod common;

use common::{Fixture, SECRET, TOKEN, TS, bearer, headers, request};
use sheeps_server::auth::{ApiToken, Scope, TokenRegistry};
use sheeps_server::automation::AutomationRegistry;
use sheeps_server::hooks::{HookConfig, HookRegistry};
use sheeps_server::http::Response;
use sheeps_server::runtime::SheepRegistry;
use sheeps_server::server::{ServerConfig, ServerState};
use sheeps_server::store::{ServerStore, Table};

fn body(status: &Response) -> serde_json::Value {
    serde_json::from_slice(&status.body).unwrap()
}

fn post_hook(fixture: &Fixture, body: &[u8]) -> Response {
    let request = request(
        "POST",
        "/v1/hooks/hk_1",
        fixture.headers(TS, body),
        body,
        false,
    );
    fixture.state.handle_http(&request, TS * 1_000)
}

#[test]
fn valid_acceptance_is_202_with_durable_delivery() {
    let fixture = Fixture::new();
    let payload = br#"{"ref":"refs/heads/main"}"#;
    let response = post_hook(&fixture, payload);
    assert_eq!(response.status, 202);
    let json = body(&response);
    assert!(!json["duplicate"].as_bool().unwrap());
    assert_eq!(json["status"], "accepted");
    assert!(json["delivery_id"].as_str().unwrap().starts_with("dlv_"));
    assert_eq!(fixture.state.count(Table::Deliveries).unwrap(), 1);
    assert!(fixture.state.audit_chain_ok().unwrap());
}

#[test]
fn identical_replay_returns_200_and_creates_no_second_delivery() {
    let fixture = Fixture::new();
    let payload = br#"{"ref":"refs/heads/main"}"#;
    let first = post_hook(&fixture, payload);
    let second = post_hook(&fixture, payload);
    assert_eq!(first.status, 202);
    assert_eq!(second.status, 200);
    assert_eq!(body(&first)["delivery_id"], body(&second)["delivery_id"]);
    assert!(body(&second)["duplicate"].as_bool().unwrap());
    assert_eq!(fixture.state.count(Table::Deliveries).unwrap(), 1);
}

#[test]
fn same_key_with_different_body_is_409_without_new_delivery() {
    let fixture = Fixture::new();
    assert_eq!(post_hook(&fixture, br#"{"a":1}"#).status, 202);
    let mut changed = fixture.headers(TS, br#"{"a":2}"#);
    changed.insert("idempotency-key", "github:push:1");
    let response = fixture.state.handle_http(
        &request("POST", "/v1/hooks/hk_1", changed, br#"{"a":2}"#, false),
        TS * 1_000,
    );
    assert_eq!(response.status, 409);
    assert_eq!(body(&response)["error"]["code"], "E_IDEMPOTENCY_CONFLICT");
    assert_eq!(fixture.state.count(Table::Deliveries).unwrap(), 1);
}

#[test]
fn wrong_signature_writes_no_delivery() {
    let fixture = Fixture::new();
    let payload = br#"{"x":1}"#;
    let mut map = fixture.headers(TS, payload);
    map.insert(
        "sheeps-signature",
        &format!("t={TS},v1={zeros}", zeros = "0".repeat(64)),
    );
    let response = fixture.state.handle_http(
        &request("POST", "/v1/hooks/hk_1", map, payload, false),
        TS * 1_000,
    );
    assert_eq!(response.status, 401);
    assert_eq!(body(&response)["error"]["code"], "E_SIGNATURE");
    assert_eq!(fixture.state.count(Table::Deliveries).unwrap(), 0);
    assert!(fixture.state.audit_chain_ok().unwrap());
}

#[test]
fn timestamp_outside_window_is_401() {
    let fixture = Fixture::new();
    let payload = br#"{"x":1}"#;
    let response = post_hook(&fixture, payload);
    assert_eq!(response.status, 202);
    let response = fixture.state.handle_http(
        &request(
            "POST",
            "/v1/hooks/hk_1",
            fixture.headers(TS, payload),
            payload,
            false,
        ),
        (TS + 400) * 1_000,
    );
    assert_eq!(response.status, 401);
}

#[test]
fn replay_with_swapped_event_or_key_is_rejected() {
    let fixture = Fixture::new();
    let payload = br#"{"x":1}"#;
    assert_eq!(post_hook(&fixture, payload).status, 202);

    let mut changed_event = fixture.headers(TS, payload);
    changed_event.insert("sheeps-event", "github.pull_request");
    let response = fixture.state.handle_http(
        &request("POST", "/v1/hooks/hk_1", changed_event, payload, false),
        TS * 1_000,
    );
    assert_eq!(response.status, 401);
    assert_eq!(body(&response)["error"]["code"], "E_SIGNATURE");

    let mut changed_key = fixture.headers(TS, payload);
    changed_key.insert("idempotency-key", "github:push:2");
    let response = fixture.state.handle_http(
        &request("POST", "/v1/hooks/hk_1", changed_key, payload, false),
        TS * 1_000,
    );
    assert_eq!(response.status, 401);
    assert_eq!(body(&response)["error"]["code"], "E_SIGNATURE");
    assert_eq!(fixture.state.count(Table::Deliveries).unwrap(), 1);
}

#[test]
fn payload_above_limit_is_413_before_parse() {
    let fixture = Fixture::new();
    let payload = vec![b'{'; 256 * 1024 + 1];
    let response = fixture.state.handle_http(
        &request(
            "POST",
            "/v1/hooks/hk_1",
            headers(TS, &payload, SECRET, "github.push", "k", "key_1"),
            &payload,
            false,
        ),
        TS * 1_000,
    );
    assert_eq!(response.status, 413);
}

#[test]
fn non_json_media_is_415() {
    let fixture = Fixture::new();
    let payload = br#"{"x":1}"#;
    let mut map = fixture.headers(TS, payload);
    map.insert("content-type", "text/plain");
    let response = fixture.state.handle_http(
        &request("POST", "/v1/hooks/hk_1", map, payload, false),
        TS * 1_000,
    );
    assert_eq!(response.status, 415);
}

#[test]
fn too_deep_json_is_400_even_when_signed() {
    let fixture = Fixture::new();
    let mut payload = String::from("[");
    for _ in 0..20 {
        payload.push('[');
    }
    payload.push('1');
    for _ in 0..20 {
        payload.push(']');
    }
    let response = post_hook(&fixture, payload.as_bytes());
    assert_eq!(response.status, 400);
    assert_eq!(fixture.state.count(Table::Deliveries).unwrap(), 0);
}

#[test]
fn unknown_hook_is_404_without_oracle() {
    let fixture = Fixture::new();
    let payload = br#"{"x":1}"#;
    let response = fixture.state.handle_http(
        &request(
            "POST",
            "/v1/hooks/hk_missing",
            fixture.headers(TS, payload),
            payload,
            false,
        ),
        TS * 1_000,
    );
    assert_eq!(response.status, 404);
    assert_eq!(body(&response)["error"]["code"], "E_NOT_FOUND");
}

#[test]
fn disabled_hook_is_403() {
    let mut hooks = HookRegistry::new();
    let mut hook = HookConfig::new("hk_1", "ws", "github", "key_1", SECRET);
    hook.disabled = true;
    hooks.add(hook).unwrap();
    let state = ServerState::new(
        ServerStore::open_memory().unwrap(),
        hooks,
        TokenRegistry::new(),
        AutomationRegistry::new(),
        SheepRegistry::new(),
        ServerConfig::default(),
    );
    let payload = br#"{"x":1}"#;
    let response = state.handle_http(
        &request(
            "POST",
            "/v1/hooks/hk_1",
            headers(TS, payload, SECRET, "github.push", "k", "key_1"),
            payload,
            false,
        ),
        TS * 1_000,
    );
    assert_eq!(response.status, 403);
    assert_eq!(body(&response)["error"]["code"], "E_HOOK_DISABLED");
}

#[test]
fn delivery_read_requires_scoped_token_and_workspace() {
    let fixture = Fixture::new();
    let receipt = fixture.accept(br#"{"x":1}"#).unwrap();
    let path = format!("/v1/deliveries/{id}", id = receipt.delivery_id);

    let anonymous = fixture.state.handle_http(
        &request(
            "GET",
            &path,
            sheeps_server::http::Headers::new(),
            b"",
            false,
        ),
        TS * 1_000,
    );
    assert_eq!(anonymous.status, 401);

    let authorized = fixture.state.handle_http(
        &request("GET", &path, bearer(TOKEN), b"", false),
        TS * 1_000,
    );
    assert_eq!(authorized.status, 200);
    assert_eq!(body(&authorized)["delivery_id"], receipt.delivery_id);
}

fn fixture_hooks() -> HookRegistry {
    let mut hooks = HookRegistry::new();
    hooks
        .add(HookConfig::new("hk_1", "ws", "github", "key_1", SECRET))
        .unwrap();
    hooks
}

#[test]
fn run_control_scope_cannot_read() {
    let mut tokens = TokenRegistry::new();
    tokens.add(ApiToken::new("ctl", TOKEN, "ws", vec![Scope::RunControl]));
    let state = ServerState::new(
        ServerStore::open_memory().unwrap(),
        fixture_hooks(),
        tokens,
        AutomationRegistry::new(),
        SheepRegistry::new(),
        ServerConfig::default(),
    );
    let response = state.handle_http(
        &request("GET", "/v1/events", bearer(TOKEN), b"", false),
        TS * 1_000,
    );
    assert_eq!(response.status, 403);
}
