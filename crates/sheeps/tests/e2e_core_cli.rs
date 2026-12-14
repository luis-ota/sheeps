//! End-to-end tests for core `sheeps` CLI commands:
//! `config`, `secret`, `plugin`, `schedule`, and `doctor --json`.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tempfile::TempDir;

const BIN: &str = env!("CARGO_BIN_EXE_sheeps");

struct IsolatedEnv {
    _root: TempDir,
    home: PathBuf,
    config: PathBuf,
    data: PathBuf,
    state: PathBuf,
    cache: PathBuf,
    secrets: PathBuf,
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
        let secrets = root.path().join("secrets");
        let bin = root.path().join("bin");
        let workspace = root.path().join("workspace");
        for dir in [
            &home, &config, &data, &state, &cache, &secrets, &bin, &workspace,
        ] {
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
            secrets,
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
            .env("SHEEPS_ALLOW_ENV_SECRETS", "1")
            .env("SHEEPS_SECRET_DIR", &self.secrets)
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

    fn config_toml_path(&self) -> PathBuf {
        self.config.join("sheeps").join("config.toml")
    }

    fn state_db_path(&self) -> PathBuf {
        self.data.join("sheeps").join("state.sqlite3")
    }
}

#[test]
fn config_validate_show_origin_and_schema() {
    let env = IsolatedEnv::new();

    let validated = env.run_json(&["config", "validate", "--json"]);
    assert_eq!(validated["valid"], json!(true));
    assert_eq!(validated["errors"], json!([]));

    let shown = env.run_json(&["config", "show", "--origin", "--json"]);
    assert!(shown.get("config").is_some(), "missing config key");
    assert!(shown.get("origins").is_some(), "missing origins key");

    let schema = env.run_json(&["config", "schema"]);
    assert!(
        schema.get("$schema").is_some() || schema.get("properties").is_some(),
        "expected valid JSON Schema object, got: {schema}"
    );
}

#[test]
fn secret_set_list_delete_never_persists_plaintext_in_config_or_sqlite() {
    let env = IsolatedEnv::new();
    let secret_plaintext = "sk-e2e-ultra-secret-value-987654321";

    let mut child = env
        .cmd()
        .args([
            "secret",
            "set",
            "secret://OPENAI_E2E_KEY",
            "--stdin",
            "--scope",
            "global",
            "--provider",
            "openai",
            "--json",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn secret set");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(secret_plaintext.as_bytes())
        .expect("write secret to stdin");
    let set_out = child.wait_with_output().expect("wait secret set");
    assert!(
        set_out.status.success(),
        "secret set failed: {}",
        String::from_utf8_lossy(&set_out.stderr)
    );
    let set_stdout = String::from_utf8_lossy(&set_out.stdout);
    assert!(
        !set_stdout.contains(secret_plaintext),
        "secret set stdout must not leak plaintext"
    );

    let listed = env.run_json(&["secret", "list", "--json"]);
    let listed_str = listed.to_string();
    assert!(listed_str.contains("OPENAI_E2E_KEY"));
    assert!(
        !listed_str.contains(secret_plaintext),
        "secret list must not leak plaintext"
    );

    // Assert ZERO plaintext secret bytes in config.toml or state.sqlite3 (and WAL if present).
    if env.config_toml_path().exists() {
        let cfg_bytes = std::fs::read(env.config_toml_path()).expect("read config.toml");
        assert!(
            !contains_bytes(&cfg_bytes, secret_plaintext.as_bytes()),
            "plaintext secret found in config.toml"
        );
    }
    for db_candidate in [
        env.state_db_path(),
        env.state_db_path().with_extension("sqlite3-wal"),
    ] {
        if db_candidate.exists() {
            let db_bytes = std::fs::read(&db_candidate).expect("read sqlite file");
            assert!(
                !contains_bytes(&db_bytes, secret_plaintext.as_bytes()),
                "plaintext secret found in {}",
                db_candidate.display()
            );
        }
    }

    let deleted = env.run_json(&["secret", "delete", "secret://OPENAI_E2E_KEY", "--json"]);
    assert!(
        !deleted.to_string().contains(secret_plaintext),
        "secret delete output must not leak plaintext"
    );
}

#[test]
fn plugin_install_digest_mismatch_enable_disable_and_describe() {
    let env = IsolatedEnv::new();
    let plugin_dir = env.workspace.join("plugin");
    std::fs::create_dir_all(&plugin_dir).expect("create plugin dir");

    let script_path = plugin_dir.join("echo-plugin.sh");
    let script = r#"#!/usr/bin/env bash
set -euo pipefail
IFS= read -r line
req_id=$(printf '%s' "$line" | sed -n 's/.*"request_id":"\([^"]*\)".*/\1/p')
printf '{"protocol_version":1,"request_id":"%s","ok":true,"result":{"kind":"describe","name":"echo-plugin","version":"0.1.0","protocol_version":1,"capabilities":["audit"],"subscribed_events":[]}}\n' "$req_id"
"#;
    std::fs::write(&script_path, script).expect("write plugin script");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script_path, std::fs::Permissions::from_mode(0o755))
            .expect("chmod plugin script");
    }

    let digest_hex = hex::encode(Sha256::digest(script.as_bytes()));
    let good_manifest = plugin_dir.join("sheeps-plugin.toml");
    std::fs::write(
        &good_manifest,
        format!(
            "name = \"echo-plugin\"\nversion = \"0.1.0\"\nprotocol_version = 1\nexecutable = \"echo-plugin.sh\"\ndigest = \"{digest_hex}\"\ncapabilities = [\"audit\"]\n"
        ),
    )
    .expect("write good manifest");

    let bad_manifest = plugin_dir.join("sheeps-plugin-bad.toml");
    std::fs::write(
        &bad_manifest,
        format!(
            "name = \"echo-plugin\"\nversion = \"0.1.0\"\nprotocol_version = 1\nexecutable = \"echo-plugin.sh\"\ndigest = \"{}\"\n",
            "0".repeat(64)
        ),
    )
    .expect("write bad manifest");

    // Digest mismatch must be rejected.
    let bad_out = env.run(&[
        "plugin",
        "install",
        bad_manifest.to_str().expect("utf8 path"),
        "--json",
    ]);
    assert!(
        !bad_out.status.success(),
        "expected plugin install with mismatched digest to fail"
    );

    // Valid manifest installs cleanly.
    let installed = env.run_json(&[
        "plugin",
        "install",
        good_manifest.to_str().expect("utf8 path"),
        "--json",
    ]);
    assert_eq!(installed["action"], json!("installed"));

    let listed = env.run_json(&["plugin", "list", "--json"]);
    assert_eq!(listed["plugins"].as_array().map(Vec::len), Some(1));

    let enabled = env.run_json(&["plugin", "enable", "echo-plugin", "--json"]);
    assert_eq!(enabled["action"], json!("enabled"));

    let described = env.run_json(&["plugin", "describe", "echo-plugin", "--json"]);
    assert_eq!(described["name"], json!("echo-plugin"));
    assert_eq!(described["protocol_version"], json!(1));

    let disabled = env.run_json(&["plugin", "disable", "echo-plugin", "--json"]);
    assert_eq!(disabled["action"], json!("disabled"));
}

#[test]
fn schedule_create_list_pause_resume() {
    let env = IsolatedEnv::new();
    env.install_synthetic_engine();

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
    env.run_json(&["bots", "add", "mimosa", "--json"]);

    let created = env.run_json(&[
        "schedule",
        "create",
        "--bot",
        "mimosa",
        "--name",
        "morning-check",
        "--cron",
        "0 9 * * *",
        "--tz",
        "UTC",
        "--missed",
        "skip",
        "--json",
    ]);
    assert_eq!(created["action"], json!("created"));
    let schedule_id = created["schedule"]["schedule_id"]
        .as_str()
        .expect("schedule_id string")
        .to_owned();

    let listed = env.run_json(&["schedule", "list", "--json"]);
    assert_eq!(listed["schedules"].as_array().map(Vec::len), Some(1));

    let paused = env.run_json(&["schedule", "pause", &schedule_id, "--json"]);
    assert_eq!(paused["action"], json!("paused"));

    let resumed = env.run_json(&["schedule", "resume", &schedule_id, "--json"]);
    assert_eq!(resumed["action"], json!("resumed"));
}

#[test]
fn doctor_json_contains_all_expected_sections() {
    let env = IsolatedEnv::new();
    let output = env.run(&["doctor", "--json"]);
    // Note: doctor --json may return non-zero if herdr-core is not running in test env,
    // but it must always emit valid JSON with all diagnostic sections.
    let report: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|err| {
        panic!(
            "invalid JSON from `sheeps doctor --json`: {err}\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    });

    for key in [
        "healthy",
        "binary",
        "sqlite",
        "schema_version",
        "store",
        "herdr_core",
        "chat",
        "memory",
        "accounts",
        "integrations",
        "capataz",
        "browser",
        "web_tools",
        "agy",
        "config_dir",
    ] {
        assert!(
            report.get(key).is_some(),
            "doctor --json missing section `{key}`: {report}"
        );
    }
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    haystack.windows(needle.len()).any(|w| w == needle)
}
