//! End-to-end tests for `sheeps browser` and `sheeps web` CLI commands.

use std::path::PathBuf;
use std::process::{Command, Output};

use serde_json::{Value, json};
use tempfile::TempDir;

const BIN: &str = env!("CARGO_BIN_EXE_sheeps");

struct IsolatedEnv {
    _root: TempDir,
    home: PathBuf,
    config: PathBuf,
    data: PathBuf,
    state: PathBuf,
    cache: PathBuf,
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
        let workspace = root.path().join("workspace");
        for dir in [&home, &config, &data, &state, &cache, &workspace] {
            std::fs::create_dir_all(dir).expect("create isolated dir");
        }
        Self {
            _root: root,
            home,
            config,
            data,
            state,
            cache,
            workspace,
        }
    }

    fn cmd(&self) -> Command {
        let mut cmd = Command::new(BIN);
        cmd.env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", &self.config)
            .env("XDG_DATA_HOME", &self.data)
            .env("XDG_STATE_HOME", &self.state)
            .env("XDG_CACHE_HOME", &self.cache)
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
}

#[test]
fn browser_status_profiles_grant_grants_and_revoke() {
    let env = IsolatedEnv::new();

    let status = env.run_json(&[
        "browser",
        "status",
        "--browse-bin",
        "/nonexistent/browse",
        "--json",
    ]);
    assert!(status.get("pinned_version").is_some());
    assert_eq!(status["ready"], json!(false));

    let profiles = env.run_json(&["browser", "profiles", "--json"]);
    assert_eq!(profiles["profiles"], json!([]));

    let bot_ulid = ulid::Ulid::new().to_string();

    let initial_grants = env.run_json(&[
        "browser",
        "grants",
        "--bot",
        &bot_ulid,
        "--workspace",
        "default",
        "--json",
    ]);
    assert_eq!(initial_grants["grants"], json!([]));

    let granted = env.run_json(&[
        "browser",
        "grant",
        "--bot",
        &bot_ulid,
        "--workspace",
        "default",
        "--tools",
        "browser.status,browser.open,browser.read",
        "--origins",
        "https://example.com",
        "--max-class",
        "a1",
        "--json",
    ]);
    let grant_id = granted["grant_id"]
        .as_str()
        .expect("grant_id string")
        .to_owned();

    let listed_grants = env.run_json(&[
        "browser",
        "grants",
        "--bot",
        &bot_ulid,
        "--workspace",
        "default",
        "--json",
    ]);
    assert_eq!(listed_grants["grants"].as_array().map(Vec::len), Some(1));
    assert_eq!(listed_grants["grants"][0]["grant_id"], json!(grant_id));

    let revoked = env.run_json(&["browser", "revoke", &grant_id, "--json"]);
    assert_eq!(revoked["grant_id"], json!(grant_id));

    let after_revoke = env.run_json(&[
        "browser",
        "grants",
        "--bot",
        &bot_ulid,
        "--workspace",
        "default",
        "--json",
    ]);
    assert_eq!(after_revoke["grants"], json!([]));
}

#[test]
fn web_status_and_audit_verify() {
    let env = IsolatedEnv::new();

    let status = env.run_json(&["web", "status", "--json"]);
    assert!(status.get("secrets_configured").is_some());
    assert!(status.get("exa_endpoint").is_some());
    assert!(status.get("firecrawl_endpoint").is_some());
    assert!(status.get("audit_ledger_exists").is_some());

    let audit = env.run_json(&["web", "audit", "--verify", "--json"]);
    assert!(audit.get("head_hash").is_some());
    assert_eq!(audit["verified_count"], json!(0));
    assert_eq!(audit["events"], json!([]));
}
