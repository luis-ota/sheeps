//! One generic Browse adapter over a byte-moving `Wire`.
//!
//! `CliWire` and `McpWire` only know how to send one Browse primitive and get
//! JSON back, with a deadline and a "did the request leave the process" flag.
//! Everything else (parsing, fail-closed defaults, ambiguity after a sent
//! mutation, handoff tickets) lives here once.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};
use sheeps_core::hash::ContentHash;

use crate::adapter::{
    AdapterAction, AdapterActionResult, AdapterCapture, AdapterOpen, AdapterPage,
    AdapterScreenshot, AdapterSnapshot, AdapterText, AdapterWait, BrowseAdapter, BrowseStatus,
    BrowserSummary, HandoffOutcome, HandoffStatus, HandoffTicket, OBSERVE_ITEMS, ScreenshotFormat,
    WaitCondition, action_arguments, capture_from_value, digest_page, page_of,
    readback_profile_dir, tab_from_value, text_value,
};
use crate::error::{BrowserError, BrowserResult};
use crate::session::BrowseTab;

/// Deadline for an ordinary Browse call.
pub const CALL_DEADLINE: Duration = Duration::from_secs(30);

/// Extra time granted over a caller-chosen wait or handoff timeout.
pub const GRACE: Duration = Duration::from_secs(5);

/// The single fixed text extraction owned by the adapter.
pub const FIXED_TEXT_EXPRESSION: &str = "document.body ? document.body.innerText : ''";

/// Largest screenshot or recording the adapter will hash itself.
const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;

/// A transport failure that knows whether the request left the process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WireFailure {
    /// Sanitized error.
    pub error: BrowserError,
    /// Whether Browse may have received the request.
    pub sent: bool,
}

impl WireFailure {
    /// Failure before anything was sent; always safe to retry.
    pub fn before_send(error: BrowserError) -> Self {
        Self { error, sent: false }
    }

    /// Failure after the request may have reached Browse.
    pub fn after_send(error: BrowserError) -> Self {
        Self { error, sent: true }
    }
}

/// Result of one wire call.
pub type WireResult<T> = Result<T, WireFailure>;

/// Byte-moving side of an adapter.
pub trait Wire: Send + Sync + 'static {
    /// Send one public Browse primitive. When `output` is set, Browse writes
    /// its artifact there.
    fn call(
        &self,
        primitive: &str,
        arguments: Value,
        output: Option<&Path>,
        deadline: Duration,
    ) -> WireResult<Value>;

    /// Run the one fixed text extraction. Not reachable from `call`.
    fn fixed_text(&self, tab: BrowseTab, max_chars: usize, deadline: Duration)
    -> WireResult<Value>;

    /// Whether this wire can serve `primitive`.
    fn supports(&self, primitive: &str) -> bool;

    /// Version learned during the handshake, if the wire has one.
    fn version(&self) -> String {
        String::new()
    }

    /// Whether this wire has verified dedicated per-profile browser isolation.
    fn profile_isolation_proven(&self, _profile: &crate::profile::ProfileBinding) -> bool {
        false
    }

    /// Readback-verify that an opened tab's reported profile directory matches
    /// the isolated profile directory owned by the gateway.
    fn verify_open_profile(
        &self,
        _profile_dir: &Path,
        _reported_dir: Option<&str>,
    ) -> BrowserResult<()> {
        Ok(())
    }
}

type HandoffSlot = Arc<Mutex<Option<BrowserResult<HandoffOutcome>>>>;

/// The only `BrowseAdapter` implementation.
pub struct WireAdapter<W: Wire> {
    wire: Arc<W>,
    handoffs: Mutex<BTreeMap<u64, HandoffSlot>>,
    next_ticket: AtomicU64,
}

impl<W: Wire> WireAdapter<W> {
    /// Wrap a wire.
    pub fn with_wire(wire: W) -> Self {
        Self {
            wire: Arc::new(wire),
            handoffs: Mutex::new(BTreeMap::new()),
            next_ticket: AtomicU64::new(0),
        }
    }

    /// Borrow the wire, for wire-specific diagnostics.
    pub fn wire(&self) -> &W {
        &self.wire
    }

    /// A call whose failure is just a failure.
    fn read(&self, primitive: &str, arguments: Value) -> BrowserResult<Value> {
        self.wire
            .call(primitive, arguments, None, CALL_DEADLINE)
            .map_err(|failure| failure.error)
    }

