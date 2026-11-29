//! Integration tests for `sheeps init` (`f0`).
//!
//! Every test builds a synthetic home with fake engine binaries and state
//! directories, so nothing reads the real user's credentials or sessions.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const BIN: &str = env!("CARGO_BIN_EXE_sheeps");

struct Fixture {
    root: PathBuf,
    home: PathBuf,
    data: PathBuf,
    bin: PathBuf,
    workspace: PathBuf,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("sheeps-init-{name}-{}-{nanos}", std::process::id()));
        let home = root.join("home");
        let data = root.join("data");
        let bin = root.join("bin");
        let workspace = root.join("workspace");
        for dir in [&home, &data, &bin, &workspace] {
            fs::create_dir_all(dir).unwrap();
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // Detection refuses a PATH directory other users can write to, so
            // the fixture must not depend on the ambient umask.
            for dir in [&home, &data, &bin, &workspace] {
                fs::set_permissions(dir, fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        Self {
            root,
            home,
            data,
            bin,
            workspace,
        }
    }

    fn config_path(&self) -> PathBuf {
        self.root.join("config").join("config.toml")
    }

    fn install_engine(&self, id: &str) {
        let path = self.bin.join(id);
        fs::write(&path, format!("#!/bin/sh\necho '{id} 1.0.0'\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = fs::metadata(&path).unwrap().permissions();
            permissions.set_mode(0o755);
            fs::set_permissions(&path, permissions).unwrap();
        }
    }

    /// Installs a fake `agy` that records any execution in a marker file.
    /// Returns the marker path; it must never appear during `init`.
    fn install_recording_agy(&self) -> PathBuf {
        let marker = self.root.join("agy-ran");
        let path = self.bin.join("agy");
        let body = format!("#!/bin/sh\n: > '{}'\necho 'agy 9.9.9'\n", marker.display());
        fs::write(&path, body).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = fs::metadata(&path).unwrap().permissions();
            permissions.set_mode(0o755);
            fs::set_permissions(&path, permissions).unwrap();
        }
        marker
    }

    fn auth_opencode(&self) {
        let dir = self.data.join("opencode");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("auth.json"),
            r#"{"opencode":{"type":"api","key":"super-secret-token"}}"#,
        )
        .unwrap();
    }

    fn configure_model(&self) {
        let dir = self.root.join("config/opencode");
        fs::create_dir_all(&dir).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(self.root.join("config"), fs::Permissions::from_mode(0o700))
                .unwrap();
        }
        fs::write(
            dir.join("opencode.json"),
            r#"{"model":"fixture/real-model","providers":{"fixture":{"models":{"real-model":{}}}}}"#,
        )
        .unwrap();
    }

    fn auth_codex(&self) {
        let dir = self.home.join(".codex");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("auth.json"),
            r#"{"tokens":{"access_token":"super-secret-token"}}"#,
        )
        .unwrap();
    }

    fn session(&self, relative: &str, age_days: u64) {
        let path = self.home.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let file = fs::File::create(&path).unwrap();
        let when = SystemTime::now() - Duration::from_secs(age_days * 24 * 60 * 60);
        file.set_modified(when).unwrap();
    }

    fn opencode_sessions(&self, count: usize, age_days: u64) {
        let dir = self.data.join("opencode/project/demo/storage/session");
        fs::create_dir_all(&dir).unwrap();
        for index in 0..count {
            let path = dir.join(format!("session-{index}.json"));
            let file = fs::File::create(&path).unwrap();
            file.set_modified(SystemTime::now() - Duration::from_secs(age_days * 24 * 60 * 60))
                .unwrap();
        }
    }

    fn run(&self, args: &[&str], extra: &[(&str, &str)]) -> Output {
        let mut command = Command::new(BIN);
        command
            .args(["init"])
            .args(args)
            .current_dir(&self.workspace)
            .env_clear()
            .env("PATH", &self.bin)
            .env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .env("XDG_DATA_HOME", &self.data)
            .env("SHEEPS_CONFIG_DIR", self.root.join("config"))
            .env("HOSTNAME", "laptop")
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (key, value) in extra {
            command.env(key, value);
        }
        command.output().unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn last_json(output: &Output) -> serde_json::Value {
    let text = stdout(output);
    let line = text
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or_else(|| panic!("no stdout; stderr: {}", stderr(output)));
    serde_json::from_str(line)
        .unwrap_or_else(|error| panic!("final line is not json: {error}; line: {line}"))
}

fn read_config(fixture: &Fixture) -> toml::Value {
    let text = fs::read_to_string(fixture.config_path()).unwrap();
    toml::from_str(&text).unwrap()
}

fn assert_read_only_bento(config: &toml::Value) {
    let bento = &config["bento"];
    assert_eq!(bento["id"].as_str(), Some("capataz"));
    assert_eq!(bento["display_name"].as_str(), Some("bento"));
    assert_eq!(bento["fence"].as_str(), Some("read"));
    assert_eq!(bento["phase"].as_str(), Some("f0"));
    assert_eq!(bento["policy"]["destructive"].as_str(), Some("deny"));
    let classes = bento["policy"]["allowed_classes"].as_array().unwrap();
    assert_eq!(classes.len(), 1);
    assert_eq!(classes[0].as_str(), Some("a0"));
    assert_eq!(bento["policy"]["self_approval"].as_bool(), Some(false));
    assert_eq!(bento["policy"]["gate_approval"].as_bool(), Some(false));
    assert_eq!(bento["policy"]["shell"].as_bool(), Some(false));
    assert_eq!(bento["policy"]["raw_hc"].as_bool(), Some(false));
    assert_eq!(bento["policy"]["max_open_proposals"].as_integer(), Some(3));
}

#[test]
fn agy_is_used_only_when_named_and_its_login_stays_unchecked() {
    let fixture = Fixture::new("agy-named");
    let marker = fixture.install_recording_agy();

    let output = fixture.run(&["--engine", "agy", "--json"], &[]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "stdout: {} stderr: {}",
        stdout(&output),
        stderr(&output)
    );

    let agy = detected_engine(&json_steps(&output), "agy").clone();
    assert_eq!(agy["status"], "login_not_checked", "{agy}");
    assert_eq!(agy["login_unchecked"], true, "{agy}");
    assert!(
        agy["version"].is_null(),
        "agy is never version-probed: {agy}"
    );

    let config = read_config(&fixture);
    assert_eq!(config["engine"]["default"].as_str(), Some("agy"));
    assert_eq!(config["bento"]["engine"].as_str(), Some("agy"));
    assert_eq!(
        config["engine"]["detection"]["chosen"].as_str(),
        Some("agy")
    );
    assert_eq!(
        config["engine"]["detection"]["authenticated"].as_bool(),
        Some(false)
    );
    assert_eq!(
        config["engine"]["detection"]["login_unchecked"].as_bool(),
        Some(true)
    );
    assert!(!marker.exists(), "init must never execute agy");
}

/// Every stdout line as json, in order.
fn json_steps(output: &Output) -> Vec<serde_json::Value> {
    stdout(output)
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            serde_json::from_str(line)
                .unwrap_or_else(|error| panic!("not json: {error}; line: {line}"))
        })
        .collect()
}

