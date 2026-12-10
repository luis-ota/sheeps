//! CLI wire for Browse.
//!
//! The CLI is a diagnostic fallback and a contract surface, but not the bot
//! path: every call is a process and carries no Sheeps authorization. The
//! gateway still owns authorization, handles, and artifacts. All adapter
//! logic lives in [`WireAdapter`]; this file only runs processes.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::adapter::wire::{
    CALL_DEADLINE, FIXED_TEXT_EXPRESSION, Wire, WireAdapter, WireFailure, WireResult,
};
use crate::adapter::{
    BrowseAdapter, indicates_tab_gone, is_public_primitive, restrict_environment,
    verify_profile_dir,
};
use crate::error::{BrowserError, BrowserResult};
use crate::session::BrowseTab;

/// Largest stdout accepted from one command.
const MAX_STDOUT_BYTES: usize = 8 * 1024 * 1024;

/// Largest stderr kept (and never shown).
const MAX_STDERR_BYTES: usize = 64 * 1024;

/// Result of one external command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    /// Exit code, or `None` when the process died from a signal.
    pub code: Option<i32>,
    /// Captured stdout.
    pub stdout: String,
    /// Captured stderr; never logged or returned to a bot.
    pub stderr: String,
}

/// Runner injected into the CLI wire so tests never spawn Browse.
pub trait CommandRunner: Send + Sync + 'static {
    /// Run `program` with an exact argv.
    fn run(&self, program: &Path, args: &[String]) -> BrowserResult<CommandOutput>;

    /// Run with a hard deadline. Runners without a clock ignore it.
    fn run_within(
        &self,
        program: &Path,
        args: &[String],
        _deadline: Duration,
    ) -> BrowserResult<CommandOutput> {
        self.run(program, args)
    }
}

/// Production runner using `std::process`.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemCommandRunner;

impl CommandRunner for SystemCommandRunner {
    fn run(&self, program: &Path, args: &[String]) -> BrowserResult<CommandOutput> {
        self.run_within(program, args, CALL_DEADLINE)
    }

    fn run_within(
        &self,
        program: &Path,
        args: &[String],
        deadline: Duration,
    ) -> BrowserResult<CommandOutput> {
        let mut command = Command::new(program);
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        restrict_environment(&mut command);
        // Own process group so a timeout can kill grandchildren too; a shell
        // that spawns `sleep 5` must not keep the pipes open past the deadline.
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        let mut child = command.spawn().map_err(|_| BrowserError::BrowserOffline)?;
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        // Readers send their result over a channel so the parent can stop
        // waiting at the deadline. A plain `join` would block forever when a
        // grandchild keeps the pipe open after the child exits.
        let (out_tx, out_rx) = mpsc::channel();
        let (err_tx, err_rx) = mpsc::channel();
        thread::spawn(move || {
            let _ = out_tx.send(read_capped(stdout, MAX_STDOUT_BYTES));
        });
        thread::spawn(move || {
            let _ = err_tx.send(read_capped(stderr, MAX_STDERR_BYTES));
        });
        let started = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) if started.elapsed() >= deadline => {
                    terminate(&mut child);
                    break None;
                }
                Ok(None) => thread::sleep(Duration::from_millis(10)),
                Err(_) => {
                    terminate(&mut child);
                    break None;
                }
            }
        };
        let Some(status) = status else {
            return Err(BrowserError::Timeout("command"));
        };
        let remaining = deadline.checked_sub(started.elapsed()).unwrap_or_default();
        let (stdout, stdout_over) = match out_rx.recv_timeout(remaining) {
            Ok(value) => value,
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                // The child exited but a descendant still holds stdout; kill
                // the whole group and fail at the deadline instead of hanging.
                kill_group(child.id());
                return Err(BrowserError::Timeout("command"));
            }
        };
        let remaining = deadline.checked_sub(started.elapsed()).unwrap_or_default();
        let (stderr, _) = match err_rx.recv_timeout(remaining) {
            Ok(value) => value,
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                kill_group(child.id());
                return Err(BrowserError::Timeout("command"));
            }
        };
        if stdout_over {
            return Err(BrowserError::Unavailable("cli_output"));
        }
        Ok(CommandOutput {
            code: status.code(),
            stdout,
            stderr,
        })
    }
}