    /// A call that changes state. Once the request may have been received, a
    /// failure is ambiguous: the effect might have happened.
    fn mutate(
        &self,
        operation: &'static str,
        primitive: &str,
        arguments: Value,
        output: Option<&Path>,
        deadline: Duration,
    ) -> BrowserResult<Value> {
        self.wire
            .call(primitive, arguments, output, deadline)
            .map_err(|failure| ambiguous_after_send(operation, failure))
    }

    fn handoff_slots(&self) -> std::sync::MutexGuard<'_, BTreeMap<u64, HandoffSlot>> {
        self.handoffs
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }
}

fn ambiguous_after_send(operation: &'static str, failure: WireFailure) -> BrowserError {
    if failure.sent {
        BrowserError::AmbiguousResult(operation)
    } else {
        failure.error
    }
}

fn parse_browsers(value: &Value) -> Vec<BrowserSummary> {
    value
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
                        profile_dir: readback_profile_dir(item),
                        pid: item
                            .get("pid")
                            .and_then(Value::as_u64)
                            .and_then(|pid| u32::try_from(pid).ok()),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_handoff(value: &Value) -> BrowserResult<HandoffOutcome> {
    // Only an explicit, known status counts. Anything else is ambiguous,
    // never "continued".
    match value
        .get("status")
        .or_else(|| value.get("outcome"))
        .and_then(Value::as_str)
    {
        Some("continued" | "completed" | "done" | "resumed") => Ok(HandoffOutcome::Continued),
        Some("timeout" | "timed_out") => Ok(HandoffOutcome::TimedOut),
        Some("closed" | "cancelled") => Ok(HandoffOutcome::Closed),
        _ => Err(BrowserError::AmbiguousResult("handoff")),
    }
}

fn file_bytes(path: &Path, operation: &'static str) -> BrowserResult<u64> {
    let failure = BrowserError::AdapterFailure {
        operation,
        retryable: false,
    };
    let metadata = std::fs::symlink_metadata(path).map_err(|_| failure.clone())?;
    if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
        return Err(failure);
    }
    Ok(metadata.len())
}

fn hash_file(path: &Path, operation: &'static str) -> BrowserResult<(u64, ContentHash)> {
    let size = file_bytes(path, operation)?;
    let bytes = std::fs::read(path).map_err(|_| BrowserError::AdapterFailure {
        operation,
        retryable: false,
    })?;
    Ok((size, ContentHash::compute_bytes(&bytes)))
}

fn wait_arguments(tab: BrowseTab, condition: &WaitCondition, timeout_ms: u64) -> Value {
    let mut arguments = json!({ "tab": tab.value(), "timeout": timeout_ms });
    match condition {
        WaitCondition::Text(text) => arguments["text"] = json!(text),
        WaitCondition::UrlContains(url) => arguments["url"] = json!(url),
        WaitCondition::Selector(selector) => arguments["selector"] = json!(selector),
        WaitCondition::Load => arguments["state"] = json!("load"),
    }
    arguments
}

impl<W: Wire> BrowseAdapter for WireAdapter<W> {
    fn profile_isolation_proven(&self, profile: &crate::profile::ProfileBinding) -> bool {
        self.wire.profile_isolation_proven(profile)
    }

    fn status(&self) -> BrowserResult<BrowseStatus> {
        let value = self.read("status", json!({}))?;
        // A missing flag is "not connected", never "connected".
        let connected = value
            .get("connected")
            .and_then(Value::as_bool)
            .or_else(|| {
                value
                    .get("relay")
                    .and_then(|relay| relay.get("connected"))
                    .and_then(Value::as_bool)
            })
            .unwrap_or(false);
        let version = value
            .get("version")
            .and_then(Value::as_str)
            .filter(|version| !version.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| {
                let known = self.wire.version();
                if known.is_empty() {
                    "unknown".to_owned()
                } else {
                    known
                }
            });
        Ok(BrowseStatus {
            version,
            connected,
            browsers: parse_browsers(&value),
            extension_protocol: value.get("protocol").and_then(|protocol| {
                protocol
                    .as_str()
                    .map(str::to_owned)
                    .or_else(|| protocol.as_u64().map(|number| number.to_string()))
            }),
            next_step: value
                .get("nextStep")
                .and_then(Value::as_str)
                .map(str::to_owned),
            profile_dir: readback_profile_dir(&value),
        })
    }

