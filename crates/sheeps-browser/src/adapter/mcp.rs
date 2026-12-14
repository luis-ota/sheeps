//! Long-lived MCP wire for Browse.
//!
//! The wire owns the child process and the MCP session. The bot never sees
//! the process, the relay token, the MCP catalog, or arbitrary `eval`. Text
//! extraction uses one fixed expression owned by this wire. All adapter logic
//! lives in [`WireAdapter`].
//!
//! The stdio channel is single-flight: a long handoff holds it. Other calls
//! wait only until their own deadline and then fail with `E_BUSY` instead of
//! blocking the coordinator. Multiplexing is tracked in `GAPS.md`.

use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Mutex, MutexGuard, TryLockError};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::adapter::wire::{
    CALL_DEADLINE, FIXED_TEXT_EXPRESSION, Wire, WireAdapter, WireFailure, WireResult,
};
use crate::adapter::{
    BrowseAdapter, REQUIRED_PRIMITIVES, content_text, indicates_tab_gone, is_public_primitive,
    restrict_environment, verify_profile_dir,
};
use crate::error::{BrowserError, BrowserResult};
use crate::session::BrowseTab;

/// Maximum JSON line accepted from the MCP child.
const MAX_LINE_BYTES: usize = 8 * 1024 * 1024;

/// Messages skipped while waiting for one response id.
const MAX_SKIPPED_MESSAGES: usize = 128;

/// A JSON-lines transport. Tests inject a scripted implementation.
///
/// The channel is single-flight per cell: a caller that cannot take the cell
/// before its deadline fails with `Busy` before sending. Multiplexing is not
/// implemented and is tracked in `GAPS.md`.
pub trait McpTransport: Send + 'static {
    /// Send one JSON line without the trailing newline requirement.
    fn send_line(&mut self, line: &str) -> BrowserResult<()>;

    /// Send one JSON line before `timeout`. Transports without a clock fall
    /// back to `send_line`; a timeout means the line may have been sent.
    fn send_line_within(&mut self, line: &str, _timeout: Duration) -> BrowserResult<()> {
        self.send_line(line)
    }

    /// Receive one JSON line.
    fn recv_line(&mut self) -> BrowserResult<String>;

    /// Receive one JSON line before `timeout`. Transports without a clock
    /// fall back to `recv_line`.
    fn recv_line_within(&mut self, _timeout: Duration) -> BrowserResult<String> {
        self.recv_line()
    }

    /// Close the transport and reap the child.
    fn close(&mut self) -> BrowserResult<()>;
}

enum Incoming {
    Line(String),
    Eof,
    TooLarge,
    Failed,
}

/// `browse mcp` over stdio, read by a thread so every receive has a deadline
/// and written by a thread so every send has one too.
pub struct StdioMcpTransport {
    child: Child,
    writer: mpsc::Sender<(String, mpsc::Sender<BrowserResult<()>>)>,
    lines: Receiver<Incoming>,
}

