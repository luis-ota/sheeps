//! CLI adapter for Browse.
//!
//! The CLI is a diagnostic fallback and a contract surface, but not the bot
//! path: every call is a process and carries no Sheeps authorization. The
//! gateway still owns authorization, handles, and artifacts.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};
use sheeps_core::hash::ContentHash;

use crate::adapter::{
    AdapterAction, AdapterActionResult, AdapterCapture, AdapterOpen, AdapterPage,
    AdapterScreenshot, AdapterSnapshot, AdapterText, AdapterWait, BrowseAdapter, BrowseStatus,
    BrowserSummary, HandoffOutcome, ScreenshotFormat, WaitCondition, action_arguments,
    capture_from_value, page_from_outline, page_from_value, text_value,
};
use crate::error::{BrowserError, BrowserResult};
use crate::session::BrowseTab;

/// The single fixed extraction used by the CLI adapter as well.
const FIXED_TEXT_EXPRESSION: &str = "document.body ? document.body.innerText : ''";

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

/// Runner injected into the CLI adapter so tests never spawn Browse.
pub trait CommandRunner: Send + Sync {
    /// Run `program` with an exact argv.
    fn run(&self, program: &Path, args: &[String]) -> BrowserResult<CommandOutput>;
}

/// Production runner using `std::process`.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemCommandRunner;

impl CommandRunner for SystemCommandRunner {
    fn run(&self, program: &Path, args: &[String]) -> BrowserResult<CommandOutput> {
        let output = Command::new(program)
            .args(args)
            .output()
            .map_err(|_| BrowserError::BrowserOffline)?;
        Ok(CommandOutput {
            code: output.status.code(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }
}

/// Browse CLI adapter.
pub struct CliBrowseAdapter<R: CommandRunner> {
    program: PathBuf,
    runner: R,
}

impl<R: CommandRunner> CliBrowseAdapter<R> {
    /// Build an adapter for an explicit `browse` binary.
    pub fn new(program: impl Into<PathBuf>, runner: R) -> Self {
        Self {
            program: program.into(),
            runner,
        }
    }

    /// Binary used by this adapter.
    pub fn program(&self) -> &Path {
        &self.program
    }

    fn execute(
        &self,
        tool: &str,
        arguments: &Value,
        output: Option<&Path>,
        allow_internal: bool,
    ) -> BrowserResult<Value> {
        if !allow_internal && !is_public_tool(tool) {
            return Err(BrowserError::Unavailable("cli_primitive"));
        }
        let mut argv = vec![tool.to_owned()];
        if let Some(path) = output {
            argv.push("--path".to_owned());
            argv.push(path.to_string_lossy().into_owned());
        }
        argv.push("--json".to_owned());
        argv.push(
            serde_json::to_string(arguments)
                .map_err(|_| BrowserError::Internal("cli_serialize"))?,
        );
        let result = self.runner.run(&self.program, &argv)?;
        if result.code != Some(0) {
            return Err(BrowserError::AdapterFailure {
                operation: tool_static(tool),
                retryable: false,
            });
        }
        parse_stdout(&result.stdout, tool)
    }

    fn call(&self, tool: &str, arguments: Value) -> BrowserResult<Value> {
        self.execute(tool, &arguments, None, false)
    }

    fn fixed_text(&self, tab: BrowseTab, max_chars: usize) -> BrowserResult<Value> {
        self.execute(
            "eval",
            &json!({
                "tab": tab.value(),
                "expression": FIXED_TEXT_EXPRESSION,
                "maxChars": max_chars
            }),
            None,
            true,
        )
    }
}

fn is_public_tool(name: &str) -> bool {
    matches!(
        name,
        "status"
            | "navigate"
            | "tabs"
            | "snapshot"
            | "screenshot"
            | "wait_for"
            | "click"
            | "fill"
            | "type"
            | "press"
            | "select"
            | "hover"
            | "drag"
            | "scroll"
            | "upload"
            | "handoff"
            | "network"
            | "console"
            | "recording"
    )
}

fn tool_static(name: &str) -> &'static str {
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
        operation: tool_static(tool),
        retryable: false,
    })
}

