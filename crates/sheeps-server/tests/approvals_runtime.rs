mod common;

use common::{Fixture, TS, persisted_run, request};
use sheeps_server::auth::{Principal, Scope};
use sheeps_server::http::{Headers, Response};
use sheeps_server::runtime::RecordingInvoker;
use sheeps_server::store::approvals::ApprovalDecision;

fn body(response: &Response) -> serde_json::Value {
    serde_json::from_slice(&response.body).unwrap()
}

#[test]
fn effect_with_gate_only_happens_after_human_decision() {
    let fixture = Fixture::with_approval();
    fixture.accept(br#"{"ref":"refs/heads/main"}"#).unwrap();
    let invoker = RecordingInvoker::new(persisted_run());
    let report = fixture.state.tick(&invoker, TS * 1_000 + 1).unwrap();
    let approval_id = report.approval_id.clone().expect("gate opened");
    assert!(report.blocked);
    assert!(report.run_id.is_none());
    assert!(
        invoker.requests().is_empty(),
        "nothing runs before the gate"
    );
    let work = fixture
        .state
        .work_item(report.work_item_id.as_deref().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(work.state, "blocked");

    let mut headers = Headers::new();
    headers.insert("content-type", "application/json");
    headers.insert("x-sheeps-actor", "human:pastor");
    let response = fixture.state.handle_http(
        &request(
            "POST",
            &format!("/v1/approvals/{approval_id}/decision"),
            headers,
            br#"{"decision":"approve","reason":"reviewed"}"#,
            true,
        ),
        TS * 1_000 + 2,
    );
    assert_eq!(response.status, 200, "{:?}", body(&response));
    assert_eq!(body(&response)["state"], "approved");

    let report = fixture.state.tick(&invoker, TS * 1_000 + 3).unwrap();
    assert!(report.run_id.is_some());
    assert_eq!(invoker.requests().len(), 1);
    let approval = fixture.state.approval(&approval_id).unwrap().unwrap();
    assert_eq!(approval.state, "consumed");
    assert_eq!(approval.decided_by.as_deref(), Some("human:pastor"));
}

#[test]
fn second_decision_is_409() {
    let fixture = Fixture::with_approval();
    fixture.accept(br#"{"x":1}"#).unwrap();
    let invoker = RecordingInvoker::new(persisted_run());
    let report = fixture.state.tick(&invoker, TS * 1_000 + 1).unwrap();
    let approval_id = report.approval_id.unwrap();
    let make = || {
        let mut headers = Headers::new();
        headers.insert("content-type", "application/json");
        headers.insert("x-sheeps-actor", "human:pastor");
        request(
            "POST",
            &format!("/v1/approvals/{approval_id}/decision"),
            headers,
            br#"{"decision":"approve"}"#,
            true,
        )
    };
    assert_eq!(
        fixture.state.handle_http(&make(), TS * 1_000 + 2).status,
        200
    );
    let second = fixture.state.handle_http(&make(), TS * 1_000 + 3);
    assert_eq!(second.status, 409);
    assert_eq!(body(&second)["error"]["code"], "E_APPROVAL_DECIDED");
}

#[test]
fn automation_token_cannot_approve() {
    let fixture = Fixture::with_approval();
    fixture.accept(br#"{"x":1}"#).unwrap();
    let invoker = RecordingInvoker::new(persisted_run());
    let report = fixture.state.tick(&invoker, TS * 1_000 + 1).unwrap();
    let approval_id = report.approval_id.unwrap();
    let principal = Principal::ApiToken {
        token_id: "ci".into(),
        workspace_id: "ws".into(),
        scopes: vec![Scope::Read],
    };
    let error = fixture
        .state
        .decide_approval(
            &principal,
            &approval_id,
            ApprovalDecision::Approve,
            "ci says go",
            TS * 1_000 + 2,
        )
        .unwrap_err();
    assert!(matches!(
        error,
        sheeps_server::ServerError::ApprovalHumanOnly
    ));
    let approval = fixture.state.approval(&approval_id).unwrap().unwrap();
    assert_eq!(approval.state, "pending");
}

#[test]
fn approval_route_is_loopback_only_and_without_authorization() {
    let fixture = Fixture::with_approval();
    fixture.accept(br#"{"x":1}"#).unwrap();
    let report = fixture
        .state
        .tick(&RecordingInvoker::new(persisted_run()), TS * 1_000 + 1)
        .unwrap();
    let approval_id = report.approval_id.unwrap();

    let mut headers = Headers::new();
    headers.insert("content-type", "application/json");
    let remote = fixture.state.handle_http(
        &request(
            "POST",
            &format!("/v1/approvals/{approval_id}/decision"),
            headers.clone(),
            br#"{"decision":"approve"}"#,
            false,
        ),
        TS * 1_000 + 2,
    );
    assert_eq!(remote.status, 403);

    headers.insert("authorization", "Bearer tok_test_secret");
    let with_token = fixture.state.handle_http(
        &request(
            "POST",
            &format!("/v1/approvals/{approval_id}/decision"),
            headers,
            br#"{"decision":"approve"}"#,
            true,
        ),
        TS * 1_000 + 3,
    );
    assert_eq!(with_token.status, 403);
    assert_eq!(body(&with_token)["error"]["code"], "E_APPROVAL_HUMAN_ONLY");
}

#[test]
fn deny_ends_without_invoking_runtime() {
    let fixture = Fixture::with_approval();
    fixture.accept(br#"{"x":1}"#).unwrap();
    let invoker = RecordingInvoker::new(persisted_run());
    let report = fixture.state.tick(&invoker, TS * 1_000 + 1).unwrap();
    let work_item_id = report.work_item_id.unwrap();
    let approval_id = report.approval_id.unwrap();
    let mut headers = Headers::new();
    headers.insert("content-type", "application/json");
    headers.insert("x-sheeps-actor", "human:pastor");
    let response = fixture.state.handle_http(
        &request(
            "POST",
            &format!("/v1/approvals/{approval_id}/decision"),
            headers,
            br#"{"decision":"deny","reason":"risk"}"#,
            true,
        ),
        TS * 1_000 + 2,
    );
    assert_eq!(response.status, 200);
    fixture.state.tick(&invoker, TS * 1_000 + 3).unwrap();
    assert!(invoker.requests().is_empty());
    let work = fixture.state.work_item(&work_item_id).unwrap().unwrap();
    assert_eq!(work.state, "failed");
    assert_eq!(work.last_error.as_deref(), Some("approval_refused"));
}