impl StdioMcpTransport {
    /// Spawn `program mcp` with a cleared, allowlisted environment.
    ///
    /// The relay token is never read or passed here; Browse reads its own
    /// private token file. Dangerous environment switches cannot leak in
    /// because nothing outside the allowlist is inherited.
    pub fn spawn(program: &Path, args: &[String]) -> BrowserResult<Self> {
        let mut command = Command::new(program);
        command
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        restrict_environment(&mut command);
        // Own process group: a close or a crash must be able to kill the whole
        // Browse tree, including helpers it spawned.
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        let mut child = command.spawn().map_err(|_| BrowserError::BrowserOffline)?;
        let stdin = child
            .stdin
            .take()
            .ok_or(BrowserError::Unavailable("mcp_stdin"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or(BrowserError::Unavailable("mcp_stdout"))?;
        let (sender, lines) = mpsc::channel();
        thread::Builder::new()
            .name("sheeps-browser-mcp-reader".to_owned())
            .spawn(move || {
                let mut reader = BufReader::new(stdout);
                loop {
                    let mut line = String::new();
                    let message = match reader
                        .by_ref()
                        .take((MAX_LINE_BYTES as u64) + 1)
                        .read_line(&mut line)
                    {
                        Ok(0) => Incoming::Eof,
                        Ok(_) if line.len() > MAX_LINE_BYTES => Incoming::TooLarge,
                        Ok(_) => Incoming::Line(line.trim_end().to_owned()),
                        Err(_) => Incoming::Failed,
                    };
                    let stop = !matches!(message, Incoming::Line(_));
                    if sender.send(message).is_err() || stop {
                        break;
                    }
                }
            })
            .map_err(|_| BrowserError::Unavailable("mcp_reader"))?;
        // Writes go through a thread too: a full pipe or a stuck child must not
        // block the coordinator past the call deadline.
        let (writer, jobs) = mpsc::channel::<(String, mpsc::Sender<BrowserResult<()>>)>();
        thread::Builder::new()
            .name("sheeps-browser-mcp-writer".to_owned())
            .spawn(move || {
                let mut stdin = stdin;
                while let Ok((line, ack)) = jobs.recv() {
                    let result = stdin
                        .write_all(line.as_bytes())
                        .and_then(|()| stdin.write_all(b"\n"))
                        .and_then(|()| stdin.flush())
                        .map_err(|_| BrowserError::BrowserOffline);
                    let failed = result.is_err();
                    let _ = ack.send(result);
                    if failed {
                        break;
                    }
                }
            })
            .map_err(|_| BrowserError::Unavailable("mcp_writer"))?;
        Ok(Self {
            child,
            writer,
            lines,
        })
    }

    /// Spawn `program` bound to a verified `0700` per-profile directory.
    pub fn spawn_for_profile(
        program: &Path,
        args: &[String],
        profile_dir: &Path,
    ) -> BrowserResult<Self> {
        let verified = verify_profile_dir(profile_dir)?;
        let mut isolated_args = args.to_vec();
        isolated_args.push("--profile-dir".to_owned());
        isolated_args.push(verified.to_string_lossy().into_owned());
        Self::spawn(program, &isolated_args)
    }
}

impl McpTransport for StdioMcpTransport {
    fn send_line(&mut self, line: &str) -> BrowserResult<()> {
        self.send_line_within(line, CALL_DEADLINE)
    }

    fn send_line_within(&mut self, line: &str, timeout: Duration) -> BrowserResult<()> {
        let (ack, result) = mpsc::channel();
        self.writer
            .send((line.to_owned(), ack))
            .map_err(|_| BrowserError::BrowserOffline)?;
        match result.recv_timeout(timeout) {
            Ok(result) => result,
            Err(RecvTimeoutError::Timeout) => Err(BrowserError::Timeout("mcp_write")),
            Err(RecvTimeoutError::Disconnected) => Err(BrowserError::BrowserOffline),
        }
    }

    fn recv_line(&mut self) -> BrowserResult<String> {
        self.recv_line_within(CALL_DEADLINE)
    }

    fn recv_line_within(&mut self, timeout: Duration) -> BrowserResult<String> {
        match self.lines.recv_timeout(timeout) {
            Ok(Incoming::Line(line)) => Ok(line),
            Ok(Incoming::TooLarge) => Err(BrowserError::Unavailable("mcp_line_too_large")),
            Ok(Incoming::Eof | Incoming::Failed) => Err(BrowserError::BrowserOffline),
            Err(RecvTimeoutError::Timeout) => Err(BrowserError::Timeout("mcp")),
            Err(RecvTimeoutError::Disconnected) => Err(BrowserError::BrowserOffline),
        }
    }

    fn close(&mut self) -> BrowserResult<()> {
        terminate(&mut self.child);
        Ok(())
    }
}

impl Drop for StdioMcpTransport {
    fn drop(&mut self) {
        terminate(&mut self.child);
    }
}

/// Kill a child and everything in its process group.
fn terminate(child: &mut Child) {
    #[cfg(unix)]
    {
        // `process_group(0)` made the child its own group leader, so the
        // negative pid reaches the whole tree.
        let _ = Command::new("/bin/sh")
            .arg("-c")
            .arg(format!("kill -KILL -{} 2>/dev/null || true", child.id()))
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[derive(Debug, Clone)]
struct VerifiedProfile {
    dir: PathBuf,
    browser_id: Option<String>,
}

/// MCP JSON-RPC wire that filters the Browse catalog.
pub struct McpWire<T: McpTransport> {
    transport: Mutex<T>,
    next_id: AtomicU64,
    tools: BTreeSet<String>,
    version: String,
    isolated_profile: Mutex<Option<VerifiedProfile>>,
}

/// The MCP adapter is the generic adapter over [`McpWire`].
pub type McpBrowseAdapter<T> = WireAdapter<McpWire<T>>;

impl<T: McpTransport> WireAdapter<McpWire<T>> {
    /// Perform the MCP handshake and load the filtered catalog.
    pub fn connect(transport: T) -> BrowserResult<Self> {
        Ok(WireAdapter::with_wire(McpWire::connect(transport)?))
    }

    /// Connect and verify dedicated `0700` per-profile isolation via status
    /// readback against Browse.
    pub fn connect_isolated(transport: T, profile_dir: &Path) -> BrowserResult<Self> {
        let adapter = Self::connect(transport)?;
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
        let verified = VerifiedProfile {
            dir: canonical,
            browser_id: matching_browser.map(|browser| browser.id.clone()),
        };
        *self
            .wire()
            .isolated_profile
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = Some(verified);
        Ok(())
    }

    /// Filtered tool names; `eval` and friends are never present.
    pub fn tools(&self) -> Vec<String> {
        self.wire().tools.iter().cloned().collect()
    }

    /// Version reported during initialization.
    pub fn version(&self) -> &str {
        &self.wire().version
    }
}

impl<T: McpTransport> McpWire<T> {
    /// Handshake with a transport.
    pub fn connect(transport: T) -> BrowserResult<Self> {
        let mut wire = Self {
            transport: Mutex::new(transport),
            next_id: AtomicU64::new(0),
            tools: BTreeSet::new(),
            version: String::new(),
            isolated_profile: Mutex::new(None),
        };
        let initialized = wire
            .request(
                "initialize",
                json!({
                    "protocolVersion": "2025-06-18",
                    "capabilities": {},
                    "clientInfo": {
                        "name": "sheeps-browser",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }),
                CALL_DEADLINE,
            )
            .map_err(|failure| failure.error)?;
        // The pinned-version policy is enforced at connect time, before the
        // initialized notification and before any bot call.
        let version = initialized
            .get("serverInfo")
            .and_then(|info| info.get("version"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        if version.is_empty() {
            return Err(BrowserError::UnsupportedVersion {
                found: "unknown".to_owned(),
                minimum: crate::detect::MINIMUM_VERSION.to_owned(),
            });
        }
        crate::detect::check_version(&version)?;
        wire.version = version;
        wire.notify("notifications/initialized", json!({}))?;
        let listed = wire
            .request("tools/list", json!({}), CALL_DEADLINE)
            .map_err(|failure| failure.error)?;
        let mut tools = BTreeSet::new();
        if let Some(items) = listed.get("tools").and_then(Value::as_array) {
            for item in items {
                let Some(name) = item.get("name").and_then(Value::as_str) else {
                    continue;
                };
                if is_public_primitive(name) {
                    tools.insert(name.to_owned());
                }
            }
        }
        for required in REQUIRED_PRIMITIVES {
            if !tools.contains(required) {
                return Err(BrowserError::Unavailable("mcp_catalog"));
            }
        }
        wire.tools = tools;
        Ok(wire)
    }

    /// Lock the channel, giving up when `deadline` passes.
    fn lock(&self, deadline: Instant) -> WireResult<MutexGuard<'_, T>> {
        loop {
            match self.transport.try_lock() {
                Ok(guard) => return Ok(guard),
                Err(TryLockError::Poisoned(poison)) => return Ok(poison.into_inner()),
                Err(TryLockError::WouldBlock) => {
                    if Instant::now() >= deadline {
                        return Err(WireFailure::before_send(BrowserError::Busy));
                    }
                    thread::sleep(Duration::from_millis(5));
                }
            }
        }
    }

    fn request(&self, method: &str, params: Value, within: Duration) -> WireResult<Value> {
        let deadline = Instant::now() + within;
        let id = self.next_id.fetch_add(1, Ordering::SeqCst) + 1;
        let line = serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        }))
        .map_err(|_| WireFailure::before_send(BrowserError::Internal("mcp_serialize")))?;
        let mut transport = self.lock(deadline)?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(WireFailure::before_send(BrowserError::Timeout("mcp")));
        }
        transport
            .send_line_within(&line, remaining)
            // Once a write is attempted, the request may have reached Browse
            // even if the write reports a timeout or a broken pipe. The call is
            // therefore always ambiguous, never safely retryable.
            .map_err(|_| WireFailure::after_send(BrowserError::AmbiguousResult("mcp_write")))?;
        // From here the request may have been received.
        let failure = |error: BrowserError| WireFailure::after_send(error);
        for _ in 0..MAX_SKIPPED_MESSAGES {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let response = transport.recv_line_within(remaining).map_err(failure)?;
            if response.trim().is_empty() {
                continue;
            }
            let value: Value = serde_json::from_str(&response).map_err(|_| {
                failure(BrowserError::AdapterFailure {
                    operation: "mcp_json",
                    retryable: false,
                })
            })?;
            if value.get("id").and_then(Value::as_u64) != Some(id) {
                continue;
            }
            if let Some(error) = value.get("error") {
                if error
                    .get("message")
                    .and_then(Value::as_str)
                    .is_some_and(|message| message.contains("LEGACY_CLIENT"))
                {
                    return Err(failure(BrowserError::LegacyClient));
                }
                if indicates_tab_gone(&error.to_string()) {
                    return Err(failure(BrowserError::TabGone));
                }
                return Err(failure(BrowserError::AdapterFailure {
                    operation: method_to_static(method),
                    retryable: false,
                }));
            }
            return value.get("result").cloned().ok_or_else(|| {
                failure(BrowserError::AdapterFailure {
                    operation: method_to_static(method),
                    retryable: false,
                })
            });
        }
        Err(failure(BrowserError::AdapterFailure {
            operation: method_to_static(method),
            retryable: false,
        }))
    }

    fn notify(&self, method: &str, params: Value) -> BrowserResult<()> {
        let line = serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params
        }))
        .map_err(|_| BrowserError::Internal("mcp_serialize"))?;
        let deadline = Instant::now() + CALL_DEADLINE;
        let mut transport = self.lock(deadline).map_err(|failure| failure.error)?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        transport.send_line_within(&line, remaining)
    }

    fn call_tool(&self, name: &str, arguments: Value, deadline: Duration) -> WireResult<Value> {
        let result = self.request(
            "tools/call",
            json!({ "name": name, "arguments": arguments }),
            deadline,
        )?;
        if result
            .get("isError")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            if indicates_tab_gone(&content_text(&result)) {
                return Err(WireFailure::after_send(BrowserError::TabGone));
            }
            return Err(WireFailure::after_send(BrowserError::AdapterFailure {
                operation: primitive_to_static(name),
                retryable: false,
            }));
        }
        if let Some(structured) = result.get("structuredContent") {
            if !structured.is_null() {
                return Ok(structured.clone());
            }
        }
        let text = content_text(&result);
        if text.is_empty() {
            return Ok(result);
        }
        Ok(serde_json::from_str(&text).unwrap_or_else(|_| json!({ "text": text })))
    }

    fn tools(&self) -> &BTreeSet<String> {
        &self.tools
    }
}

