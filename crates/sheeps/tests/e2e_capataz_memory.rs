//! End-to-end tests for `sheeps capataz`, `sheeps memory`, `sheeps grants`, and `sheeps runs`.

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
fn capataz_rename_models_and_grants() {
    let env = IsolatedEnv::new();

    // Rename brain CLI label in config.toml.
    let brain = env.run_json(&["capataz", "rename", "codex", "--json"]);
    assert_eq!(brain["cli"], json!("codex"));

    // Create a Capataz workspace and rename it in the store.
    let created = env.run_json(&[
        "capataz",
        "create",
        "--id",
        "ws_e2e",
        "--name",
        "Alpha",
        "--root",
        env.workspace.to_str().expect("utf8 workspace"),
        "--phase",
        "f1",
        "--json",
    ]);
    assert_eq!(created["id"], json!("ws_e2e"));
    assert_eq!(created["name"], json!("Alpha"));

    let renamed = env.run_json(&["capataz", "rename", "Beta", "--id", "ws_e2e", "--json"]);
    assert_eq!(renamed["name"], json!("Beta"));

    // Configure complexity-tier models.
    let models = env.run_json(&[
        "capataz",
        "models",
        "--simple",
        "gemini-4-hydrogen",
        "--medium",
        "glm",
        "--complex",
        "gemini-4-neon",
        "--json",
    ]);
    assert_eq!(models["brain"]["simple_model"], json!("gemini-4-hydrogen"));
    assert_eq!(models["brain"]["medium_model"], json!("glm"));
    assert_eq!(models["brain"]["complex_model"], json!("gemini-4-neon"));

    // Inspect workspace steward grants and sheep shares.
    let grants = env.run_json(&["capataz", "grants", "--workspace", "ws_e2e", "--json"]);
    assert_eq!(grants["workspace"], json!("ws_e2e"));
    assert_eq!(grants["steward_bindings"], json!([]));
    assert_eq!(grants["sheep_shares"], json!([]));
}

#[test]
fn memory_lifecycle_fts5_purge_queue_episodes_and_projection() {
    let env = IsolatedEnv::new();

    // Create a durable memory record.
    let created = env.run_json(&[
        "memory",
        "create",
        "--subject",
        "Rust FTS5 Index",
        "--body",
        "SQLite fulltext indexing powers durable sheeps memory search.",
        "--workspace",
        "default",
        "--kind",
        "fact",
        "--tags",
        "rust,sqlite,fts5",
        "--pinned",
        "--json",
    ]);
    assert_eq!(created["created"], json!(true));
    let mem_id = created["record"]["id"]
        .as_str()
        .expect("memory id string")
        .to_owned();

    // FTS5 search finds the created record.
    let search = env.run_json(&[
        "memory",
        "search",
        "fulltext",
        "--workspace",
        "default",
        "--json",
    ]);
    let hits = search["hits"].as_array().expect("hits array");
    assert!(
        hits.iter().any(|h| h["record"]["id"] == json!(mem_id)),
        "expected FTS5 search to return {mem_id}: {search}"
    );

    // Get by ULID.
    let fetched = env.run_json(&["memory", "get", &mem_id, "--json"]);
    assert_eq!(fetched["id"], json!(mem_id));
    assert_eq!(fetched["subject"], json!("Rust FTS5 Index"));

    // Verify / dispute state update.
    let verified = env.run_json(&["memory", "verify", &mem_id, "--state", "disputed", "--json"]);
    assert_eq!(verified["verification"], json!("disputed"));

    // Project Markdown memory files.
    let proj_dir = env.workspace.join("memory-projection");
    let projected = env.run_json(&[
        "memory",
        "project",
        "--dir",
        proj_dir.to_str().expect("utf8 proj_dir"),
        "--workspace",
        "default",
        "--json",
    ]);
    assert!(
        !projected["projections"]
            .as_array()
            .expect("projections array")
            .is_empty()
    );

    // List episodes.
    let episodes = env.run_json(&["memory", "episodes", "--workspace", "default", "--json"]);
    assert!(episodes["episodes"].is_array());

    // Enqueue delayed forget into purge_queue and inspect purge queue.
    let queued = env.run_json(&[
        "memory",
        "forget",
        &mem_id,
        "--delay-secs",
        "60",
        "--reason",
        "e2e scheduled purge",
        "--json",
    ]);
    assert_eq!(queued["record_id"], json!(mem_id));

    let purge_list = env.run_json(&["memory", "purge", "--json"]);
    let queue = purge_list["purge_queue"]
        .as_array()
        .expect("purge_queue array");
    assert!(
        queue.iter().any(|e| e["record_id"] == json!(mem_id)),
        "expected {mem_id} in purge_queue: {purge_list}"
    );

    // Create a second record, forget immediately, and purge immediately.
    let created2 = env.run_json(&[
        "memory",
        "create",
        "--subject",
        "Transient Note",
        "--body",
        "Temporary note to be purged immediately.",
        "--workspace",
        "default",
        "--json",
    ]);
    let mem_id2 = created2["record"]["id"]
        .as_str()
        .expect("memory id2 string")
        .to_owned();

    let forgot2 = env.run_json(&["memory", "forget", &mem_id2, "--json"]);
    assert_eq!(forgot2["id"], json!(mem_id2));

    let purged2 = env.run_json(&[
        "memory",
        "purge",
        "--id",
        &mem_id2,
        "--reason",
        "e2e immediate purge",
        "--json",
    ]);
    assert_eq!(purged2["id"], json!(mem_id2));
}

#[test]
fn grants_list_and_runs_inspect() {
    let env = IsolatedEnv::new();

    let grants = env.run_json(&["grants", "list", "--json"]);
    assert!(grants.get("flock_id").is_some());
    assert_eq!(grants["grants"], json!([]));

    let missing_ticket = format!("wt_{}", ulid::Ulid::new());
    let inspect_out = env.run(&["runs", "inspect", &missing_ticket, "--json"]);
    assert!(
        !inspect_out.status.success(),
        "expected `sheeps runs inspect` on missing ticket to fail cleanly"
    );
}