/// Kill a process group by its leader id, even after the leader was reaped.
fn kill_group(pid: u32) {
    #[cfg(unix)]
    {
        let _ = Command::new("/bin/sh")
            .arg("-c")
            .arg(format!("kill -KILL -{pid} 2>/dev/null || true"))
            .status();
    }
}

/// Stop a child and everything in its process group.
fn terminate(child: &mut std::process::Child) {
    kill_group(child.id());
    let _ = child.kill();
    let _ = child.wait();
}

/// Read at most `cap` bytes; report whether more was available.
fn read_capped<R: Read>(reader: Option<R>, cap: usize) -> (String, bool) {
    let Some(mut reader) = reader else {
        return (String::new(), false);
    };
    let mut buffer = Vec::new();
    let _ = reader
        .by_ref()
        .take((cap as u64).saturating_add(1))
        .read_to_end(&mut buffer);
    let over = buffer.len() > cap;
    buffer.truncate(cap);
    (String::from_utf8_lossy(&buffer).into_owned(), over)
}

/// Browse CLI wire.
pub struct CliWire<R: CommandRunner> {
    program: PathBuf,
    runner: R,
    isolated_profile: Mutex<Option<(PathBuf, Option<String>)>>,
}

/// The CLI adapter is the generic adapter over [`CliWire`].
pub type CliBrowseAdapter<R> = WireAdapter<CliWire<R>>;

impl<R: CommandRunner> WireAdapter<CliWire<R>> {
    /// Build an adapter for an explicit `browse` binary.
    pub fn new(program: impl Into<PathBuf>, runner: R) -> Self {
        WireAdapter::with_wire(CliWire {
            program: program.into(),
            runner,
            isolated_profile: Mutex::new(None),
        })
    }

    /// Build a CLI adapter and verify dedicated `0700` per-profile isolation
    /// and Browse `0.1.5` contract via `status` readback.
    pub fn connect_isolated(
        program: impl Into<PathBuf>,
        runner: R,
        profile_dir: &Path,
    ) -> BrowserResult<Self> {
        let adapter = Self::new(program, runner);
        adapter.verify_profile_isolation(profile_dir)?;
        Ok(adapter)
    }

    /// Verify that `profile_dir` is a dedicated `0700` directory and that
    /// Browse's live status readback reports the same directory.
    pub fn verify_profile_isolation(&self, profile_dir: &Path) -> BrowserResult<()> {
        let canonical = verify_profile_dir(profile_dir)?;
        let status = self.status()?;
        crate::detect::check_version(&status.version)?;
        if !status.connected {
            return Err(BrowserError::Unavailable("profile_isolation_unproven"));
        }
        let matching_browser = status.browsers.iter().find(|browser| {
            browser.connected
                && browser
                    .profile_dir
                    .as_deref()
                    .and_then(|dir| std::fs::canonicalize(dir).ok())
                    .is_some_and(|dir| dir == canonical)
        });
        let top_level_matches = status
            .profile_dir
            .as_deref()
            .and_then(|dir| std::fs::canonicalize(dir).ok())
            .is_some_and(|dir| dir == canonical);
        if matching_browser.is_none() && !top_level_matches {
            return Err(BrowserError::Unavailable("profile_isolation_unproven"));
        }
        *self
            .wire()
            .isolated_profile
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = Some((
            canonical,
            matching_browser.map(|browser| browser.id.clone()),
        ));
        Ok(())
    }

    /// Binary used by this adapter.
    pub fn program(&self) -> &Path {
        &self.wire().program
    }
}