    fn open(&self, request: &AdapterOpen) -> BrowserResult<AdapterPage> {
        let mut arguments = json!({
            "url": request.url,
            "group": request.group,
            "readOnly": request.read_only,
            "allowedOrigins": request.allowed_origins,
            "browser": request.browser_id
        });
        if !request.profile_dir.as_os_str().is_empty() {
            if let Some(obj) = arguments.as_object_mut() {
                obj.insert(
                    "profileDir".to_owned(),
                    Value::String(request.profile_dir.to_string_lossy().into_owned()),
                );
            }
        }
        let value = self.mutate("navigate", "navigate", arguments, None, CALL_DEADLINE)?;
        let tab = tab_from_value(&value, "navigate")?;
        let page = page_of(&value, tab);
        if let Err(error) = self
            .wire
            .verify_open_profile(&request.profile_dir, page.profile_dir.as_deref())
        {
            let _ = self.close_tab(page.tab);
            return Err(error);
        }
        Ok(page)
    }

    fn snapshot(&self, tab: BrowseTab, max_items: u16) -> BrowserResult<AdapterSnapshot> {
        let value = self.read(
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
        let page = page_of(&value, tab);
        Ok(AdapterSnapshot {
            digest: digest_page(&page.url, &page.title, &outline),
            page,
            truncated: value
                .get("truncated")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            outline,
        })
    }

    fn read_text(&self, tab: BrowseTab, max_bytes: usize) -> BrowserResult<AdapterText> {
        // Bracket the extraction with two page-identity snapshots. The text is
        // only returned when the page did not change across the read, so the
        // text and the digest come from the same stable observation.
        let before = self.snapshot(tab, OBSERVE_ITEMS)?;
        let value = self
            .wire
            .fixed_text(tab, max_bytes, CALL_DEADLINE)
            .map_err(|failure| failure.error)?;
        let after = self.snapshot(tab, OBSERVE_ITEMS)?;
        let page = page_of(&value, tab);
        let unchanged = before.digest == after.digest
            && before.page.url == after.page.url
            && before.page.title == after.page.title
            && page.url == after.page.url
            && page.title == after.page.title
            && page.browser_id == after.page.browser_id;
        if !unchanged {
            return Err(BrowserError::Conflict);
        }
        Ok(AdapterText {
            page: after.page,
            digest: after.digest,
            truncated: value
                .get("truncated")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            text: text_value(&value),
        })
    }

    fn screenshot(
        &self,
        tab: BrowseTab,
        path: &Path,
        format: ScreenshotFormat,
        full_page: bool,
    ) -> BrowserResult<AdapterScreenshot> {
        let value = self
            .wire
            .call(
                "screenshot",
                json!({
                    "tab": tab.value(),
                    "format": format.as_str(),
                    "fullPage": full_page
                }),
                Some(path),
                CALL_DEADLINE,
            )
            .map_err(|failure| failure.error)?;
        let (bytes, digest) = hash_file(path, "screenshot")?;
        Ok(AdapterScreenshot {
            page: page_of(&value, tab),
            path: path.to_path_buf(),
            bytes,
            digest,
        })
    }

    fn wait(
        &self,
        tab: BrowseTab,
        condition: &WaitCondition,
        timeout_ms: u64,
    ) -> BrowserResult<AdapterWait> {
        let deadline = Duration::from_millis(timeout_ms).saturating_add(GRACE);
        let value = self
            .wire
            .call(
                "wait_for",
                wait_arguments(tab, condition, timeout_ms),
                None,
                deadline,
            )
            .map_err(|failure| failure.error)?;
        Ok(AdapterWait {
            page: page_of(&value, tab),
            // A missing flag is "not matched".
            matched: value
                .get("matched")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        })
    }

    fn act(&self, tab: BrowseTab, action: &AdapterAction) -> BrowserResult<AdapterActionResult> {
        let (primitive, arguments) = action_arguments(tab, action)?;
        let value = self.mutate("act", primitive, arguments, None, CALL_DEADLINE)?;
        Ok(AdapterActionResult {
            page: page_of(&value, tab),
            message: Some(action.action.as_str().to_owned()),
        })
    }

    fn scroll(
        &self,
        tab: BrowseTab,
        delta_x: i32,
        delta_y: i32,
    ) -> BrowserResult<AdapterActionResult> {
        let value = self.read(
            "scroll",
            json!({ "tab": tab.value(), "x": delta_x, "y": delta_y }),
        )?;
        Ok(AdapterActionResult {
            page: page_of(&value, tab),
            message: None,
        })
    }

    fn hover(&self, tab: BrowseTab, reference: &str) -> BrowserResult<AdapterActionResult> {
        let value = self.read("hover", json!({ "tab": tab.value(), "target": reference }))?;
        Ok(AdapterActionResult {
            page: page_of(&value, tab),
            message: None,
        })
    }

    fn upload(
        &self,
        tab: BrowseTab,
        reference: &str,
        path: &Path,
    ) -> BrowserResult<AdapterActionResult> {
        let value = self.mutate(
            "upload",
            "upload",
            json!({
                "tab": tab.value(),
                "target": reference,
                "path": path.to_string_lossy()
            }),
            None,
            CALL_DEADLINE,
        )?;
        Ok(AdapterActionResult {
            page: page_of(&value, tab),
            message: None,
        })
    }

    fn handoff_start(
        &self,
        tab: BrowseTab,
        reason: &str,
        timeout_ms: u64,
    ) -> BrowserResult<HandoffTicket> {
        let id = self.next_ticket.fetch_add(1, Ordering::SeqCst) + 1;
        let slot: HandoffSlot = Arc::new(Mutex::new(None));
        let worker_slot = Arc::clone(&slot);
        let wire = Arc::clone(&self.wire);
        let arguments = json!({ "tab": tab.value(), "reason": reason, "timeout": timeout_ms });
        let deadline = Duration::from_millis(timeout_ms).saturating_add(GRACE);
        thread::Builder::new()
            .name("sheeps-browser-handoff".to_owned())
            .spawn(move || {
                let result = wire
                    .call("handoff", arguments, None, deadline)
                    .map_err(|failure| ambiguous_after_send("handoff", failure))
                    .and_then(|value| parse_handoff(&value));
                *worker_slot
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner()) = Some(result);
            })
            .map_err(|_| BrowserError::Unavailable("handoff_worker"))?;
        self.handoff_slots().insert(id, slot);
        Ok(HandoffTicket::new(id))
    }