/// The engine entry for `id` inside the `detect` step.
fn detected_engine<'a>(steps: &'a [serde_json::Value], id: &str) -> &'a serde_json::Value {
    let detect = steps
        .iter()
        .find(|step| step["step"] == "detect")
        .expect("a detect step is printed");
    detect["engines"]
        .as_array()
        .expect("detect lists engines")
        .iter()
        .find(|engine| engine["id"] == id)
        .unwrap_or_else(|| panic!("{id} is listed by detect"))
}

#[test]
fn agy_alone_is_never_chosen_without_an_explicit_engine() {
    let fixture = Fixture::new("agy-implicit");
    let marker = fixture.install_recording_agy();

    let output = fixture.run(&["--no-input", "--json"], &[]);
    assert_ne!(output.status.code(), Some(0), "stdout: {}", stdout(&output));

    let steps = json_steps(&output);
    let detect = steps
        .iter()
        .find(|step| step["step"] == "detect")
        .expect("a detect step is printed");
    assert_eq!(detect["state"], "waiting_input");

    // agy is detected, but its login is unknown: never "needs login" or signed in.
    let agy = detected_engine(&steps, "agy");
    assert_eq!(agy["installed"], true);
    assert_eq!(agy["authenticated"], false);
    assert_eq!(agy["login_unchecked"], true);
    assert_eq!(agy["status"], "login_not_checked");
    assert!(
        agy["version"].is_null(),
        "agy is never version-probed: {agy}"
    );
    assert_eq!(agy["candidate"], false);

    // The run stops on the real reason, not on an unrelated failure.
    let done = steps.last().expect("a final step is printed");
    assert_eq!(done["step"], "done");
    assert_eq!(done["state"], "waiting_input");
    let reason = done["reason"].as_str().unwrap_or_default();
    assert!(
        reason.contains("no authenticated engine found"),
        "reason: {reason}"
    );

    assert!(
        !fixture.config_path().exists(),
        "nothing is written without an explicit choice"
    );
    assert!(!marker.exists(), "init must never execute agy");
}