impl<R: CommandRunner> CliWire<R> {
    fn execute(
        &self,
        tool: &str,
        arguments: &Value,
        output: Option<&Path>,
        deadline: Duration,
    ) -> WireResult<Value> {
        // The CLI takes its arguments as argv, where every local user can read
        // them. Any tool that carries a typed value (fill, type, press, select,
        // drag, upload) therefore never uses this wire; the MCP wire carries
        // them over a private pipe instead.
        if carries_argv_secret(tool, arguments) {
            return Err(WireFailure::before_send(BrowserError::Unavailable(
                "cli_argv_secret",
            )));
        }
        let mut argv = vec![tool.to_owned()];
        if let Some((ref dir, _)) = *self
            .isolated_profile
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
        {
            argv.push("--profile-dir".to_owned());
            argv.push(dir.to_string_lossy().into_owned());
        }
        if let Some(path) = output {
            argv.push("--path".to_owned());
            argv.push(path.to_string_lossy().into_owned());
        }
        argv.push("--json".to_owned());
        argv.push(
            serde_json::to_string(arguments)
                .map_err(|_| WireFailure::before_send(BrowserError::Internal("cli_serialize")))?,
        );
        let result = self
            .runner
            .run_within(&self.program, &argv, deadline)
            .map_err(|error| match error {
                // The process never started.
                BrowserError::BrowserOffline => WireFailure::before_send(error),
                other => WireFailure::after_send(other),
            })?;
        if result.code != Some(0) {
            // A close whose error names a missing tab is definite enough to
            // forget the handle; every other non-zero exit stays a failure.
            if indicates_tab_gone(&[result.stdout.as_str(), result.stderr.as_str()].concat()) {
                return Err(WireFailure::after_send(BrowserError::TabGone));
            }
            return Err(WireFailure::after_send(BrowserError::AdapterFailure {
                operation: operation_name(tool),
                retryable: false,
            }));
        }
        parse_stdout(&result.stdout, tool).map_err(WireFailure::after_send)
    }
}

impl<R: CommandRunner> Wire for CliWire<R> {
    fn call(
        &self,
        primitive: &str,
        arguments: Value,
        output: Option<&Path>,
        deadline: Duration,
    ) -> WireResult<Value> {
        if !cli_accepts_primitive(primitive, &arguments) {
            return Err(WireFailure::before_send(BrowserError::Unavailable(
                "cli_argv_secret",
            )));
        }
        self.execute(primitive, &arguments, output, deadline)
    }

    fn fixed_text(
        &self,
        tab: BrowseTab,
        max_chars: usize,
        deadline: Duration,
    ) -> WireResult<Value> {
        // The one internal primitive: a fixed expression, never caller input.
        self.execute(
            "eval",
            &json!({
                "tab": tab.value(),
                "expression": FIXED_TEXT_EXPRESSION,
                "maxChars": max_chars
            }),
            None,
            deadline,
        )
    }

    fn supports(&self, primitive: &str) -> bool {
        is_public_primitive(primitive)
    }

    fn profile_isolation_proven(&self, profile: &crate::profile::ProfileBinding) -> bool {
        let guard = self
            .isolated_profile
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let Some((ref dir, ref bound_browser)) = *guard else {
            return false;
        };
        if verify_profile_dir(dir).is_err() {
            return false;
        }
        match (bound_browser.as_deref(), profile.browser_id()) {
            (Some(bound), Some(requested)) => bound == requested,
            _ => true,
        }
    }
}

/// Whether a tool would place a secret or private value in argv.
///
/// The CLI serializes every argument into `--json`, where any local user can
/// read it. Therefore only a small fixed surface is accepted: primitives that
/// carry no page- or model-derived value at all. Navigation, waits, typed
/// actions, captures, and handoff reasons are refused before spawn even when
/// they do not match a known secret field name.
fn carries_argv_secret(tool: &str, _arguments: &Value) -> bool {
    !CLI_FIXED_PRIMITIVES.contains(&tool)
}

/// Primitives whose CLI arguments contain only opaque numbers and fixed
/// keywords. `eval` is reached solely through [`Wire::fixed_text`], which uses
/// a constant expression and never a caller-provided value.
const CLI_FIXED_PRIMITIVES: [&str; 8] = [
    "status",
    "tabs",
    "snapshot",
    "screenshot",
    "click",
    "hover",
    "scroll",
    "eval",
];

fn cli_accepts_primitive(tool: &str, arguments: &Value) -> bool {
    // `tabs` carries an opaque run group; `click`/`hover` carry an opaque
    // snapshot reference. These are identifiers, not private values.
    if !CLI_FIXED_PRIMITIVES.contains(&tool) {
        return false;
    }
    // Defense in depth: refuse any primitive that somehow gained a value-bearing
    // field, including page-derived wait conditions (`url`, `selector`, `text`)
    // and free-form coordinates or handoff reasons.
    !arguments.as_object().is_some_and(|object| {
        object.keys().any(|key| {
            matches!(
                key.as_str(),
                "value" | "text" | "key" | "from" | "to" | "url" | "selector" | "reason"
            )
        })
    })
}

