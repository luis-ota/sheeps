//! End-to-end CLI and headless/PTY tests for `sheeps` under `NO_COLOR=1 TERM=dumb`.
//!
//! Exercises the compiled binary against isolated temporary XDG directories
//! without touching the user's home or host `herdr-core` runtime sockets.

use std::fs;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const BIN: &str = env!("CARGO_BIN_EXE_sheeps");

struct IsolatedEnv {
    root: PathBuf,
    home: PathBuf,
    config: PathBuf,
    data: PathBuf,
    state: PathBuf,
    runtime: PathBuf,
    workspace: PathBuf,
}

impl IsolatedEnv {
    fn new(label: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("sheeps-e2e-{label}-{}-{nanos}", std::process::id()));
        let home = root.join("home");
        let config = root.join("config");
        let data = root.join("data");
        let state = root.join("state");
        let runtime = root.join("runtime");
        let workspace = root.join("workspace");
        for dir in [&home, &config, &data, &state, &runtime, &workspace] {
            fs::create_dir_all(dir).unwrap();
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for dir in [&home, &config, &data, &state, &workspace] {
                fs::set_permissions(dir, fs::Permissions::from_mode(0o755)).unwrap();
            }
            fs::set_permissions(&runtime, fs::Permissions::from_mode(0o700)).unwrap();
        }
        Self {
            root,
            home,
            config,
            data,
            state,
            runtime,
            workspace,
        }
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(BIN);
        self.apply_env(&mut cmd);
        cmd
    }

    fn apply_env(&self, cmd: &mut Command) {
        cmd.env_remove("SHEEPS_CONFIG_DIR")
            .env_remove("SHEEPS_LEADER")
            .env_remove("HERDR_SOCKET")
            .env_remove("HERDR_RUNTIME_DIR")
            .env("NO_COLOR", "1")
            .env("TERM", "dumb")
            .env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", &self.config)
            .env("XDG_DATA_HOME", &self.data)
            .env("XDG_STATE_HOME", &self.state)
            .env("XDG_RUNTIME_DIR", &self.runtime);
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command()
            .args(args)
            .stdin(Stdio::null())
            .output()
            .expect("spawn sheeps binary")
    }
}

