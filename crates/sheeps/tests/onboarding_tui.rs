//! PTY smoke test for the dedicated first-run screen.
//!
//! The test allocates a real pseudo-terminal with `script(1)`, feeds the
//! documented one-key flow and checks the resulting config. It never touches
//! the real home: every path points at a synthetic fixture.

use std::fs;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const BIN: &str = env!("CARGO_BIN_EXE_sheeps");

struct Fixture {
    root: PathBuf,
    home: PathBuf,
    data: PathBuf,
    bin: PathBuf,
    config: PathBuf,
    workspace: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("sheeps-pty-{}-{nanos}", std::process::id()));
        let home = root.join("home");
        let data = root.join("data");
        let bin = root.join("bin");
        let config = root.join("config");
        let workspace = root.join("workspace");
        for dir in [&home, &data, &bin, &config, &workspace] {
            fs::create_dir_all(dir).unwrap();
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // Detection and the config writer refuse directories other users
            // can write to, so the fixture is independent of the umask.
            for dir in [&home, &data, &bin, &config, &workspace] {
                fs::set_permissions(dir, fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        let fixture = Self {
            root,
            home,
            data,
            bin,
            config,
            workspace,
        };
        fixture.install_engine();
        fixture.auth_opencode();
        fixture.configure_model();
        fixture
    }

    fn install_engine(&self) {
        let path = self.bin.join("opencode");
        fs::write(&path, "#!/bin/sh\necho 'opencode 1.0.0'\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = fs::metadata(&path).unwrap().permissions();
            permissions.set_mode(0o755);
            fs::set_permissions(&path, permissions).unwrap();
        }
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
        let dir = self.config.join("opencode");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("opencode.json"),
            r#"{"model":"fixture/real-model","providers":{"fixture":{"models":{"real-model":{}}}}}"#,
        )
        .unwrap();
    }

    fn config_path(&self) -> PathBuf {
        self.config.join("config.toml")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn script_available() -> bool {
    Command::new("script")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

#[test]
fn the_first_run_screen_accepts_the_one_key_flow() {
    if !script_available() {
        eprintln!("script(1) is unavailable; skipping the pty smoke test");
        return;
    }
    let fixture = Fixture::new();
    let command = format!(
        "stty rows 24 cols 80; exec '{}' onboarding --no-motion",
        BIN
    );
    let mut child = Command::new("script")
        .args(["-q", "-e", "-c", &command, "/dev/null"])
        .env_clear()
        .env("HOME", &fixture.home)
        .env("XDG_CONFIG_HOME", &fixture.config)
        .env("XDG_DATA_HOME", &fixture.data)
        .env("SHEEPS_CONFIG_DIR", &fixture.config)
        .env(
            "PATH",
            format!("{}:/usr/local/bin:/usr/bin:/bin", fixture.bin.display()),
        )
        .env("HOSTNAME", "laptop")
        .env("TERM", "xterm-256color")
        .env("NO_COLOR", "1")
        .current_dir(&fixture.workspace)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn script");

    let stdout = child.stdout.take().expect("stdout");
    let stderr = child.stderr.take().expect("stderr");
    let stdout_thread = std::thread::spawn(move || read_all(stdout));
    let stderr_thread = std::thread::spawn(move || read_all(stderr));
    let mut stdin = child.stdin.take().expect("stdin");

    let keys: [(u64, &[u8]); 13] = [
        (350, b"\r"),
        (350, b"\r"),
        (350, b"\r"),
        (350, b"\r"),
        (900, b""),
        (300, b"a terminal control plane\r"),
        (500, b"a"),
        (500, b"\r"),
        (500, b"\r"),
        (500, b"\r"),
        (500, b"\r"),
        (500, b"a"),
        (700, b"\r"),
    ];
    for (delay, bytes) in keys {
        std::thread::sleep(Duration::from_millis(delay));
        if !bytes.is_empty() {
            stdin.write_all(bytes).expect("write key");
            stdin.flush().expect("flush key");
        }
    }
    drop(stdin);

    let status = wait_with_watchdog(&mut child, Duration::from_secs(25));
    let out = stdout_thread.join().expect("stdout thread");
    let err = stderr_thread.join().expect("stderr thread");
    let text = terminal_frames(&out);
    let status = status.expect("the screen exits after the final enter");
    assert!(
        status.success(),
        "exit {status:?}\nstderr: {}\nstdout tail: {}",
        String::from_utf8_lossy(&err),
        tail(&text, 40)
    );

    assert!(text.contains("sheeps · first run"), "banner missing");
    assert!(
        text.contains("let's configure sheeps"),
        "welcome bubble missing"
    );
    assert!(text.contains("which cli do you use most? it will be my brain"));
    assert!(text.contains("bento is awake"), "activation missing");

    let config = fs::read_to_string(fixture.config_path()).expect("config written");
    assert!(config.contains("[setup]"), "{config}");
    assert!(config.contains("state = \"done\""), "{config}");
    assert!(config.contains("name = \"scout\""), "{config}");
    assert!(config.contains("cli = \"opencode\""), "{config}");
    assert!(config.contains("fixture/real-model"), "{config}");
    assert!(!config.contains("super-secret-token"));

    for line in text.lines() {
        if line.contains('/') || line.contains('~') {
            continue;
        }
        assert!(
            !line.chars().any(char::is_uppercase),
            "visible line is not lowercase: {line:?}"
        );
    }
}

fn read_all(mut stream: impl Read) -> Vec<u8> {
    let mut buffer = Vec::new();
    let _ = stream.read_to_end(&mut buffer);
    buffer
}

fn wait_with_watchdog(child: &mut Child, limit: Duration) -> Option<std::process::ExitStatus> {
    let started = Instant::now();
    loop {
        match child.try_wait().expect("try_wait") {
            Some(status) => return Some(status),
            None if started.elapsed() >= limit => {
                let _ = child.kill();
                return None;
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

fn tail(text: &str, lines: usize) -> String {
    let all = text.lines().collect::<Vec<_>>();
    all.iter()
        .skip(all.len().saturating_sub(lines))
        .copied()
        .collect::<Vec<_>>()
        .join("\n")
}

/// Reconstructs visible frames, including cursor-positioned spaces and updates.
/// Stripping escape sequences loses spaces emitted as cursor movement.
fn terminal_frames(input: &[u8]) -> String {
    let mut parser = vt100::Parser::new(
        std::num::NonZero::new(24).unwrap(),
        std::num::NonZero::new(80).unwrap(),
        0,
    );
    let mut frames = String::new();
    for chunk in input.chunks(32) {
        parser.process(chunk);
        frames.push_str(&parser.screen().contents());
        frames.push('\n');
    }
    frames
}
