use super::*;
use std::path::{Path, PathBuf};

use sheeps_server::crypto::sign;
use sheeps_server::http::Headers;
use sheeps_server::server::WebhookReceipt;

const OPERATOR_FILE: &str = r#"
[server]
enabled = false
tick_ms = 10

[[hooks]]
id = "hk_github"
workspace = "ws"
source = "github"
key_id = "key_github"
secret_env = "SHEEPS_TEST_HOOK_SECRET"
allowed_events = ["github.push"]

[[sheep]]
name = "reviewer"
workspace = "ws"
argv = ["provider", "--model", "small"]
cwd = "/srv/pasture"
fence = "read"

[[automations]]
id = "auto_review"
workspace = "ws"
sheep = "reviewer"
prompt = "review the push"
hook = "hk_github"
event = "github.push"
"#;

const HOOK_SECRET: &str = "hook-secret";

fn hook_env(name: &str) -> Option<String> {
    (name == "SHEEPS_TEST_HOOK_SECRET").then(|| HOOK_SECRET.to_owned())
}

fn write_operator_file(directory: &Path, contents: &str) -> PathBuf {
    let path = directory.join("sheeps.toml");
    std::fs::write(&path, contents).unwrap();
    path
}

fn file_args(path: PathBuf) -> ServerArgs {
    ServerArgs {
        config: Some(path),
        ..ServerArgs::default()
    }
}

fn canonical_store(directory: &Path) -> Store {
    Store::open(directory.join("state.sqlite3")).unwrap()
}

fn count(state: &ServerState, sql: &str) -> i64 {
    state.with_store(|store| {
        store
            .connection()
            .query_row(sql, [], |row| row.get::<_, i64>(0))
            .unwrap()
    })
}

fn sheep() -> SheepSpec {
    SheepSpec::new(
        "reviewer",
        "ws",
        vec![
            "provider".to_owned(),
            "--model".to_owned(),
            "small".to_owned(),
        ],
        PathBuf::from("/pasture"),
        Fence::Read,
    )
    .unwrap()
}

fn invocation(work_item_id: &str) -> InvocationRequest {
    InvocationRequest {
        workspace_id: "ws".into(),
        automation_id: "auto".into(),
        work_item_id: work_item_id.into(),
        sheep: sheep(),
        task: "review the push".into(),
    }
}

fn signed_push_headers(timestamp: i64, body: &[u8]) -> Headers {
    let signature = sign(
        HOOK_SECRET.as_bytes(),
        timestamp,
        "github.push",
        "idem_1",
        body,
    )
    .unwrap();
    let mut headers = Headers::new();
    headers.insert("content-type", "application/json");
    headers.insert("sheeps-key-id", "key_github");
    headers.insert("sheeps-timestamp", &timestamp.to_string());
    headers.insert("sheeps-signature", &format!("t={timestamp},v2={signature}"));
    headers.insert("sheeps-event", "github.push");
    headers.insert("idempotency-key", "idem_1");
    headers
}

fn block_on<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

#[test]
fn defaults_are_off_and_loopback_only() {
    let config = AutomationServerConfig::default();
    assert!(!config.enabled);
    assert!(config.bind.ip().is_loopback());
    assert!(config.operator_token.is_none());
    assert!(config.api_token.is_none());
    assert!(!config.allow_local_approvals);
    assert!(matches!(
        config.listener_policy().unwrap(),
        ListenerPolicy::LoopbackOnly
    ));
}

#[test]
fn remote_bind_requires_an_operator_token() {
    let config = AutomationServerConfig {
        bind: "0.0.0.0:8787".parse().unwrap(),
        ..AutomationServerConfig::default()
    };
    assert!(config.listener_policy().is_err());
    let authenticated = AutomationServerConfig {
        operator_token: Some(SecretValue::new("operator-secret")),
        ..config
    };
    assert!(matches!(
        authenticated.listener_policy().unwrap(),
        ListenerPolicy::OperatorToken(_)
    ));
}