impl Drop for IsolatedEnv {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn contains_ansi_escape(text: &str) -> bool {
    text.contains('\x1b')
}

#[test]
fn cli_version_and_help_respect_no_color_dumb_term() {
    let env = IsolatedEnv::new("version-help");

    let version = env.run(&["--version"]);
    assert!(
        version.status.success(),
        "sheeps --version failed: {}",
        String::from_utf8_lossy(&version.stderr)
    );
    let version_out = String::from_utf8_lossy(&version.stdout);
    assert!(
        version_out.contains("sheeps") && version_out.contains(env!("CARGO_PKG_VERSION")),
        "unexpected --version output: {version_out:?}"
    );
    assert!(
        !contains_ansi_escape(&version_out),
        "--version leaked ANSI escapes under NO_COLOR=1 TERM=dumb"
    );

    let help = env.run(&["--help"]);
    assert!(
        help.status.success(),
        "sheeps --help failed: {}",
        String::from_utf8_lossy(&help.stderr)
    );
    let help_out = String::from_utf8_lossy(&help.stdout);
    for expected in ["usage: sheeps", "tui", "chat", "doctor", "serve", "init"] {
        assert!(
            help_out.contains(expected),
            "--help missing {expected:?}:\n{help_out}"
        );
    }
    assert!(
        !contains_ansi_escape(&help_out),
        "--help leaked ANSI escapes under NO_COLOR=1 TERM=dumb"
    );

    let chat_help = env.run(&["chat", "--help"]);
    assert!(chat_help.status.success());
    let chat_help_out = String::from_utf8_lossy(&chat_help.stdout);
    assert!(chat_help_out.contains("usage: sheeps chat"));
    assert!(chat_help_out.contains("--plain"));

    let tui_help = env.run(&["tui", "--help"]);
    assert!(tui_help.status.success());
    let tui_help_out = String::from_utf8_lossy(&tui_help.stdout);
    assert!(tui_help_out.contains("usage: sheeps tui"));
    assert!(tui_help_out.contains("--plain"));
}

#[test]
fn doctor_json_reports_store_chat_memory_and_subsystems() {
    let env = IsolatedEnv::new("doctor-json");
    let out = env.run(&["doctor", "--json"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !contains_ansi_escape(&stdout),
        "doctor --json leaked ANSI escapes: {stdout:?}"
    );
    assert!(
        out.status.code().is_some_and(|code| code == 0 || code == 1),
        "unexpected doctor exit code {:?}; stderr={stderr}",
        out.status.code()
    );

    let report: serde_json::Value = serde_json::from_str(&stdout)
        .unwrap_or_else(|err| panic!("doctor --json emitted invalid JSON ({err}):\n{stdout}"));
    assert!(
        report["healthy"].is_boolean(),
        "missing boolean healthy field: {report}"
    );
    assert_eq!(
        report["binary"].as_str(),
        Some(format!("sheeps v{}", env!("CARGO_PKG_VERSION")).as_str())
    );
    assert_eq!(report["store"]["ok"].as_bool(), Some(true));
    assert_eq!(report["memory"]["fts5_ok"].as_bool(), Some(true));
    assert!(report["herdr_core"].is_object());
    assert!(report["capataz"].is_object());
    assert!(report["browser"]["pinned_version"].is_string());
    assert_eq!(report["agy"]["read_only"].as_bool(), Some(true));

    let adapters = report["chat"]["adapters"]
        .as_array()
        .expect("chat.adapters must be an array");
    for expected in ["opencode", "codex", "claude", "agy"] {
        assert!(
            adapters
                .iter()
                .any(|entry| entry.as_str() == Some(expected)),
            "chat.adapters missing {expected:?}: {adapters:?}"
        );
    }
}

#[test]
fn non_interactive_first_run_and_headless_bench() {
    let env = IsolatedEnv::new("headless");

    // Without a TTY and with pending onboarding, `sheeps` exits cleanly with code 3.
    let first_run = env.run(&["--no-intro"]);
    assert_eq!(
        first_run.status.code(),
        Some(3),
        "expected exit code 3 for non-interactive first run, got {:?}; stderr={}",
        first_run.status.code(),
        String::from_utf8_lossy(&first_run.stderr)
    );
    let first_run_err = String::from_utf8_lossy(&first_run.stderr);
    assert!(
        first_run_err.contains("first run needs a terminal"),
        "unexpected non-interactive first-run message: {first_run_err:?}"
    );

    // `sheeps bench --plain` exercises the Ratatui TestBackend headlessly without a TTY.
    let bench = env.run(&["bench", "--samples", "2", "--bots", "2", "--plain"]);
    assert!(
        bench.status.success(),
        "sheeps bench --plain failed: {}",
        String::from_utf8_lossy(&bench.stderr)
    );
    let bench_out = String::from_utf8_lossy(&bench.stdout);
    assert!(
        bench_out.contains("sheeps bench"),
        "unexpected bench output: {bench_out:?}"
    );
    assert!(
        !contains_ansi_escape(&bench_out),
        "sheeps bench --plain leaked ANSI escapes under NO_COLOR=1 TERM=dumb"
    );

    // `sheeps chat` without a TTY fails raw-mode initialization cleanly without panicking.
    let cwd = env.workspace.to_string_lossy().into_owned();
    let chat_no_tty = env.run(&["chat", "--plain", "--cwd", &cwd]);
    assert!(
        !chat_no_tty.status.success(),
        "sheeps chat without a TTY should return a non-zero exit code"
    );
    let chat_err = String::from_utf8_lossy(&chat_no_tty.stderr);
    assert!(
        !chat_err.contains("panicked at"),
        "sheeps chat panicked without a TTY: {chat_err}"
    );
}

fn script_available() -> bool {
    Command::new("script")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

fn wait_for_exit(child: &mut Child, timeout: Duration) -> Option<std::process::ExitStatus> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return Some(status);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn chat_pty_opens_under_no_color_dumb_and_quits_cleanly() {
    if !script_available() {
        eprintln!("script(1) is unavailable; skipping chat PTY test");
        return;
    }

    let env = IsolatedEnv::new("chat-pty");
    let transcript = env.root.join("chat-pty.log");
    let shell_cmd = format!(
        "{BIN} chat --plain --cwd {}",
        env.workspace.to_string_lossy()
    );
    let mut cmd = Command::new("script");
    cmd.args(["-q", "-e", "-c", &shell_cmd])
        .arg(&transcript)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    env.apply_env(&mut cmd);

    let mut child = cmd.spawn().expect("spawn script(1) for sheeps chat");
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();

    // Give the chat TUI a moment to initialize, request `/help`, then quit with Ctrl+Q.
    std::thread::sleep(Duration::from_millis(600));
    let _ = stdin.write_all(b"/help\r");
    let _ = stdin.flush();
    std::thread::sleep(Duration::from_millis(250));
    let _ = stdin.write_all(b"\x11");
    let _ = stdin.flush();
    drop(stdin);

    let status = match wait_for_exit(&mut child, Duration::from_secs(10)) {
        Some(status) => status,
        None => {
            let _ = child.kill();
            let _ = child.wait();
            panic!("sheeps chat PTY did not exit within timeout after Ctrl+Q");
        }
    };

    let mut captured = Vec::new();
    let _ = stdout.read_to_end(&mut captured);
    assert!(
        status.success(),
        "sheeps chat PTY exited with {:?}; output:\n{}",
        status.code(),
        String::from_utf8_lossy(&captured)
    );
}