impl<T: McpTransport> Wire for McpWire<T> {
    fn call(
        &self,
        primitive: &str,
        mut arguments: Value,
        output: Option<&Path>,
        deadline: Duration,
    ) -> WireResult<Value> {
        if !is_public_primitive(primitive) || !self.tools().contains(primitive) {
            return Err(WireFailure::before_send(BrowserError::Unavailable(
                "mcp_primitive",
            )));
        }
        if primitive == "navigate" {
            let guard = self
                .isolated_profile
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            if let Some(verified) = guard.as_ref() {
                let raw_dir = arguments
                    .get("profileDir")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        WireFailure::before_send(BrowserError::Unavailable(
                            "profile_dir_unverified",
                        ))
                    })?;
                let canonical =
                    verify_profile_dir(Path::new(raw_dir)).map_err(WireFailure::before_send)?;
                if canonical != verified.dir {
                    return Err(WireFailure::before_send(BrowserError::Unavailable(
                        "profile_isolation_unproven",
                    )));
                }
            }
        }
        if let (Some(path), Some(object)) = (output, arguments.as_object_mut()) {
            object.insert("path".to_owned(), json!(path.to_string_lossy()));
        }
        self.call_tool(primitive, arguments, deadline)
    }

    fn fixed_text(
        &self,
        tab: BrowseTab,
        max_chars: usize,
        deadline: Duration,
    ) -> WireResult<Value> {
        // The one internal primitive: a fixed expression, never caller input.
        // It goes through `call_tool` so `isError` becomes a real error and is
        // never returned to the caller as page text.
        self.call_tool(
            "eval",
            json!({
                "tab": tab.value(),
                "expression": FIXED_TEXT_EXPRESSION,
                "maxChars": max_chars
            }),
            deadline,
        )
    }

    fn supports(&self, primitive: &str) -> bool {
        self.tools.contains(primitive)
    }

    fn version(&self) -> String {
        self.version.clone()
    }

    fn profile_isolation_proven(&self, profile: &crate::profile::ProfileBinding) -> bool {
        let guard = self
            .isolated_profile
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let Some(verified) = guard.as_ref() else {
            return false;
        };
        if verify_profile_dir(&verified.dir).is_err() {
            return false;
        }
        match (verified.browser_id.as_deref(), profile.browser_id()) {
            (Some(bound), Some(requested)) => bound == requested,
            _ => true,
        }
    }

    fn verify_open_profile(
        &self,
        profile_dir: &Path,
        reported_dir: Option<&str>,
    ) -> BrowserResult<()> {
        let guard = self
            .isolated_profile
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let Some(verified) = guard.as_ref() else {
            return Ok(());
        };
        let canonical = verify_profile_dir(profile_dir)?;
        if canonical != verified.dir {
            return Err(BrowserError::Unavailable("profile_isolation_unproven"));
        }
        if let Some(raw) = reported_dir {
            let reported = std::fs::canonicalize(raw)
                .map_err(|_| BrowserError::Unavailable("profile_isolation_unproven"))?;
            if reported != verified.dir {
                return Err(BrowserError::Unavailable("profile_isolation_unproven"));
            }
        }
        Ok(())
    }
}