/// The operator file is the only source of hooks, automations and sheep
/// through the CLI path; the listener stays off without `enabled` or
/// `--enable`, and nothing is opened.
#[test]
fn operator_file_configures_the_edge_and_the_listener_is_off_by_default() {
    let directory = tempfile::tempdir().unwrap();
    let path = write_operator_file(directory.path(), OPERATOR_FILE);
    let config = load_config(&file_args(path.clone()), &hook_env).unwrap();
    assert!(!config.enabled, "listener must be off by default");
    assert_eq!(config.hooks.len(), 1);
    assert_eq!(config.automations.len(), 1);
    assert_eq!(config.sheep.len(), 1);

    // Same CLI path as `sheeps server --config`: disabled means that the
    // store is never opened (the closure would panic).
    block_on(run_cli_with(
        file_args(path),
        &hook_env,
        || panic!("a disabled listener must not open the store"),
        std::future::ready(()),
    ))
    .unwrap();
}

/// A signed delivery is accepted by the edge built from the operator file,
/// and the configuration writes no aggregate to `settings`.
#[test]
fn configured_hook_accepts_signed_deliveries_from_the_file() {
    let directory = tempfile::tempdir().unwrap();
    let path = write_operator_file(directory.path(), OPERATOR_FILE);
    let config = load_config(&file_args(path), &hook_env).unwrap();
    let state = Arc::new(
        config
            .build_state(canonical_store(directory.path()))
            .unwrap(),
    );
    let body = br#"{"ref":"refs/heads/main"}"#;
    let now = sheeps_server::store::now_ms();
    let receipt: WebhookReceipt = state
        .accept_webhook(
            "hk_github",
            &signed_push_headers(now / 1000, body),
            body,
            now,
        )
        .expect("signed delivery");
    assert_eq!(receipt.status, "accepted");
    assert_eq!(
        count(
            &state,
            "SELECT COUNT(*) FROM settings WHERE key LIKE 'automation.domain.%'"
        ),
        0
    );
    assert!(!directory.path().join("automation.sqlite3").exists());
}

#[test]
fn missing_secret_is_refused_by_variable_name_only() {
    let directory = tempfile::tempdir().unwrap();
    let path = write_operator_file(directory.path(), OPERATOR_FILE);
    let error = load_config(&file_args(path), &|_: &str| None).unwrap_err();
    assert!(error.contains("SHEEPS_TEST_HOOK_SECRET"));
    assert!(!error.contains(HOOK_SECRET));
}

#[test]
fn unknown_keys_in_the_operator_file_are_errors() {
    let directory = tempfile::tempdir().unwrap();
    let path = write_operator_file(directory.path(), "[server]\nenabeld = true\n");
    assert!(load_config(&file_args(path), &hook_env).is_err());
}

/// Lifecycle through the CLI path: the enabled listener binds an ephemeral
/// port, and `run_cli_with` returns once the shutdown signal resolves.
#[test]
fn enabled_listener_returns_when_shutdown_is_signalled() {
    let directory = tempfile::tempdir().unwrap();
    let path = write_operator_file(directory.path(), OPERATOR_FILE);
    let args = ServerArgs {
        enable: true,
        bind: Some("127.0.0.1:0".to_owned()),
        tick_ms: Some(5),
        config: Some(path),
    };
    let store_directory = directory.path().to_path_buf();
    let outcome = block_on(async {
        tokio::time::timeout(
            Duration::from_secs(10),
            run_cli_with(
                args,
                &hook_env,
                || Ok(canonical_store(&store_directory)),
                async {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                },
            ),
        )
        .await
    });
    outcome
        .expect("the server returns after shutdown")
        .expect("clean shutdown");
}

#[test]
fn coordinator_reuses_the_canonical_store_without_a_second_file() {
    let directory = tempfile::tempdir().unwrap();
    let config = AutomationServerConfig::default();
    let state = Arc::new(
        config
            .build_state(canonical_store(directory.path()))
            .unwrap(),
    );
    let coordinator = CanonicalCoordinator::new(Arc::clone(&state));
    let first = coordinator
        .create_automation_run(&invocation("work_1"))
        .expect("canonical run");
    let second = coordinator
        .create_automation_run(&invocation("work_1"))
        .expect("idempotent run");
    assert_eq!(first.run_id, second.run_id);
    assert_eq!(first.attempt_id, second.attempt_id);

    assert_eq!(count(&state, "SELECT COUNT(*) FROM runs"), 1);
    assert_eq!(count(&state, "SELECT COUNT(*) FROM run_attempts"), 1);
    assert!(count(&state, "SELECT COUNT(*) FROM outbox") > 0);
    assert!(count(&state, "SELECT COUNT(*) FROM audit_events") > 0);
    assert_eq!(
        count(
            &state,
            "SELECT COUNT(*) FROM settings WHERE key LIKE 'automation.domain.%'"
        ),
        0,
        "aggregates live in canonical rows, not in settings"
    );
    assert!(!directory.path().join("automation.sqlite3").exists());
}

