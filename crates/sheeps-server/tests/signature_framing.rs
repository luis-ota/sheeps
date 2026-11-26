//! Regression for the v2 signature framing, through the production acceptance
//! path (`ServerState::accept_webhook`), not only the helper functions.

mod common;

use common::{Fixture, SECRET, TS};
use sheeps_server::ServerError;
use sheeps_server::http::Headers;

fn delivery_headers(signature: &str, key: &str) -> Headers {
    let mut headers = Headers::new();
    headers.insert("content-type", "application/json");
    headers.insert("sheeps-key-id", "key_1");
    headers.insert("sheeps-timestamp", &TS.to_string());
    headers.insert("sheeps-signature", &format!("t={TS},v2={signature}"));
    headers.insert("sheeps-event", "github.push");
    headers.insert("idempotency-key", key);
    headers
}

/// The v1 bytes of (key `x`, body `1.2`) and (key `x.1`, body `2`) were the
/// same. Under v2 the signature of the first must not validate the second.
#[test]
fn signature_of_key_x_body_1_2_does_not_validate_key_x1_body_2() {
    let fixture = Fixture::new();
    let signature =
        sheeps_server::crypto::sign(SECRET.as_bytes(), TS, "github.push", "x", b"1.2").unwrap();

    let altered = fixture.state.accept_webhook(
        "hk_1",
        &delivery_headers(&signature, "x.1"),
        b"2",
        TS * 1_000,
    );
    assert!(matches!(
        altered,
        Err(ServerError::Signature("signature_mismatch"))
    ));

    let original = fixture.state.accept_webhook(
        "hk_1",
        &delivery_headers(&signature, "x"),
        b"1.2",
        TS * 1_000,
    );
    assert_eq!(original.unwrap().status, "accepted");
}

/// A signature with the right length and one digit changed is rejected by the
/// production comparison.
#[test]
fn same_length_tampered_signature_is_rejected() {
    let fixture = Fixture::new();
    let body = br#"{"ref":"refs/heads/main"}"#;
    let mut signature =
        sheeps_server::crypto::sign(SECRET.as_bytes(), TS, "github.push", "x", body).unwrap();
    let last = signature.pop().unwrap();
    signature.push(if last == '0' { '1' } else { '0' });
    assert_eq!(signature.len(), 64);

    let result =
        fixture
            .state
            .accept_webhook("hk_1", &delivery_headers(&signature, "x"), body, TS * 1_000);
    assert!(matches!(
        result,
        Err(ServerError::Signature("signature_mismatch"))
    ));
}

/// Retired `v1` headers never verify, even with a correct-looking value.
#[test]
fn retired_v1_header_is_rejected() {
    let fixture = Fixture::new();
    let body = b"{}";
    let signature =
        sheeps_server::crypto::sign(SECRET.as_bytes(), TS, "github.push", "x", body).unwrap();
    let mut headers = delivery_headers(&signature, "x");
    headers.insert("sheeps-signature", &format!("t={TS},v1={signature}"));
    let result = fixture
        .state
        .accept_webhook("hk_1", &headers, body, TS * 1_000);
    assert!(matches!(result, Err(ServerError::Signature(_))));
}
