//! End-to-end tests for `sheeps serve` and `sheeps automation`.

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use reqwest::Client;
use serde_json::{Value, json};
use sheeps_server::{
    ApiToken, AutomationRegistry, Fence, HookRegistry, ListenerPolicy, Scope, ServerConfig,
    ServerState, ServerStore, SheepRegistry, SheepSpec, TokenRegistry, serve_with_shutdown,
};
use sheeps_store::Store;
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio::sync::Notify;

const BIN: &str = env!("CARGO_BIN_EXE_sheeps");

struct IsolatedEnv {
    _root: TempDir,
    home: PathBuf,
    config: PathBuf,
    data: PathBuf,
    state: PathBuf,
    cache: PathBuf,
    bin: PathBuf,
    workspace: PathBuf,
}

impl IsolatedEnv {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("create tempdir");
        let home = root.path().join("home");
        let config = root.path().join("config");
        let data = root.path().join("data");
        let state = root.path().join("state");
        let cache = root.path().join("cache");
        let bin = root.path().join("bin");
        let workspace = root.path().join("workspace");
        for dir in [&home, &config, &data, &state, &cache, &bin, &workspace] {
            std::fs::create_dir_all(dir).expect("create isolated dir");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755))
                .expect("chmod bin dir");
        }
        Self {
            _root: root,
            home,
            config,
            data,
            state,
            cache,
            bin,
            workspace,
        }
    }

    fn install_synthetic_engine(&self) {
        let exe = self.bin.join("opencode");
        std::fs::write(&exe, "#!/bin/sh\necho 'opencode 1.0.0'\n").expect("write fake opencode");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755))
                .expect("chmod fake opencode");
        }
        let auth_dir = self.data.join("opencode");
        std::fs::create_dir_all(&auth_dir).expect("create opencode auth dir");
        std::fs::write(
            auth_dir.join("auth.json"),
            r#"{"opencode":{"type":"api","key":"e2e-synthetic-token"}}"#,
        )
        .expect("write fake opencode auth");
    }

    fn cmd(&self) -> Command {
        let mut path_entries = vec![self.bin.clone()];
        if let Some(existing) = std::env::var_os("PATH") {
            path_entries.extend(std::env::split_paths(&existing));
        }
        let joined_path = std::env::join_paths(path_entries).expect("join PATH");
        let mut cmd = Command::new(BIN);
        cmd.env("PATH", joined_path)
            .env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", &self.config)
            .env("XDG_DATA_HOME", &self.data)
            .env("XDG_STATE_HOME", &self.state)
            .env("XDG_CACHE_HOME", &self.cache)
            .env_remove("SHEEPS_OPERATOR_TOKEN")
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .current_dir(&self.workspace);
        cmd
    }

    fn run(&self, args: &[&str]) -> Output {
        self.cmd().args(args).output().expect("execute sheeps")
    }

    fn run_json(&self, args: &[&str]) -> Value {
        let output = self.run(args);
        assert!(
            output.status.success(),
            "command `sheeps {}` failed (status {:?}):\nstdout: {}\nstderr: {}",
            args.join(" "),
            output.status.code(),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        serde_json::from_slice(&output.stdout).unwrap_or_else(|err| {
            panic!(
                "invalid json from `sheeps {}`: {err}\nstdout: {}",
                args.join(" "),
                String::from_utf8_lossy(&output.stdout)
            )
        })
    }

    fn state_db_path(&self) -> PathBuf {
        self.data.join("sheeps").join("state.sqlite3")
    }
}

struct ChildGuard(Option<Child>);

impl ChildGuard {
    fn new(child: Child) -> Self {
        Self(Some(child))
    }