    fn handoff_poll(&self, ticket: HandoffTicket) -> BrowserResult<HandoffStatus> {
        let mut slots = self.handoff_slots();
        let Some(slot) = slots.get(&ticket.value()).cloned() else {
            return Err(BrowserError::AmbiguousResult("handoff"));
        };
        let finished = slot
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .take();
        match finished {
            None => Ok(HandoffStatus::Pending),
            Some(result) => {
                slots.remove(&ticket.value());
                result.map(HandoffStatus::Done)
            }
        }
    }

    fn handoff_cancel(&self, ticket: HandoffTicket) -> BrowserResult<()> {
        // Browse has no documented cancel primitive; the local ticket is
        // dropped, and the worker's own deadline releases the MCP cell. A real
        // cancel needs a Browse-side operation (see `GAPS.md`).
        self.handoff_slots().remove(&ticket.value());
        Ok(())
    }

    fn close_tab(&self, tab: BrowseTab) -> BrowserResult<()> {
        // A tab Browse reports as gone is `TabGone` from the wire, so the
        // gateway forgets the handle. Any other post-send failure stays
        // ambiguous and keeps the tab for reconciliation.
        match self.wire.call(
            "tabs",
            json!({ "action": "close", "tab": tab.value() }),
            None,
            CALL_DEADLINE,
        ) {
            Ok(_) => Ok(()),
            Err(failure) => match failure.error {
                BrowserError::TabGone => Err(BrowserError::TabGone),
                error if !failure.sent => Err(error),
                _ => Err(BrowserError::AmbiguousResult("tabs")),
            },
        }
    }

    fn close_group(&self, group: &str) -> BrowserResult<()> {
        self.wire
            .call(
                "tabs",
                json!({ "action": "closeGroup", "group": group }),
                None,
                CALL_DEADLINE,
            )
            .map_err(|failure| failure.error)?;
        Ok(())
    }