fn method_to_static(method: &str) -> &'static str {
    match method {
        "initialize" => "mcp_initialize",
        "tools/list" => "mcp_tools_list",
        "tools/call" => "mcp_tools_call",
        _ => "mcp_request",
    }
}

fn primitive_to_static(name: &str) -> &'static str {
    match name {
        "status" => "status",
        "navigate" => "navigate",
        "snapshot" => "snapshot",
        "screenshot" => "screenshot",
        "wait_for" => "wait",
        "click" => "click",
        "fill" => "fill",
        "type" => "type",
        "press" => "press",
        "select" => "select",
        "hover" => "hover",
        "drag" => "drag",
        "scroll" => "scroll",
        "upload" => "upload",
        "handoff" => "handoff",
        "network" => "capture_network",
        "console" => "capture_console",
        "recording" => "record",
        "tabs" => "tabs",
        _ => "browse",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapter::{AdapterOpen, BrowseAdapter};
    use std::collections::VecDeque;
    use std::sync::Arc;

    #[derive(Debug)]
    struct ScriptedTransport {
        incoming: VecDeque<String>,
        sent: Vec<String>,
    }

    impl ScriptedTransport {
        fn new(incoming: Vec<&str>) -> Self {
            Self {
                incoming: incoming.into_iter().map(str::to_owned).collect(),
                sent: Vec::new(),
            }
        }
    }

    impl McpTransport for ScriptedTransport {
        fn send_line(&mut self, line: &str) -> BrowserResult<()> {
            self.sent.push(line.to_owned());
            Ok(())
        }

        fn recv_line(&mut self) -> BrowserResult<String> {
            self.incoming
                .pop_front()
                .ok_or(BrowserError::BrowserOffline)
        }

        fn close(&mut self) -> BrowserResult<()> {
            Ok(())
        }
    }

    const HANDSHAKE: &str =
        r#"{"jsonrpc":"2.0","id":1,"result":{"serverInfo":{"version":"0.1.5"}}}"#;

    fn manifest(extra: &[&str]) -> String {
        let mut names = vec![
            "status",
            "navigate",
            "tabs",
            "snapshot",
            "screenshot",
            "wait_for",
            "click",
            "fill",
            "type",
            "press",
            "select",
            "hover",
            "drag",
            "scroll",
            "upload",
            "handoff",
        ];
        names.extend_from_slice(extra);
        let tools: Vec<Value> = names.iter().map(|name| json!({ "name": name })).collect();
        format!(
            "{{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{}}}",
            json!({ "tools": tools })
        )
    }

    fn connect() -> McpBrowseAdapter<ScriptedTransport> {
        let listing = manifest(&["eval", "execute", "settings", "webmcp", "recording"]);
        let transport = ScriptedTransport::new(vec![HANDSHAKE, &listing]);
        McpBrowseAdapter::connect(transport).unwrap()
    }

    #[test]
    fn handshake_filters_forbidden_tools() {
        let adapter = connect();
        let tools = adapter.tools();
        assert!(tools.contains(&"snapshot".to_owned()));
        assert!(tools.contains(&"recording".to_owned()));
        for forbidden in crate::adapter::FORBIDDEN_PRIMITIVES {
            assert!(!tools.contains(&forbidden.to_owned()));
        }
        assert_eq!(adapter.version(), "0.1.5");
    }

    #[test]
    fn read_text_uses_the_fixed_expression_and_never_exposes_eval() {
        let listing = manifest(&[]);
        let transport = ScriptedTransport::new(vec![
            HANDSHAKE,
            &listing,
            r#"{"jsonrpc":"2.0","id":3,"result":{"url":"https://example.com","title":"t","outline":"same"}}"#,
            r#"{"jsonrpc":"2.0","id":4,"result":{"content":[{"type":"text","text":"{\"result\":\"hello\",\"url\":\"https://example.com\",\"title\":\"t\"}"}]}}"#,
            r#"{"jsonrpc":"2.0","id":5,"result":{"url":"https://example.com","title":"t","outline":"same"}}"#,
        ]);
        let adapter = McpBrowseAdapter::connect(transport).unwrap();
        let text = adapter.read_text(BrowseTab::new(4), 1_024).unwrap();
        assert_eq!(text.text, "hello");
        assert!(!adapter.tools().contains(&"eval".to_owned()));
        assert!(!adapter.wire().supports("eval"));
        let sent = adapter
            .wire()
            .transport
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .sent
            .clone();
        assert!(sent.iter().any(|call| call.contains("document.body")));
        assert!(sent.iter().any(|call| call.contains("\"eval\"")));
    }

    #[test]
    fn a_fixed_text_error_is_never_returned_as_text() {
        let listing = manifest(&[]);
        let transport = ScriptedTransport::new(vec![
            HANDSHAKE,
            &listing,
            r#"{"jsonrpc":"2.0","id":3,"result":{"url":"https://example.com","title":"t","outline":"same"}}"#,
            r#"{"jsonrpc":"2.0","id":4,"result":{"isError":true,"content":[{"type":"text","text":"boom"}]}}"#,
        ]);
        let adapter = McpBrowseAdapter::connect(transport).unwrap();
        let error = adapter.read_text(BrowseTab::new(4), 1_024).unwrap_err();
        assert!(matches!(
            error,
            BrowserError::AdapterFailure {
                retryable: false,
                ..
            }
        ));
    }

    #[test]
    fn eval_is_not_dispatchable_through_the_public_call() {
        let adapter = connect();
        let failure = adapter
            .wire()
            .call("eval", json!({}), None, Duration::from_secs(1))
            .unwrap_err();
        assert_eq!(failure.error, BrowserError::Unavailable("mcp_primitive"));
        assert!(!failure.sent);
    }

    #[test]
    fn legacy_error_is_mapped() {
        let transport = ScriptedTransport::new(vec![
            r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32000,"message":"LEGACY_CLIENT"}}"#,
        ]);
        assert_eq!(
            McpBrowseAdapter::connect(transport).err(),
            Some(BrowserError::LegacyClient)
        );
    }

    #[test]
    fn missing_required_tools_fail_closed() {
        let transport = ScriptedTransport::new(vec![
            HANDSHAKE,
            r#"{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"status"}]}}"#,
        ]);
        assert_eq!(
            McpBrowseAdapter::connect(transport).err(),
            Some(BrowserError::Unavailable("mcp_catalog"))
        );
    }

    #[test]
    fn open_with_an_oversized_tab_id_is_refused() {
        let listing = manifest(&[]);
        let transport = ScriptedTransport::new(vec![
            HANDSHAKE,
            &listing,
            r#"{"jsonrpc":"2.0","id":3,"result":{"structuredContent":{"tab":4294967303,"url":"https://example.com"}}}"#,
        ]);
        let adapter = McpBrowseAdapter::connect(transport).unwrap();
        let error = adapter
            .open(&AdapterOpen {
                url: "https://example.com".into(),
                read_only: true,
                group: "run".into(),
                allowed_origins: vec!["https://example.com".into()],
                browser_id: "chrome".into(),
                profile_dir: PathBuf::new(),
            })
            .unwrap_err();
        assert!(matches!(error, BrowserError::AdapterFailure { .. }));
    }

    #[test]
    fn a_silent_child_times_out_instead_of_hanging() {
        struct Silent;
        impl McpTransport for Silent {
            fn send_line(&mut self, _line: &str) -> BrowserResult<()> {
                Ok(())
            }
            fn recv_line(&mut self) -> BrowserResult<String> {
                Err(BrowserError::Timeout("mcp"))
            }
            fn close(&mut self) -> BrowserResult<()> {
                Ok(())
            }
        }
        let wire = McpWire {
            transport: Mutex::new(Silent),
            next_id: AtomicU64::new(0),
            tools: BTreeSet::new(),
            version: String::new(),
            isolated_profile: Mutex::new(None),
        };
        let failure = wire
            .request("tools/call", json!({}), Duration::from_millis(50))
            .unwrap_err();
        assert_eq!(failure.error, BrowserError::Timeout("mcp"));
        assert!(failure.sent);
    }

    #[test]
    fn a_busy_channel_fails_fast_before_sending() {
        let wire = Arc::new(McpWire {
            transport: Mutex::new(ScriptedTransport::new(vec![])),
            next_id: AtomicU64::new(0),
            tools: BTreeSet::new(),
            version: String::new(),
            isolated_profile: Mutex::new(None),
        });
        let held = wire
            .transport
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let failure = wire
            .request("tools/call", json!({}), Duration::from_millis(30))
            .unwrap_err();
        assert_eq!(failure.error, BrowserError::Busy);
        assert!(!failure.sent);
        drop(held);
    }

    #[test]
    fn connect_rejects_an_unsupported_or_missing_version() {
        let listing = manifest(&[]);
        let old = ScriptedTransport::new(vec![
            r#"{"jsonrpc":"2.0","id":1,"result":{"serverInfo":{"version":"0.0.9"}}}"#,
            &listing,
        ]);
        assert!(matches!(
            McpBrowseAdapter::connect(old).err(),
            Some(BrowserError::UnsupportedVersion { .. })
        ));
        let missing = ScriptedTransport::new(vec![
            r#"{"jsonrpc":"2.0","id":1,"result":{"serverInfo":{}}}"#,
            &listing,
        ]);
        assert!(matches!(
            McpBrowseAdapter::connect(missing).err(),
            Some(BrowserError::UnsupportedVersion { .. })
        ));
    }

    #[test]
    fn a_write_timeout_is_ambiguous() {
        struct SlowWriter;
        impl McpTransport for SlowWriter {
            fn send_line(&mut self, _line: &str) -> BrowserResult<()> {
                Ok(())
            }
            fn send_line_within(&mut self, _line: &str, _timeout: Duration) -> BrowserResult<()> {
                Err(BrowserError::Timeout("mcp_write"))
            }
            fn recv_line(&mut self) -> BrowserResult<String> {
                Err(BrowserError::BrowserOffline)
            }
            fn close(&mut self) -> BrowserResult<()> {
                Ok(())
            }
        }
        let wire = McpWire {
            transport: Mutex::new(SlowWriter),
            next_id: AtomicU64::new(0),
            tools: BTreeSet::new(),
            version: String::new(),
            isolated_profile: Mutex::new(None),
        };
        let failure = wire
            .request("tools/call", json!({}), Duration::from_secs(1))
            .unwrap_err();
        assert_eq!(failure.error, BrowserError::AmbiguousResult("mcp_write"));
        assert!(failure.sent);
    }

    #[test]
    fn any_write_error_is_ambiguous_after_send() {
        struct BrokenWriter;
        impl McpTransport for BrokenWriter {
            fn send_line(&mut self, _line: &str) -> BrowserResult<()> {
                Ok(())
            }
            fn send_line_within(&mut self, _line: &str, _timeout: Duration) -> BrowserResult<()> {
                Err(BrowserError::BrowserOffline)
            }
            fn recv_line(&mut self) -> BrowserResult<String> {
                Err(BrowserError::BrowserOffline)
            }
            fn close(&mut self) -> BrowserResult<()> {
                Ok(())
            }
        }
        let wire = McpWire {
            transport: Mutex::new(BrokenWriter),
            next_id: AtomicU64::new(0),
            tools: BTreeSet::new(),
            version: String::new(),
            isolated_profile: Mutex::new(None),
        };
        let failure = wire
            .request("tools/call", json!({}), Duration::from_secs(1))
            .unwrap_err();
        assert_eq!(failure.error, BrowserError::AmbiguousResult("mcp_write"));
        assert!(failure.sent);
    }

    #[cfg(unix)]
    #[test]
    fn connect_isolated_verifies_0700_profile_dir_and_readback() {
        use std::os::unix::fs::PermissionsExt;
        use ulid::Ulid;

        let dir = std::env::temp_dir().join(format!("sheeps-mcp-iso-{}", Ulid::new()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();

        let listing = manifest(&[]);
        let status_reply = format!(
            r#"{{"jsonrpc":"2.0","id":3,"result":{{"structuredContent":{{"version":"0.1.5","connected":true,"browsers":[{{"id":"chrome-iso","kind":"chromium","connected":true,"profileDir":"{}","pid":4242}}]}}}}}}"#,
            dir.display()
        );
        let nav_reply = format!(
            r#"{{"jsonrpc":"2.0","id":4,"result":{{"structuredContent":{{"tab":7,"browserId":"chrome-iso","url":"https://example.com","title":"Example","profileDir":"{}"}}}}}}"#,
            dir.display()
        );
        let transport =
            ScriptedTransport::new(vec![HANDSHAKE, &listing, &status_reply, &nav_reply]);
        let adapter = McpBrowseAdapter::connect_isolated(transport, &dir).unwrap();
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
        .with_browser("chrome-iso");
        assert!(adapter.profile_isolation_proven(&binding));

        let page = adapter
            .open(&AdapterOpen {
                url: "https://example.com".into(),
                read_only: true,
                group: "run".into(),
                allowed_origins: vec!["https://example.com".into()],
                browser_id: "chrome-iso".into(),
                profile_dir: dir.clone(),
            })
            .unwrap();
        assert_eq!(page.tab.value(), 7);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn connect_isolated_rejects_non_0700_or_mismatched_readback() {
        use std::os::unix::fs::PermissionsExt;
        use ulid::Ulid;

        let dir = std::env::temp_dir().join(format!("sheeps-mcp-bad-{}", Ulid::new()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();

        let listing = manifest(&[]);
        let transport = ScriptedTransport::new(vec![HANDSHAKE, &listing]);
        assert_eq!(
            McpBrowseAdapter::connect_isolated(transport, &dir)
                .err()
                .unwrap(),
            BrowserError::Unavailable("profile_dir_permissions")
        );

        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let other = std::env::temp_dir().join(format!("sheeps-mcp-other-{}", Ulid::new()));
        std::fs::create_dir_all(&other).unwrap();
        let status_reply = format!(
            r#"{{"jsonrpc":"2.0","id":3,"result":{{"structuredContent":{{"version":"0.1.5","connected":true,"browsers":[{{"id":"chrome-iso","connected":true,"profileDir":"{}"}}]}}}}}}"#,
            other.display()
        );
        let transport = ScriptedTransport::new(vec![HANDSHAKE, &listing, &status_reply]);
        assert_eq!(
            McpBrowseAdapter::connect_isolated(transport, &dir)
                .err()
                .unwrap(),
            BrowserError::Unavailable("profile_isolation_unproven")
        );

        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&other);
    }
}