impl<R: CommandRunner> BrowseAdapter for CliBrowseAdapter<R> {
    fn status(&self) -> BrowserResult<BrowseStatus> {
        let value = self.call("status", json!({}))?;
        let browsers = value
            .get("browsers")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| {
                        Some(BrowserSummary {
                            id: item.get("id").and_then(Value::as_str)?.to_owned(),
                            kind: item
                                .get("kind")
                                .or_else(|| item.get("browser"))
                                .and_then(Value::as_str)
                                .unwrap_or("chromium")
                                .to_owned(),
                            connected: item
                                .get("connected")
                                .and_then(Value::as_bool)
                                .unwrap_or(false),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(BrowseStatus {
            version: value
                .get("version")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_owned(),
            connected: value
                .get("connected")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            browsers,
            extension_protocol: value
                .get("protocol")
                .and_then(|protocol| protocol.as_u64().map(|value| value.to_string())),
            next_step: value
                .get("nextStep")
                .and_then(Value::as_str)
                .map(str::to_owned),
        })
    }

    fn open(&self, request: &AdapterOpen) -> BrowserResult<AdapterPage> {
        let value = self.call(
            "navigate",
            json!({
                "url": request.url,
                "group": request.group,
                "readOnly": request.read_only,
                "allowedOrigins": request.allowed_origins,
                "browser": request.profile_id
            }),
        )?;
        let tab = BrowseTab::new(value.get("tab").and_then(Value::as_u64).ok_or(
            BrowserError::AdapterFailure {
                operation: "navigate",
                retryable: false,
            },
        )? as u32);
        Ok(page_from_value(&value, tab))
    }

    fn snapshot(&self, tab: BrowseTab, max_items: u16) -> BrowserResult<AdapterSnapshot> {
        let value = self.call(
            "snapshot",
            json!({ "tab": tab.value(), "maxItems": max_items }),
        )?;
        let outline = value
            .get("outline")
            .or_else(|| value.get("snapshot"))
            .or_else(|| value.get("text"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        Ok(AdapterSnapshot {
            page: page_from_outline(&value, tab, &outline),
            truncated: value
                .get("truncated")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            outline,
        })
    }

    fn read_text(&self, tab: BrowseTab, max_bytes: usize) -> BrowserResult<AdapterText> {
        let value = self.fixed_text(tab, max_bytes)?;
        let text = text_value(&value);
        Ok(AdapterText {
            page: page_from_outline(&value, tab, &text),
            digest: ContentHash::compute_bytes(text.as_bytes()),
            truncated: value
                .get("truncated")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            text,
        })
    }

    fn screenshot(
        &self,
        tab: BrowseTab,
        path: &Path,
        format: ScreenshotFormat,
        full_page: bool,
    ) -> BrowserResult<AdapterScreenshot> {
        let value = self.execute(
            "screenshot",
            &json!({
                "tab": tab.value(),
                "format": format.as_str(),
                "fullPage": full_page
            }),
            Some(path),
            false,
        )?;
        let bytes = std::fs::read(path).map_err(|_| BrowserError::AdapterFailure {
            operation: "screenshot",
            retryable: false,
        })?;
        Ok(AdapterScreenshot {
            page: page_from_outline(&value, tab, ""),
            path: path.to_path_buf(),
            bytes: bytes.len() as u64,
            digest: ContentHash::compute_bytes(&bytes),
        })
    }

    fn wait(
        &self,
        tab: BrowseTab,
        condition: &WaitCondition,
        timeout_ms: u64,
    ) -> BrowserResult<AdapterWait> {
        let mut arguments = json!({ "tab": tab.value(), "timeout": timeout_ms });
        match condition {
            WaitCondition::Text(text) => arguments["text"] = json!(text),
            WaitCondition::UrlContains(url) => arguments["url"] = json!(url),
            WaitCondition::Selector(selector) => arguments["selector"] = json!(selector),
            WaitCondition::Load => arguments["state"] = json!("load"),
        }
        let value = self.call("wait_for", arguments)?;
        Ok(AdapterWait {
            page: page_from_outline(&value, tab, ""),
            matched: value
                .get("matched")
                .and_then(Value::as_bool)
                .unwrap_or(true),
        })
    }

    fn act(&self, tab: BrowseTab, action: &AdapterAction) -> BrowserResult<AdapterActionResult> {
        let (primitive, arguments) = action_arguments(tab, action)?;
        let value = self.call(primitive, arguments)?;
        Ok(AdapterActionResult {
            page: page_from_outline(&value, tab, ""),
            message: Some(action.action.as_str().to_owned()),
        })
    }

    fn scroll(
        &self,
        tab: BrowseTab,
        delta_x: i32,
        delta_y: i32,
    ) -> BrowserResult<AdapterActionResult> {
        let value = self.call(
            "scroll",
            json!({ "tab": tab.value(), "x": delta_x, "y": delta_y }),
        )?;
        Ok(AdapterActionResult {
            page: page_from_outline(&value, tab, ""),
            message: None,
        })
    }

    fn hover(&self, tab: BrowseTab, reference: &str) -> BrowserResult<AdapterActionResult> {
        let value = self.call("hover", json!({ "tab": tab.value(), "target": reference }))?;
        Ok(AdapterActionResult {
            page: page_from_outline(&value, tab, ""),
            message: None,
        })
    }

    fn upload(
        &self,
        tab: BrowseTab,
        reference: &str,
        path: &Path,
    ) -> BrowserResult<AdapterActionResult> {
        let value = self.call(
            "upload",
            json!({
                "tab": tab.value(),
                "target": reference,
                "path": path.to_string_lossy()
            }),
        )?;
        Ok(AdapterActionResult {
            page: page_from_outline(&value, tab, ""),
            message: None,
        })
    }

    fn handoff(
        &self,
        tab: BrowseTab,
        reason: &str,
        timeout_ms: u64,
    ) -> BrowserResult<HandoffOutcome> {
        let value = self.call(
            "handoff",
            json!({ "tab": tab.value(), "reason": reason, "timeout": timeout_ms }),
        )?;
        Ok(
            match value
                .get("status")
                .or_else(|| value.get("outcome"))
                .and_then(Value::as_str)
                .unwrap_or("continued")
            {
                "timeout" | "timed_out" => HandoffOutcome::TimedOut,
                "closed" | "cancelled" => HandoffOutcome::Closed,
                _ => HandoffOutcome::Continued,
            },
        )
    }

    fn close_tab(&self, tab: BrowseTab) -> BrowserResult<()> {
        let _ = self.call("tabs", json!({ "action": "close", "tab": tab.value() }))?;
        Ok(())
    }

    fn capture_network(
        &self,
        tab: BrowseTab,
        duration_ms: u64,
        max_bytes: u64,
    ) -> BrowserResult<AdapterCapture> {
        let value = self.call(
            "network",
            json!({ "tab": tab.value(), "duration": duration_ms, "maxBytes": max_bytes }),
        )?;
        Ok(capture_from_value(&value))
    }

    fn capture_console(&self, tab: BrowseTab, max_bytes: u64) -> BrowserResult<AdapterCapture> {
        let value = self.call(
            "console",
            json!({ "tab": tab.value(), "maxBytes": max_bytes }),
        )?;
        Ok(capture_from_value(&value))
    }

    fn record(
        &self,
        tab: BrowseTab,
        path: &Path,
        duration_ms: u64,
    ) -> BrowserResult<AdapterCapture> {
        let _ = self.execute(
            "recording",
            &json!({ "tab": tab.value(), "duration": duration_ms }),
            Some(path),
            false,
        )?;
        let bytes = std::fs::metadata(path)
            .map_err(|_| BrowserError::AdapterFailure {
                operation: "record",
                retryable: false,
            })?
            .len();
        Ok(AdapterCapture {
            text: String::new(),
            bytes,
            truncated: false,
            redactions: Vec::new(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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

    #[test]
    fn open_builds_a_json_call_without_a_token() {
        let runner = FakeRunner::new(r#"{"tab":7,"url":"https://example.com","title":"T"}"#);
        let adapter = CliBrowseAdapter::new("/usr/bin/browse", runner.clone());
        let page = adapter
            .open(&AdapterOpen {
                url: "https://example.com".into(),
                read_only: true,
                group: "run".into(),
                allowed_origins: vec!["https://example.com".into()],
                profile_id: "ephemeral".into(),
            })
            .unwrap();
        assert_eq!(page.tab, BrowseTab::new(7));
        let calls = runner.calls();
        assert_eq!(calls[0][0], "navigate");
        assert!(calls[0].contains(&"--json".to_owned()));
        assert!(!calls[0].join(" ").contains("relay-token"));
    }

    #[test]
    fn read_text_calls_eval_internally_but_not_publicly() {
        let runner = FakeRunner::new(r#"{"result":"hello"}"#);
        let adapter = CliBrowseAdapter::new("/usr/bin/browse", runner.clone());
        let text = adapter.read_text(BrowseTab::new(2), 1_024).unwrap();
        assert_eq!(text.text, "hello");
        let calls = runner.calls();
        assert_eq!(calls[0][0], "eval");
        assert!(calls[0].join(" ").contains("document.body"));
        assert!(!is_public_tool("eval"));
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
    fn stdout_with_a_log_prefix_uses_the_last_json_line() {
        let value = parse_stdout("warn: something\n{\"ok\":true}\n", "status").unwrap();
        assert_eq!(value["ok"], true);
    }
}