fn operation_name(name: &str) -> &'static str {
    match name {
        "status" => "status",
        "navigate" => "navigate",
        "tabs" => "tabs",
        "snapshot" => "snapshot",
        "screenshot" => "screenshot",
        "wait_for" => "wait",
        "upload" => "upload",
        "handoff" => "handoff",
        "network" => "capture_network",
        "console" => "capture_console",
        "recording" => "record",
        "eval" => "read",
        _ => "browse",
    }
}

fn parse_stdout(stdout: &str, tool: &str) -> BrowserResult<Value> {
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return Ok(json!({}));
    }
    if let Ok(value) = serde_json::from_str(trimmed) {
        return Ok(value);
    }
    if let Some(line) = trimmed.lines().rev().find(|line| line.starts_with('{')) {
        if let Ok(value) = serde_json::from_str(line) {
            return Ok(value);
        }
    }
    Err(BrowserError::AdapterFailure {
        operation: operation_name(tool),
        retryable: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapter::{ActAction, AdapterAction, AdapterOpen, BrowseAdapter, SensitiveString};
    use std::sync::{Arc, Mutex};

    #[derive(Clone)]
    struct FakeRunner {
        output: CommandOutput,
        calls: Arc<Mutex<Vec<Vec<String>>>>,
    }

    impl FakeRunner {
        fn new(output: &str) -> Self {
            Self {
                output: CommandOutput {
                    code: Some(0),
                    stdout: output.to_owned(),
                    stderr: String::new(),
                },
                calls: Arc::new(Mutex::new(Vec::new())),
            }
        }

        fn calls(&self) -> Vec<Vec<String>> {
            self.calls
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .clone()
        }
    }

    impl CommandRunner for FakeRunner {
        fn run(&self, _program: &Path, args: &[String]) -> BrowserResult<CommandOutput> {
            self.calls
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .push(args.to_vec());
            Ok(self.output.clone())
        }
    }

    struct Hanging;

    impl CommandRunner for Hanging {
        fn run(&self, _program: &Path, _args: &[String]) -> BrowserResult<CommandOutput> {
            Err(BrowserError::Timeout("command"))
        }
    }

    #[test]
    fn cli_never_places_any_open_url_in_argv() {
        let runner = FakeRunner::new(r#"{"tab":7,"url":"https://example.com","title":"T"}"#);
        let adapter = CliBrowseAdapter::new("/usr/bin/browse", runner.clone());
        let error = adapter
            .open(&AdapterOpen {
                url: "https://example.com".into(),
                read_only: true,
                group: "run".into(),
                allowed_origins: vec!["https://example.com".into()],
                browser_id: "chrome-1".into(),
                profile_dir: PathBuf::new(),
            })
            .unwrap_err();
        assert_eq!(error, BrowserError::Unavailable("cli_argv_secret"));
        assert!(runner.calls().is_empty());
    }

    #[test]
    fn token_bearing_open_urls_are_refused_before_argv() {
        for url in [
            "https://example.com/secret-123456",
            "https://example.com/invoices?token=abc",
            "https://user@example.com/",
            "https://example.com/a%3Ftoken=abc",
        ] {
            let runner = FakeRunner::new("{}");
            let adapter = CliBrowseAdapter::new("/usr/bin/browse", runner.clone());
            let error = adapter
                .open(&AdapterOpen {
                    url: url.into(),
                    read_only: true,
                    group: "run".into(),
                    allowed_origins: vec!["https://example.com".into()],
                    browser_id: "chrome-1".into(),
                    profile_dir: PathBuf::new(),
                })
                .unwrap_err();
            assert_eq!(error, BrowserError::Unavailable("cli_argv_secret"));
            assert!(runner.calls().is_empty(), "spawned for {url}");
        }
    }

    #[test]
    fn value_bearing_tools_are_refused_before_argv() {
        for action in [
            ActAction::Fill,
            ActAction::Type,
            ActAction::Select,
            ActAction::Drag,
        ] {
            let runner = FakeRunner::new("{}");
            let adapter = CliBrowseAdapter::new("/usr/bin/browse", runner.clone());
            let error = adapter
                .act(
                    BrowseTab::new(1),
                    &AdapterAction {
                        action,
                        reference: "#field".into(),
                        role: None,
                        name: None,
                        value: Some(SensitiveString::new("hunter2")),
                        key: None,
                    },
                )
                .unwrap_err();
            assert_eq!(
                error,
                BrowserError::Unavailable("cli_argv_secret"),
                "accepted {action:?}"
            );
            // Nothing was spawned, so the secret never reached a process list.
            assert!(runner.calls().is_empty());
        }
    }

    #[test]
    fn press_is_refused_before_argv_too() {
        let runner = FakeRunner::new("{}");
        let adapter = CliBrowseAdapter::new("/usr/bin/browse", runner.clone());
        let error = adapter
            .act(
                BrowseTab::new(1),
                &AdapterAction {
                    action: ActAction::Press,
                    reference: "#field".into(),
                    role: None,
                    name: None,
                    value: None,
                    key: Some("Enter".into()),
                },
            )
            .unwrap_err();
        assert_eq!(error, BrowserError::Unavailable("cli_argv_secret"));
        assert!(runner.calls().is_empty());
    }

    #[test]
    fn wait_for_with_a_token_bearing_url_never_reaches_argv() {
        use crate::adapter::WaitCondition;
        let runner = FakeRunner::new("{}");
        let adapter = CliBrowseAdapter::new("/usr/bin/browse", runner.clone());
        let url = "https://example.com/callback?token=sentinel-secret";
        let error = adapter
            .wait(
                BrowseTab::new(1),
                &WaitCondition::UrlContains(url.to_owned()),
                1_000,
            )
            .unwrap_err();
        assert_eq!(error, BrowserError::Unavailable("cli_argv_secret"));
        assert!(runner.calls().is_empty(), "spawned with token in argv");
        assert!(carries_argv_secret("wait_for", &json!({"url": url})));
    }

    #[test]
    fn read_text_calls_eval_internally_but_not_publicly() {
        let runner = FakeRunner::new(r#"{"result":"hello"}"#);
        let adapter = CliBrowseAdapter::new("/usr/bin/browse", runner.clone());
        let text = adapter.read_text(BrowseTab::new(2), 1_024).unwrap();
        assert_eq!(text.text, "hello");
        let calls = runner.calls();
        let eval = calls
            .iter()
            .find(|call| call.first().is_some_and(|name| name == "eval"))
            .expect("read must call the fixed expression");
        assert!(eval.join(" ").contains("document.body"));
        assert!(!is_public_primitive("eval"));
        assert!(!adapter.wire().supports("eval"));
    }

    #[test]
    fn nonzero_exit_is_a_sanitized_failure() {
        let runner = FakeRunner {
            output: CommandOutput {
                code: Some(2),
                stdout: String::new(),
                stderr: "secret page output".into(),
            },
            calls: Arc::new(Mutex::new(Vec::new())),
        };
        let adapter = CliBrowseAdapter::new("/usr/bin/browse", runner);
        let error = adapter.status().unwrap_err();
        assert_eq!(
            error,
            BrowserError::AdapterFailure {
                operation: "status",
                retryable: false
            }
        );
        assert!(!error.to_string().contains("secret"));
    }

    #[test]
    fn a_failed_click_after_spawn_is_ambiguous() {
        let runner = FakeRunner {
            output: CommandOutput {
                code: Some(1),
                stdout: String::new(),
                stderr: String::new(),
            },
            calls: Arc::new(Mutex::new(Vec::new())),
        };
        let adapter = CliBrowseAdapter::new("/usr/bin/browse", runner);
        let error = adapter
            .act(
                BrowseTab::new(1),
                &AdapterAction {
                    action: ActAction::Click,
                    reference: "e1".into(),
                    role: None,
                    name: None,
                    value: None,
                    key: None,
                },
            )
            .unwrap_err();
        assert_eq!(error, BrowserError::AmbiguousResult("act"));
    }

    #[test]
    fn a_missing_binary_is_a_pre_send_failure_even_for_mutations() {
        struct Missing;
        impl CommandRunner for Missing {
            fn run(&self, _program: &Path, _args: &[String]) -> BrowserResult<CommandOutput> {
                Err(BrowserError::BrowserOffline)
            }
        }
        let adapter = CliBrowseAdapter::new("/missing/browse", Missing);
        let error = adapter.close_tab(BrowseTab::new(1)).unwrap_err();
        assert_eq!(error, BrowserError::BrowserOffline);
    }

    #[test]
    fn a_timed_out_mutation_is_ambiguous() {
        let adapter = CliBrowseAdapter::new("/usr/bin/browse", Hanging);
        let error = adapter.close_tab(BrowseTab::new(1)).unwrap_err();
        assert_eq!(error, BrowserError::AmbiguousResult("tabs"));
    }

    #[test]
    fn stdout_with_a_log_prefix_uses_the_last_json_line() {
        let value = parse_stdout("warn: something\n{\"ok\":true}\n", "status").unwrap();
        assert_eq!(value["ok"], true);
    }

    #[test]
    fn capped_reader_reports_overflow() {
        let (text, over) = read_capped(Some(&b"abcdef"[..]), 4);
        assert_eq!(text, "abcd");
        assert!(over);
        let (text, over) = read_capped(Some(&b"abc"[..]), 4);
        assert_eq!(text, "abc");
        assert!(!over);
    }

    #[cfg(unix)]
    #[test]
    fn system_runner_kills_a_process_that_overruns_its_deadline() {
        let started = Instant::now();
        let error = SystemCommandRunner
            .run_within(
                Path::new("/bin/sh"),
                &["-c".to_owned(), "sleep 5".to_owned()],
                Duration::from_millis(100),
            )
            .unwrap_err();
        assert_eq!(error, BrowserError::Timeout("command"));
        assert!(started.elapsed() < Duration::from_secs(4));
    }

    #[cfg(unix)]
    #[test]
    fn a_grandchild_holding_the_pipe_cannot_exceed_the_deadline() {
        let started = Instant::now();
        let error = SystemCommandRunner
            .run_within(
                Path::new("/bin/sh"),
                &["-c".to_owned(), "(sleep 5) & echo hi".to_owned()],
                Duration::from_millis(200),
            )
            .unwrap_err();
        assert_eq!(error, BrowserError::Timeout("command"));
        // The child exits at once but the grandchild holds stdout; the runner
        // must return near the deadline, never after the five-second sleep.
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[cfg(unix)]
    #[test]
    fn system_runner_does_not_leak_the_environment() {
        // Cargo sets this variable for every test process; the child must not
        // inherit it because it is not on the allowlist.
        assert!(std::env::var_os("CARGO_MANIFEST_DIR").is_some());
        let output = SystemCommandRunner
            .run_within(
                Path::new("/bin/sh"),
                &[
                    "-c".to_owned(),
                    "echo \"${CARGO_MANIFEST_DIR:-clean}\"".to_owned(),
                ],
                Duration::from_secs(5),
            )
            .unwrap();
        assert_eq!(output.stdout.trim(), "clean");
    }

    #[cfg(unix)]
    #[test]
    fn cli_connect_isolated_verifies_0700_dir_and_readback() {
        use std::os::unix::fs::PermissionsExt;
        use ulid::Ulid;

        let dir = std::env::temp_dir().join(format!("sheeps-cli-iso-{}", Ulid::new()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();

        let status_json = format!(
            r#"{{"version":"0.1.5","connected":true,"browsers":[{{"id":"cli-chrome","connected":true,"profileDir":"{}"}}]}}"#,
            dir.display()
        );
        let runner = FakeRunner::new(&status_json);
        let adapter = CliBrowseAdapter::connect_isolated("/usr/bin/browse", runner, &dir).unwrap();
        let bot = sheeps_core::ids::BotId::from_ulid(Ulid::new());
        let run = sheeps_core::ids::RunId::from_ulid(Ulid::new());
        let binding = crate::profile::ProfileBinding::new(
            crate::profile::ProfileId::for_run(run),
            crate::profile::ProfileKind::EphemeralRun,
            Some(bot),
            "ws",
            crate::profile::DataClass::Public,
            false,
            false,
        )
        .unwrap()
        .with_browser("cli-chrome");
        assert!(adapter.profile_isolation_proven(&binding));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