#[test]
fn detects_the_most_used_engine_and_writes_a_read_only_config() {
    let fixture = Fixture::new("high");
    fixture.install_engine("opencode");
    fixture.install_engine("codex");
    fixture.auth_opencode();
    fixture.auth_codex();
    fixture.configure_model();
    fixture.opencode_sessions(12, 1);

    let output = fixture.run(&["--json"], &[]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "stdout: {} stderr: {}",
        stdout(&output),
        stderr(&output)
    );

    for line in stdout(&output)
        .lines()
        .filter(|line| !line.trim().is_empty())
    {
        serde_json::from_str::<serde_json::Value>(line).expect("every stdout line is json");
    }

    let final_json = last_json(&output);
    assert_eq!(final_json["state"], "ready");
    assert_eq!(final_json["engine"]["default"], "opencode");
    assert_eq!(final_json["bento"]["display_name"], "bento");
    assert_eq!(final_json["bento"]["fence"], "read");
    assert_eq!(
        final_json["bento"]["models"]["medium"],
        "fixture/real-model"
    );
    assert_eq!(final_json["detection"]["confidence"], "high");
    assert_eq!(final_json["detection"]["source"], "detection");
    assert_eq!(final_json["workspace"]["name"], "workspace");
    assert_eq!(
        final_json["flock_id"].as_str().unwrap().len(),
        26,
        "flock id is a ulid"
    );

    let config = read_config(&fixture);
    assert_eq!(config["schema_version"].as_integer(), Some(1));
    assert_eq!(config["engine"]["default"].as_str(), Some("opencode"));
    assert_eq!(
        config["engine"]["detection"]["chosen"].as_str(),
        Some("opencode")
    );
    assert_eq!(
        config["engine"]["detection"]["confidence"].as_str(),
        Some("high")
    );
    assert_eq!(
        config["engine"]["detection"]["source"].as_str(),
        Some("detection")
    );
    assert_read_only_bento(&config);
    assert_eq!(
        config["bento"]["models"]["medium"].as_str(),
        Some("fixture/real-model")
    );
    assert_eq!(
        config["setup"]["sheep"][0]["model"].as_str(),
        Some("fixture/real-model")
    );
    assert_eq!(
        config["setup"]["state"].as_str(),
        Some("done"),
        "init completes onboarding, so `sheeps` opens the tui instead of re-running the first run"
    );

    let raw = fs::read_to_string(fixture.config_path()).unwrap();
    assert!(!raw.contains("super-secret-token"));
    assert!(!raw.contains("api_key"));
    assert!(!raw.contains("prompt"));

    let created: Vec<_> = fs::read_dir(&fixture.workspace)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert!(
        created.is_empty(),
        "init must not create repository files: {created:?}"
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(fixture.config_path())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
        let dir_mode = fs::metadata(fixture.root.join("config"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700);
    }
}

#[test]
fn session_content_is_never_read_or_shown() {
    let fixture = Fixture::new("content");
    fixture.install_engine("opencode");
    fixture.auth_opencode();
    let dir = fixture.data.join("opencode/project/demo/storage/session");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("session.json"),
        r#"{"prompt":"please never print this sentence"}"#,
    )
    .unwrap();

    let output = fixture.run(&["--json"], &[]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert!(!stdout(&output).contains("never print this sentence"));
    assert!(
        !fs::read_to_string(fixture.config_path())
            .unwrap()
            .contains("never print this sentence")
    );
}

#[test]
fn forced_engine_records_flag_and_env_sources() {
    let fixture = Fixture::new("forced");
    fixture.install_engine("opencode");
    fixture.install_engine("codex");
    fixture.install_engine("claude");
    fixture.auth_opencode();
    fixture.auth_codex();
    let claude_dir = fixture.home.join(".claude");
    fs::create_dir_all(&claude_dir).unwrap();
    fs::write(
        claude_dir.join(".credentials.json"),
        r#"{"claudeAiOauth":{"accessToken":"super-secret-token"}}"#,
    )
    .unwrap();
    fixture.opencode_sessions(12, 1);

    let output = fixture.run(&["--engine", "codex", "--json"], &[]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let config = read_config(&fixture);
    assert_eq!(config["engine"]["default"].as_str(), Some("codex"));
    assert_eq!(
        config["engine"]["detection"]["source"].as_str(),
        Some("flag")
    );
    assert_eq!(config["bento"]["engine"].as_str(), Some("codex"));

    let fixture = Fixture::new("env");
    fixture.install_engine("opencode");
    fixture.install_engine("claude");
    fixture.auth_opencode();
    let claude_dir = fixture.home.join(".claude");
    fs::create_dir_all(&claude_dir).unwrap();
    fs::write(
        claude_dir.join(".credentials.json"),
        r#"{"claudeAiOauth":{"accessToken":"super-secret-token"}}"#,
    )
    .unwrap();
    let output = fixture.run(&["--json"], &[("SHEEPS_ENGINE", "claude")]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let config = read_config(&fixture);
    assert_eq!(config["engine"]["default"].as_str(), Some("claude"));
    assert_eq!(
        config["engine"]["detection"]["source"].as_str(),
        Some("env")
    );
}

#[test]
fn unknown_engine_is_invalid_usage_and_writes_nothing() {
    let fixture = Fixture::new("unknown");
    fixture.install_engine("opencode");
    fixture.auth_opencode();

    let output = fixture.run(&["--engine", "nope", "--json"], &[]);
    assert_eq!(output.status.code(), Some(2));
    let final_json = last_json(&output);
    assert_eq!(final_json["state"], "invalid");
    assert!(!fixture.config_path().exists());
}

#[test]
fn low_confidence_requires_an_explicit_choice() {
    let fixture = Fixture::new("low");
    fixture.install_engine("opencode");
    fixture.install_engine("codex");
    fixture.auth_opencode();
    fixture.auth_codex();

    let output = fixture.run(&["--no-input", "--json"], &[]);
    assert_eq!(output.status.code(), Some(3));
    let final_json = last_json(&output);
    assert_eq!(final_json["state"], "waiting_input");
    assert!(!fixture.config_path().exists());
}

#[test]
fn unauthenticated_busy_engine_is_never_recommended() {
    let fixture = Fixture::new("needs-login");
    fixture.install_engine("opencode");
    fixture.install_engine("codex");
    fixture.auth_codex();
    fixture.opencode_sessions(40, 1);
    fixture.session(".codex/sessions/rollout-one.jsonl", 1);

    let output = fixture.run(&["--no-input", "--json"], &[]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let config = read_config(&fixture);
    assert_eq!(config["engine"]["default"].as_str(), Some("codex"));
    let final_json = last_json(&output);
    assert_eq!(final_json["detection"]["state"], "single");
}

#[test]
fn blocked_and_waiting_states_write_no_config() {
    let fixture = Fixture::new("blocked");
    let output = fixture.run(&["--no-input", "--json"], &[]);
    assert_eq!(output.status.code(), Some(3));
    assert_eq!(last_json(&output)["state"], "blocked");
    assert!(!fixture.config_path().exists());

    let fixture = Fixture::new("waiting");
    fixture.install_engine("opencode");
    let output = fixture.run(&["--no-input", "--json"], &[]);
    assert_eq!(output.status.code(), Some(3));
    assert_eq!(last_json(&output)["state"], "waiting_input");
    assert!(stdout(&output).contains("needs_login"));
    assert!(!fixture.config_path().exists());
}

#[test]
fn running_init_twice_keeps_the_first_flock() {
    let fixture = Fixture::new("twice");
    fixture.install_engine("opencode");
    fixture.auth_opencode();

    let first = fixture.run(&["--no-input", "--json"], &[]);
    assert_eq!(first.status.code(), Some(0), "stderr: {}", stderr(&first));
    let before = fs::read(fixture.config_path()).unwrap();

    let second = fixture.run(&["--no-input", "--json"], &[]);
    assert_eq!(second.status.code(), Some(0), "stderr: {}", stderr(&second));
    assert_eq!(last_json(&second)["existing"], true);
    assert_eq!(fs::read(fixture.config_path()).unwrap(), before);
}

#[test]
fn shell_history_is_opt_in() {
    let fixture = Fixture::new("history");
    fixture.install_engine("opencode");
    fixture.install_engine("codex");
    fixture.auth_opencode();
    fixture.auth_codex();
    fixture.opencode_sessions(4, 10);
    fs::write(
        fixture.home.join(".zsh_history"),
        (0..20)
            .map(|index| format!(": 17000000{index}:0;opencode run --prompt secret\n"))
            .collect::<String>(),
    )
    .unwrap();

    let without = fixture.run(&["--no-input", "--json"], &[]);
    assert_eq!(
        without.status.code(),
        Some(3),
        "stderr: {}",
        stderr(&without)
    );

    let with = fixture.run(&["--no-input", "--json", "--scan-history"], &[]);
    assert_eq!(with.status.code(), Some(0), "stderr: {}", stderr(&with));
    let config = read_config(&fixture);
    assert_eq!(config["engine"]["default"].as_str(), Some("opencode"));
    let signals = config["engine"]["detection"]["signals"]
        .as_array()
        .expect("signals are stored");
    let s6 = signals
        .iter()
        .find(|signal| signal["id"].as_str() == Some("s6"))
        .expect("s6 exists");
    assert_eq!(s6["points"].as_integer(), Some(10));
    assert!(
        !fs::read_to_string(fixture.config_path())
            .unwrap()
            .contains("secret")
    );
}

#[test]
fn workspace_option_normalizes_the_name_and_resolves_the_path() {
    let fixture = Fixture::new("workspace");
    fixture.install_engine("opencode");
    fixture.auth_opencode();
    let other = fixture.root.join("My Project");
    fs::create_dir_all(&other).unwrap();

    let output = fixture.run(
        &[
            "--no-input",
            "--json",
            "--workspace",
            other.to_str().unwrap(),
        ],
        &[],
    );
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let config = read_config(&fixture);
    assert_eq!(config["workspace"]["name"].as_str(), Some("my-project"));
    assert_eq!(
        config["pasture"]["path"].as_str(),
        Some(other.canonicalize().unwrap().to_str().unwrap())
    );
    assert_eq!(config["pasture"]["machine"].as_str(), Some("laptop"));
    assert_eq!(config["pasture"]["fence"].as_str(), Some("read"));
}

#[test]
fn human_output_is_lowercase() {
    let fixture = Fixture::new("lowercase");
    fixture.install_engine("opencode");
    fixture.auth_opencode();

    let output = fixture.run(&["--no-input"], &[]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let text = stdout(&output);
    assert!(text.contains("engine      opencode"));
    assert!(text.contains("read only"));
    let labels = text.lines().filter(|line| {
        !line.contains("/tmp/")
            && !line.contains("sheeps-init-")
            && !line.trim_start().starts_with("flock")
            && !line.trim().is_empty()
    });
    for line in labels {
        assert!(
            !line.chars().any(char::is_uppercase),
            "visible line is not lowercase: {line:?}"
        );
    }
}