/// The bot is versioned by configuration hash: an unchanged sheep writes
/// nothing, a changed fence writes exactly one new immutable version.
#[test]
fn bot_version_changes_only_with_the_configuration_hash() {
    let directory = tempfile::tempdir().unwrap();
    let state = Arc::new(
        AutomationServerConfig::default()
            .build_state(canonical_store(directory.path()))
            .unwrap(),
    );
    let versions = "SELECT COUNT(*) FROM bot_versions";
    state
        .with_store(|store| ensure_bot(store, &sheep()))
        .unwrap();
    assert_eq!(count(&state, versions), 1);
    state
        .with_store(|store| ensure_bot(store, &sheep()))
        .unwrap();
    assert_eq!(
        count(&state, versions),
        1,
        "same configuration, same version"
    );

    let writer = SheepSpec::new(
        "reviewer",
        "ws",
        vec![
            "provider".to_owned(),
            "--model".to_owned(),
            "small".to_owned(),
        ],
        PathBuf::from("/pasture"),
        Fence::Write,
    )
    .unwrap();
    state
        .with_store(|store| ensure_bot(store, &writer))
        .unwrap();
    assert_eq!(count(&state, versions), 2, "changed fence, new version");
    assert_eq!(count(&state, "SELECT COUNT(*) FROM bots"), 1);
}

/// Item 4 regression: with the runtime not wired, a tick dispatches the
/// delivery into the queue but claims nothing, so no run, attempt or gate
/// is created and the bot stays free.
#[test]
fn disabled_runtime_creates_no_durable_run_or_attempt() {
    let directory = tempfile::tempdir().unwrap();
    let path = write_operator_file(directory.path(), OPERATOR_FILE);
    let config = load_config(&file_args(path), &hook_env).unwrap();
    let state = Arc::new(
        config
            .build_state(canonical_store(directory.path()))
            .unwrap(),
    );
    let body = br#"{"ref":"refs/heads/main"}"#;
    let now = sheeps_server::store::now_ms();
    state
        .accept_webhook(
            "hk_github",
            &signed_push_headers(now / 1000, body),
            body,
            now,
        )
        .expect("signed delivery");

    let gated = GatedInvoker {
        inner: RuntimePortInvoker::new(
            DisabledRuntime,
            CanonicalCoordinator::new(Arc::clone(&state)),
        ),
        runtime_enabled: RUNTIME_ADAPTER_WIRED,
    };
    let report = state.tick(&gated, now).unwrap();
    assert_eq!(report.deliveries_dispatched, 1);
    assert!(report.work_item_id.is_none(), "nothing is claimed");
    assert_eq!(count(&state, "SELECT COUNT(*) FROM runs"), 0);
    assert_eq!(count(&state, "SELECT COUNT(*) FROM run_attempts"), 0);
    assert_eq!(count(&state, "SELECT COUNT(*) FROM approvals"), 0);
    assert_eq!(
        count(
            &state,
            "SELECT COUNT(*) FROM work_items WHERE state = 'queued'"
        ),
        1
    );
}

/// Item 4 regression: a runtime that cannot start the attempt finishes the
/// run as a terminal failure, so the next run of the bot is not blocked.
#[test]
fn failed_start_finishes_the_run_and_does_not_block_the_bot() {
    let directory = tempfile::tempdir().unwrap();
    let state = Arc::new(
        AutomationServerConfig::default()
            .build_state(canonical_store(directory.path()))
            .unwrap(),
    );
    let invoker = RuntimePortInvoker::new(
        DisabledRuntime,
        CanonicalCoordinator::new(Arc::clone(&state)),
    );
    assert!(invoker.invoke(&invocation("work_1")).is_err());
    assert_eq!(
        count(
            &state,
            "SELECT COUNT(*) FROM runs WHERE desired_state = 'failed'"
        ),
        1
    );
    assert_eq!(
        count(
            &state,
            "SELECT COUNT(*) FROM runs
             WHERE desired_state NOT IN ('succeeded', 'failed', 'cancelled')"
        ),
        0
    );
    let next =
        CanonicalCoordinator::new(Arc::clone(&state)).create_automation_run(&invocation("work_2"));
    assert!(next.is_ok(), "the bot accepts a new run after the failure");
}