    fn capture_network(
        &self,
        tab: BrowseTab,
        duration_ms: u64,
        max_bytes: u64,
    ) -> BrowserResult<AdapterCapture> {
        if !self.wire.supports("network") {
            return Err(BrowserError::Unavailable("capture_network"));
        }
        let deadline = Duration::from_millis(duration_ms).saturating_add(GRACE);
        let value = self
            .wire
            .call(
                "network",
                json!({ "tab": tab.value(), "duration": duration_ms, "maxBytes": max_bytes }),
                None,
                deadline,
            )
            .map_err(|failure| failure.error)?;
        Ok(capture_from_value(&value))
    }

    fn capture_console(&self, tab: BrowseTab, max_bytes: u64) -> BrowserResult<AdapterCapture> {
        if !self.wire.supports("console") {
            return Err(BrowserError::Unavailable("capture_console"));
        }
        let value = self.read(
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
        if !self.wire.supports("recording") {
            return Err(BrowserError::Unavailable("record"));
        }
        let deadline = Duration::from_millis(duration_ms).saturating_add(GRACE);
        let _ = self.mutate(
            "record",
            "recording",
            json!({ "tab": tab.value(), "duration": duration_ms }),
            Some(path),
            deadline,
        )?;
        let bytes = file_bytes(path, "record")?;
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
    use std::sync::atomic::AtomicBool;

    /// Scripted wire: each call pops one reply.
    struct Scripted {
        replies: Mutex<Vec<WireResult<Value>>>,
        calls: Mutex<Vec<(String, Value)>>,
        gate: Option<Arc<AtomicBool>>,
    }

    impl Scripted {
        fn new(replies: Vec<WireResult<Value>>) -> Self {
            Self {
                replies: Mutex::new(replies.into_iter().rev().collect()),
                calls: Mutex::new(Vec::new()),
                gate: None,
            }
        }

        fn reply(&self) -> WireResult<Value> {
            self.replies
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .pop()
                .unwrap_or_else(|| Err(WireFailure::before_send(BrowserError::BrowserOffline)))
        }
    }

    impl Wire for Scripted {
        fn call(
            &self,
            primitive: &str,
            arguments: Value,
            _output: Option<&Path>,
            _deadline: Duration,
        ) -> WireResult<Value> {
            self.calls
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .push((primitive.to_owned(), arguments));
            if let Some(gate) = &self.gate {
                while !gate.load(Ordering::SeqCst) {
                    thread::sleep(Duration::from_millis(1));
                }
            }
            self.reply()
        }

        fn fixed_text(
            &self,
            _tab: BrowseTab,
            _max_chars: usize,
            _deadline: Duration,
        ) -> WireResult<Value> {
            self.reply()
        }

        fn supports(&self, _primitive: &str) -> bool {
            true
        }
    }

    fn adapter(replies: Vec<WireResult<Value>>) -> WireAdapter<Scripted> {
        WireAdapter::with_wire(Scripted::new(replies))
    }

    fn sent_failure() -> WireFailure {
        WireFailure::after_send(BrowserError::Timeout("call"))
    }

    #[test]
    fn missing_connected_flag_is_not_connected() {
        let adapter = adapter(vec![Ok(json!({"version": "0.1.5"}))]);
        assert!(!adapter.status().unwrap().connected);
        let adapter = self::adapter(vec![Ok(json!({"relay": {"connected": true}}))]);
        assert!(adapter.status().unwrap().connected);
    }

    #[test]
    fn missing_matched_flag_is_not_matched() {
        let adapter = adapter(vec![Ok(json!({"url": "https://example.com"}))]);
        let wait = adapter
            .wait(BrowseTab::new(1), &WaitCondition::Load, 1_000)
            .unwrap();
        assert!(!wait.matched);
    }

    #[test]
    fn handoff_without_a_known_status_is_ambiguous() {
        let outcomes = [
            (
                json!({"status": "continued"}),
                Ok(HandoffOutcome::Continued),
            ),
            (
                json!({"outcome": "timed_out"}),
                Ok(HandoffOutcome::TimedOut),
            ),
            (json!({"status": "cancelled"}), Ok(HandoffOutcome::Closed)),
            (json!({}), Err(BrowserError::AmbiguousResult("handoff"))),
            (
                json!({"status": "maybe"}),
                Err(BrowserError::AmbiguousResult("handoff")),
            ),
        ];
        for (value, expected) in outcomes {
            assert_eq!(parse_handoff(&value), expected);
        }
    }

    #[test]
    fn handoff_ticket_is_pending_until_the_worker_finishes() {
        let gate = Arc::new(AtomicBool::new(false));
        let mut wire = Scripted::new(vec![Ok(json!({"status": "continued"}))]);
        wire.gate = Some(Arc::clone(&gate));
        let adapter = WireAdapter::with_wire(wire);
        let ticket = adapter
            .handoff_start(BrowseTab::new(1), "login", 1_000)
            .unwrap();
        assert_eq!(adapter.handoff_poll(ticket), Ok(HandoffStatus::Pending));
        gate.store(true, Ordering::SeqCst);
        let mut status = HandoffStatus::Pending;
        for _ in 0..500 {
            status = adapter.handoff_poll(ticket).unwrap();
            if status != HandoffStatus::Pending {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(status, HandoffStatus::Done(HandoffOutcome::Continued));
        assert_eq!(
            adapter.handoff_poll(ticket),
            Err(BrowserError::AmbiguousResult("handoff"))
        );
    }

    #[test]
    fn a_sent_mutation_that_fails_is_ambiguous_not_retryable() {
        let adapter = adapter(vec![Err(sent_failure())]);
        let error = adapter
            .act(
                BrowseTab::new(1),
                &AdapterAction {
                    action: crate::adapter::ActAction::Click,
                    reference: "e1".into(),
                    role: None,
                    name: None,
                    value: None,
                    key: None,
                },
            )
            .unwrap_err();
        assert_eq!(error, BrowserError::AmbiguousResult("act"));
        assert!(error.requires_reconciliation());
        assert!(!error.retryable());
    }

    #[test]
    fn an_unsent_mutation_keeps_its_original_error() {
        let adapter = adapter(vec![Err(WireFailure::before_send(
            BrowserError::BrowserOffline,
        ))]);
        let error = adapter
            .upload(BrowseTab::new(1), "input", Path::new("/tmp/x"))
            .unwrap_err();
        assert_eq!(error, BrowserError::BrowserOffline);
    }

    #[test]
    fn a_close_that_reports_the_tab_gone_forgets_it() {
        let adapter = adapter(vec![Err(WireFailure::after_send(BrowserError::TabGone))]);
        assert_eq!(
            adapter.close_tab(BrowseTab::new(4)),
            Err(BrowserError::TabGone)
        );
    }

    #[test]
    fn any_other_sent_close_failure_stays_ambiguous() {
        let adapter = adapter(vec![Err(sent_failure())]);
        assert_eq!(
            adapter.close_tab(BrowseTab::new(4)),
            Err(BrowserError::AmbiguousResult("tabs"))
        );
    }

    #[test]
    fn a_failed_read_is_a_plain_failure() {
        let adapter = adapter(vec![Err(sent_failure())]);
        assert_eq!(
            adapter.snapshot(BrowseTab::new(1), 10).unwrap_err(),
            BrowserError::Timeout("call")
        );
    }

    #[test]
    fn a_tab_id_that_does_not_fit_u32_is_refused() {
        let adapter = adapter(vec![Ok(json!({"tab": 4_294_967_303_u64}))]);
        let error = adapter
            .open(&AdapterOpen {
                url: "https://example.com".into(),
                read_only: true,
                group: "run".into(),
                allowed_origins: vec!["https://example.com".into()],
                browser_id: "chrome".into(),
                profile_dir: std::path::PathBuf::new(),
            })
            .unwrap_err();
        assert!(matches!(error, BrowserError::AdapterFailure { .. }));
    }

    #[test]
    fn snapshot_digest_is_the_only_page_digest() {
        let adapter = adapter(vec![
            Ok(json!({"url": "https://example.com", "title": "t", "outline": "a"})),
            Ok(json!({"url": "https://example.com", "title": "t", "outline": "b"})),
        ]);
        let first = adapter.snapshot(BrowseTab::new(1), 10).unwrap();
        let second = adapter.snapshot(BrowseTab::new(1), 10).unwrap();
        assert_ne!(first.digest, second.digest);
        assert_eq!(first.digest, digest_page("https://example.com", "t", "a"));
    }
}