    fn take(&mut self) -> Option<Child> {
        self.0.take()
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[test]
fn automation_cli_lifecycle() {
    let env = IsolatedEnv::new();

    let empty = env.run_json(&["automation", "ls", "--json"]);
    assert_eq!(empty["automations"], json!([]));

    let added = env.run_json(&[
        "automation",
        "add",
        "nightly-audit",
        "--sheep",
        "mimosa",
        "--prompt",
        "inspect repo health",
        "--workspace",
        "default",
        "--hook",
        "hk_github",
        "--event",
        "push",
        "--json",
    ]);
    assert_eq!(added["id"], json!("nightly-audit"));
    assert_eq!(added["sheep"], json!("mimosa"));
    assert_eq!(added["paused"], json!(false));

    let shown = env.run_json(&["automation", "show", "nightly-audit", "--json"]);
    assert_eq!(shown["id"], json!("nightly-audit"));
    assert_eq!(shown["hook_id"], json!("hk_github"));
    assert_eq!(shown["event"], json!("push"));

    let listed = env.run_json(&["automation", "ls", "--json"]);
    assert_eq!(listed["automations"].as_array().map(Vec::len), Some(1));

    let paused = env.run_json(&["automation", "pause", "nightly-audit", "--json"]);
    assert_eq!(paused["paused"], json!(true));

    let resumed = env.run_json(&["automation", "resume", "nightly-audit", "--json"]);
    assert_eq!(resumed["paused"], json!(false));

    let removed = env.run_json(&["automation", "rm", "nightly-audit", "--json"]);
    assert_eq!(removed["removed"], json!("nightly-audit"));

    let after = env.run_json(&["automation", "ls", "--json"]);
    assert_eq!(after["automations"], json!([]));
}

#[test]
fn serve_non_loopback_fails_closed() {
    let env = IsolatedEnv::new();
    let output = env.run(&["serve", "--listen", "0.0.0.0:0", "--no-runtime"]);
    assert!(
        !output.status.success(),
        "expected non-loopback serve without operator token to fail closed"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("operator-token") || stderr.contains("SHEEPS_OPERATOR_TOKEN"),
        "unexpected stderr: {stderr}"
    );
}

#[tokio::test]
async fn serve_binary_healthz_readyz_and_sigint_shutdown() {
    let env = IsolatedEnv::new();
    let mut cmd = env.cmd();
    cmd.args(["serve", "--listen", "127.0.0.1:0", "--no-runtime"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().expect("spawn sheeps serve");
    let stdout = child.stdout.take().expect("capture stdout");
    let mut guard = ChildGuard::new(child);

    let mut reader = BufReader::new(stdout);
    let mut first_line = String::new();
    reader
        .read_line(&mut first_line)
        .expect("read server listening line");
    let base_url = first_line
        .trim()
        .strip_prefix("sheeps server listening on ")
        .unwrap_or_else(|| panic!("unexpected serve banner: {first_line:?}"))
        .to_owned();

    let client = Client::new();

    let healthz = client
        .get(format!("{base_url}/healthz"))
        .send()
        .await
        .expect("GET /healthz");
    assert_eq!(healthz.status().as_u16(), 200);
    assert_eq!(healthz.text().await.expect("healthz body"), "ok");

    let readyz = client
        .get(format!("{base_url}/readyz"))
        .send()
        .await
        .expect("GET /readyz");
    assert_eq!(readyz.status().as_u16(), 200);
    assert_eq!(readyz.text().await.expect("readyz body"), "ready");

    // Unauthenticated POST /v1/runs must fail closed.
    let unauth = client
        .post(format!("{base_url}/v1/runs"))
        .header("Idempotency-Key", "unauth-1")
        .json(&json!({ "sheep": "mimosa", "task": "ping" }))
        .send()
        .await
        .expect("POST /v1/runs unauthenticated");
    assert_eq!(unauth.status().as_u16(), 401);

    // Send SIGINT for graceful shutdown.
    let mut child = guard.take().expect("take child");
    let pid = child.id().to_string();
    let sig_status = Command::new("kill")
        .args(["-INT", &pid])
        .status()
        .expect("send SIGINT to sheeps serve");
    assert!(sig_status.success(), "kill -INT failed");

    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = child.try_wait().expect("poll child") {
            break status;
        }
        assert!(
            Instant::now() < deadline,
            "sheeps serve did not shut down cleanly after SIGINT"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    };
    assert!(
        status.success(),
        "sheeps serve exited with non-zero status after SIGINT: {status:?}"
    );
}

#[tokio::test]
async fn server_http_runs_idempotency_cancel_and_sse_resume() {
    let env = IsolatedEnv::new();
    env.install_synthetic_engine();

    // Initialize workspace and register bot `mimosa` via the real CLI binary.
    let init_out = env.run(&[
        "init",
        "--no-input",
        "--json",
        "--workspace",
        env.workspace.to_str().expect("utf8 workspace"),
    ]);
    assert!(
        init_out.status.success(),
        "sheeps init failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&init_out.stdout),
        String::from_utf8_lossy(&init_out.stderr)
    );
    let bot_added = env.run_json(&["bots", "add", "mimosa", "--json"]);
    assert_eq!(bot_added["bot"]["name"], json!("mimosa"));

    // Start an in-process sheeps-server TCP listener with a scoped token and sheep spec.
    let mut store = Store::open(env.state_db_path()).expect("open store");
    // `bots add` records the registry row in `bots`; persist an initial domain
    // `bot_versions` row so `DomainService::create_run` can load the bot spec.
    let bot_id =
        sheeps_core::ids::BotId::parse(bot_added["bot"]["id"].as_str().expect("bot id string"))
            .expect("valid bot id");
    let domain_bot = sheeps_core::model::Bot::new(
        bot_id,
        "mimosa".into(),
        sheeps_core::model::HumanId::new("user-1").expect("human id"),
        "check repository".into(),
        sheeps_core::model::ProviderConfig::new(
            "opencode".into(),
            vec!["opencode".into()],
            "default".into(),
        )
        .expect("provider config"),
        env.workspace.clone(),
        sheeps_core::policy::PolicySnapshot::new(
            sheeps_core::policy::PolicyVersion::new(1),
            sheeps_core::policy::Fence::Read,
            std::collections::BTreeSet::new(),
        ),
        sheeps_core::model::RunLimits::default(),
        sheeps_core::time::Timestamp::from_millis(1_700_000_000_000),
    )
    .expect("valid domain bot");
    {
        use sheeps_core::ports::StorePort;
        let mut port = sheeps_store::DomainStore::new(store.connection_mut());
        let mut tx = port.transaction().expect("begin domain tx");
        tx.save_bot(&domain_bot).expect("save domain bot version");
        tx.commit().expect("commit domain bot version");
    }
    let server_store = ServerStore::from_backend(Box::new(store));

    let mut tokens = TokenRegistry::new();
    let token_secret = "tok-e2e-server-secret";
    tokens.add(ApiToken::new(
        "e2e-client",
        token_secret,
        "default",
        vec![Scope::Read, Scope::RunCreate, Scope::RunControl],
    ));

    let mut sheep = SheepRegistry::new();
    sheep
        .add(
            SheepSpec::new(
                "mimosa",
                "default",
                vec!["codex".to_owned()],
                env.workspace.clone(),
                Fence::Read,
            )
            .expect("valid sheep spec"),
        )
        .expect("add sheep");

    let state = Arc::new(ServerState::new(
        server_store,
        HookRegistry::new(),
        tokens,
        AutomationRegistry::new(),
        sheep,
        ServerConfig::default(),
    ));

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind ephemeral port");
    let addr = listener.local_addr().expect("local addr");
    let base_url = format!("http://{addr}");

    let shutdown = Arc::new(Notify::new());
    let shutdown_wait = Arc::clone(&shutdown);
    let server_task = tokio::spawn(async move {
        serve_with_shutdown(state, listener, ListenerPolicy::LoopbackOnly, async move {
            shutdown_wait.notified().await
        })
        .await
    });

    let client = Client::new();
    let auth_header = format!("Bearer {token_secret}");

    // 1. Create a run with Idempotency-Key.
    let body = json!({ "sheep": "mimosa", "task": "check repository" });
    let created = client
        .post(format!("{base_url}/v1/runs"))
        .header("Authorization", &auth_header)
        .header("Idempotency-Key", "idem-run-1")
        .json(&body)
        .send()
        .await
        .expect("POST /v1/runs");
    assert_eq!(created.status().as_u16(), 202);
    let created_json: Value = created.json().await.expect("parse create response");
    assert_eq!(created_json["duplicate"], json!(false));
    let run_id = created_json["run_id"]
        .as_str()
        .expect("run_id string")
        .to_owned();

    // 2. Same Idempotency-Key + same body returns 200 duplicate=true with same run_id.
    let replay = client
        .post(format!("{base_url}/v1/runs"))
        .header("Authorization", &auth_header)
        .header("Idempotency-Key", "idem-run-1")
        .json(&body)
        .send()
        .await
        .expect("POST /v1/runs replay");
    assert_eq!(replay.status().as_u16(), 200);
    let replay_json: Value = replay.json().await.expect("parse replay response");
    assert_eq!(replay_json["duplicate"], json!(true));
    assert_eq!(replay_json["run_id"], json!(run_id));

    // 3. Same Idempotency-Key + different body returns 409 Conflict.
    let conflict = client
        .post(format!("{base_url}/v1/runs"))
        .header("Authorization", &auth_header)
        .header("Idempotency-Key", "idem-run-1")
        .json(&json!({ "sheep": "mimosa", "task": "different task" }))
        .send()
        .await
        .expect("POST /v1/runs conflict");
    assert_eq!(conflict.status().as_u16(), 409);

    // 4. GET /v1/runs/{id} returns run status.
    let fetched = client
        .get(format!("{base_url}/v1/runs/{run_id}"))
        .header("Authorization", &auth_header)
        .send()
        .await
        .expect("GET /v1/runs/{id}");
    assert_eq!(fetched.status().as_u16(), 200);
    let fetched_json: Value = fetched.json().await.expect("parse run status");
    assert_eq!(fetched_json["run_id"], json!(run_id));
    assert_eq!(fetched_json["sheep"], json!("mimosa"));

    // 5. Connect SSE /v1/events/stream and read the initial run.created event.
    let mut sse_resp = client
        .get(format!("{base_url}/v1/events/stream"))
        .header("Authorization", &auth_header)
        .send()
        .await
        .expect("GET /v1/events/stream");
    assert_eq!(sse_resp.status().as_u16(), 200);

    let first_event = read_sse_frame(&mut sse_resp).await;
    let first_id = extract_sse_field(&first_event, "id:")
        .expect("SSE frame should carry id:")
        .to_owned();
    assert!(
        first_event.contains("run.created"),
        "expected run.created in first SSE frame: {first_event}"
    );
    drop(sse_resp);

    // 6. Cancel the run (generates another event).
    let cancelled = client
        .post(format!("{base_url}/v1/runs/{run_id}/cancel"))
        .header("Authorization", &auth_header)
        .header("Idempotency-Key", "idem-cancel-1")
        .send()
        .await
        .expect("POST /v1/runs/{id}/cancel");
    assert_eq!(cancelled.status().as_u16(), 200);
    let cancelled_json: Value = cancelled.json().await.expect("parse cancel response");
    assert_eq!(cancelled_json["run_id"], json!(run_id));

    // 7. Reconnect SSE /v1/events/stream with Last-Event-ID and verify resume skips earlier event.
    let mut resumed_sse = client
        .get(format!("{base_url}/v1/events/stream"))
        .header("Authorization", &auth_header)
        .header("Last-Event-ID", &first_id)
        .send()
        .await
        .expect("GET /v1/events/stream with Last-Event-ID");
    assert_eq!(resumed_sse.status().as_u16(), 200);

    let resumed_frame = read_sse_frame(&mut resumed_sse).await;
    let resumed_id = extract_sse_field(&resumed_frame, "id:")
        .expect("resumed SSE frame should carry id:")
        .to_owned();
    assert_ne!(
        resumed_id, first_id,
        "Last-Event-ID resume must skip already-delivered event {first_id}"
    );
    drop(resumed_sse);

    shutdown.notify_waiters();
    server_task
        .await
        .expect("join server task")
        .expect("clean server shutdown");
}

async fn read_sse_frame(resp: &mut reqwest::Response) -> String {
    let mut buf = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let chunk = tokio::time::timeout_at(deadline, resp.chunk())
            .await
            .expect("SSE read timeout")
            .expect("SSE chunk error");
        let Some(bytes) = chunk else {
            break;
        };
        buf.push_str(&String::from_utf8_lossy(&bytes));
        if let Some(pos) = buf.find("\n\n") {
            let frame = buf[..pos].to_owned();
            if frame.lines().any(|line| line.starts_with("data:")) {
                return frame;
            }
            buf.drain(..pos + 2);
        }
    }
    buf
}

fn extract_sse_field<'a>(frame: &'a str, prefix: &str) -> Option<&'a str> {
    frame
        .lines()
        .find_map(|line| line.strip_prefix(prefix).map(str::trim))
}
