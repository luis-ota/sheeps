#![allow(dead_code)]

use std::path::PathBuf;

use sheeps_core::model::IdempotencyKey;
use sheeps_core::ports::{IdGenerator, UlidIdGenerator};
use sheeps_server::auth::{ApiToken, Scope, TokenRegistry};
use sheeps_server::automation::{AutomationConfig, AutomationRegistry};
use sheeps_server::hooks::{HookConfig, HookRegistry};
use sheeps_server::http::{Headers, Request};
use sheeps_server::runtime::{Fence, SheepRegistry, SheepSpec};
use sheeps_server::server::{ServerConfig, ServerState};

/// Single harness shared by every integration test (see `sheeps_server::testing`).
pub use sheeps_server::testing::open_store;

pub const SECRET: &str = "test-secret";
pub const TOKEN: &str = "tok_test_secret";
pub const TS: i64 = 1_795_000_000;

pub fn persisted_run() -> sheeps_server::PersistedRun {
    let mut ids = UlidIdGenerator;
    sheeps_server::PersistedRun {
        run_id: ids.run_id().unwrap(),
        attempt_id: ids.attempt_id().unwrap(),
        bot_id: ids.bot_id().unwrap(),
        idempotency_key: IdempotencyKey::new("auto:auto_1:wi_1").unwrap(),
    }
}

pub struct Fixture {
    pub state: ServerState,
}

impl Fixture {
    pub fn new() -> Self {
        Self::build(false)
    }

    pub fn with_approval() -> Self {
        Self::build(true)
    }

    fn build(requires_approval: bool) -> Self {
        let mut hooks = HookRegistry::new();
        hooks
            .add(HookConfig::new("hk_1", "ws", "github", "key_1", SECRET))
            .unwrap();
        let mut tokens = TokenRegistry::new();
        tokens.add(ApiToken::new(
            "ci",
            TOKEN,
            "ws",
            vec![Scope::Read, Scope::RunCreate],
        ));
        let mut automation = AutomationConfig::new("auto_1", "ws", "reviewer", "review the push")
            .on_webhook("hk_1", "github.push");
        automation.requires_approval = requires_approval;
        automation.priority = 1;
        let mut automations = AutomationRegistry::new();
        automations.add(automation).unwrap();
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
        // The loopback human route is opt-in in production; the approval tests
        // exercise it explicitly.
        let config = ServerConfig {
            allow_local_approvals: true,
            ..ServerConfig::default()
        };
        let state = ServerState::new(open_store(), hooks, tokens, automations, sheep, config);
        Self { state }
    }

    pub fn accept(
        &self,
        body: &[u8],
    ) -> sheeps_server::ServerResult<sheeps_server::WebhookReceipt> {
        self.state
            .accept_webhook("hk_1", &self.headers(TS, body), body, TS * 1_000)
    }

    pub fn headers(&self, timestamp: i64, body: &[u8]) -> Headers {
        headers(
            timestamp,
            body,
            SECRET,
            "github.push",
            "github:push:1",
            "key_1",
        )
    }
}

pub fn headers(
    timestamp: i64,
    body: &[u8],
    secret: &str,
    event: &str,
    key: &str,
    key_id: &str,
) -> Headers {
    let signature =
        sheeps_server::crypto::sign(secret.as_bytes(), timestamp, event, key, body).unwrap();
    let mut headers = Headers::new();
    headers.insert("content-type", "application/json");
    headers.insert("sheeps-key-id", key_id);
    headers.insert("sheeps-timestamp", &timestamp.to_string());
    headers.insert("sheeps-signature", &format!("t={timestamp},v2={signature}"));
    headers.insert("sheeps-event", event);
    headers.insert("idempotency-key", key);
    headers
}

pub fn request(method: &str, path: &str, headers: Headers, body: &[u8], loopback: bool) -> Request {
    Request {
        method: method.to_owned(),
        path: path.to_owned(),
        query: String::new(),
        headers,
        body: body.to_vec(),
        loopback,
    }
}

pub fn bearer(token: &str) -> Headers {
    let mut headers = Headers::new();
    headers.insert("authorization", &format!("Bearer {token}"));
    headers
}
