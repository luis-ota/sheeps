//! Browse adapter boundary.
//!
//! The gateway is the only owner of an adapter. A bot never receives an
//! adapter, the relay token, the MCP server, a real tab id, or a browser id.
//! The adapter is the only component that speaks Browse.

pub mod cli;
#[cfg(test)]
pub(crate) mod fake;
pub mod mcp;

use std::fmt;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use sheeps_core::hash::ContentHash;

use crate::error::{BrowserError, BrowserResult};
use crate::session::BrowseTab;

/// Value that must never appear in logs, debug output, or audit.
#[derive(Clone, PartialEq, Eq)]
pub struct SensitiveString(String);

impl SensitiveString {
    /// Wrap a secret or personal value.
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// Expose the value only for the adapter call.
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// Hash the value for approval binding, never the value itself.
    pub fn digest(&self) -> ContentHash {
        ContentHash::compute_bytes(self.0.as_bytes())
    }
}

impl fmt::Debug for SensitiveString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

/// Browser id reported by Browse; used only inside the cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserSummary {
    /// Browser profile id.
    pub id: String,
    /// Browser family.
    pub kind: String,
    /// Whether the extension is connected.
    pub connected: bool,
}

/// Relay and extension status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowseStatus {
    /// Version reported by Browse.
    pub version: String,
    /// Whether a browser is connected.
    pub connected: bool,
    /// Known profiles.
    pub browsers: Vec<BrowserSummary>,
    /// Extension protocol, when reported.
    pub extension_protocol: Option<String>,
    /// Browse's own next step, sanitized to a short token.
    pub next_step: Option<String>,
}

/// Request to open a tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterOpen {
    /// Canonical URL.
    pub url: String,
    /// Refuse write actions.
    pub read_only: bool,
    /// Tab group owned by the run.
    pub group: String,
    /// Top-level origins allowed by Browse.
    pub allowed_origins: Vec<String>,
    /// Bound browser profile.
    pub profile_id: String,
}

/// Page identity returned by every adapter call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterPage {
    /// Real Browse tab id.
    pub tab: BrowseTab,
    /// Current URL.
    pub url: String,
    /// Current title.
    pub title: String,
    /// Digest of url, title, and visible outline.
    pub page_digest: ContentHash,
    /// Challenge text detected by Browse, if any.
    pub challenge: Option<String>,
}

/// Snapshot outline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterSnapshot {
    /// Page identity.
    pub page: AdapterPage,
    /// Compact outline.
    pub outline: String,
    /// Whether Browse truncated the outline.
    pub truncated: bool,
}

/// Fixed text extraction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterText {
    /// Page identity.
    pub page: AdapterPage,
    /// Raw text; the gateway sanitizes it.
    pub text: String,
    /// Whether the adapter truncated the text.
    pub truncated: bool,
    /// Digest of the raw text.
    pub digest: ContentHash,
}

/// Screenshot written to a gateway-owned path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterScreenshot {
    /// Page identity.
    pub page: AdapterPage,
    /// Written file.
    pub path: PathBuf,
    /// Byte size.
    pub bytes: u64,
    /// SHA-256 of the file.
    pub digest: ContentHash,
}

/// Wait outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterWait {
    /// Page identity.
    pub page: AdapterPage,
    /// Whether the condition matched.
    pub matched: bool,
}

/// Action outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterActionResult {
    /// Page identity after the action.
    pub page: AdapterPage,
    /// Short adapter message without page content.
    pub message: Option<String>,
}

/// Capture of redacted network or console data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterCapture {
    /// Captured text.
    pub text: String,
    /// Byte size.
    pub bytes: u64,
    /// Whether the adapter truncated it.
    pub truncated: bool,
    /// Names of fields redacted by the adapter.
    pub redactions: Vec<String>,
}

/// Human handoff outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandoffOutcome {
    /// The human continued.
    Continued,
    /// The handoff timed out.
    TimedOut,
    /// The tab or browser closed.
    Closed,
}

/// Condition for `browser.wait`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WaitCondition {
    /// Visible text.
    Text(String),
    /// URL substring.
    UrlContains(String),
    /// CSS/Playwright selector.
    Selector(String),
    /// Load state.
    Load,
}

/// Input action. All are `a2` in the gateway.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActAction {
    /// Click an element.
    Click,
    /// Replace an input value.
    Fill,
    /// Type into the focused element.
    Type,
    /// Press a key.
    Press,
    /// Select an option.
    Select,
    /// Drag between points.
    Drag,
}

impl ActAction {
    /// Stable lowercase name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Click => "click",
            Self::Fill => "fill",
            Self::Type => "type",
            Self::Press => "press",
            Self::Select => "select",
            Self::Drag => "drag",
        }
    }
}

/// One typed adapter action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterAction {
    /// Kind of action.
    pub action: ActAction,
    /// Browse ref or selector.
    pub reference: String,
    /// Accessible role, when known.
    pub role: Option<String>,
    /// Accessible name, when known.
    pub name: Option<String>,
    /// Value for fill/type/select; never logged.
    pub value: Option<SensitiveString>,
    /// Key for press.
    pub key: Option<String>,
}

/// Screenshot encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenshotFormat {
    /// JPEG, preferred for vision cost.
    Jpeg,
    /// PNG.
    Png,
    /// WebP.
    Webp,
}

impl ScreenshotFormat {
    /// Stable lowercase name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Jpeg => "jpeg",
            Self::Png => "png",
            Self::Webp => "webp",
        }
    }

    /// File extension accepted by the artifact store.
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Jpeg => "jpg",
            Self::Png => "png",
            Self::Webp => "webp",
        }
    }
}

/// The only Browse-facing port.
pub trait BrowseAdapter: Send {
    /// Relay, extension, and profile status.
    fn status(&self) -> BrowserResult<BrowseStatus>;

    /// Open a tab at an already-authorized URL.
    fn open(&self, request: &AdapterOpen) -> BrowserResult<AdapterPage>;

    /// Read the outline.
    fn snapshot(&self, tab: BrowseTab, max_items: u16) -> BrowserResult<AdapterSnapshot>;

    /// Read the page through a fixed extraction expression.
    fn read_text(&self, tab: BrowseTab, max_bytes: usize) -> BrowserResult<AdapterText>;

    /// Capture the viewport or full page into `path`.
    fn screenshot(
        &self,
        tab: BrowseTab,
        path: &Path,
        format: ScreenshotFormat,
        full_page: bool,
    ) -> BrowserResult<AdapterScreenshot>;

    /// Wait for a page condition.
    fn wait(
        &self,
        tab: BrowseTab,
        condition: &WaitCondition,
        timeout_ms: u64,
    ) -> BrowserResult<AdapterWait>;

    /// Perform one input action.
    fn act(&self, tab: BrowseTab, action: &AdapterAction) -> BrowserResult<AdapterActionResult>;

    /// Scroll by a pixel delta.
    fn scroll(
        &self,
        tab: BrowseTab,
        delta_x: i32,
        delta_y: i32,
    ) -> BrowserResult<AdapterActionResult>;

    /// Hover an element.
    fn hover(&self, tab: BrowseTab, reference: &str) -> BrowserResult<AdapterActionResult>;

    /// Upload a gateway-owned path into a file input.
    fn upload(
        &self,
        tab: BrowseTab,
        reference: &str,
        path: &Path,
    ) -> BrowserResult<AdapterActionResult>;

    /// Ask a human and wait for Continue.
    fn handoff(
        &self,
        tab: BrowseTab,
        reason: &str,
        timeout_ms: u64,
    ) -> BrowserResult<HandoffOutcome>;

    /// Close a tab.
    fn close_tab(&self, tab: BrowseTab) -> BrowserResult<()>;

    /// Capture redacted network metadata.
    fn capture_network(
        &self,
        _tab: BrowseTab,
        _duration_ms: u64,
        _max_bytes: u64,
    ) -> BrowserResult<AdapterCapture> {
        Err(BrowserError::Unavailable("capture_network"))
    }

    /// Capture console output.
    fn capture_console(&self, _tab: BrowseTab, _max_bytes: u64) -> BrowserResult<AdapterCapture> {
        Err(BrowserError::Unavailable("capture_console"))
    }

    /// Record the tab into `path`.
    fn record(
        &self,
        _tab: BrowseTab,
        _path: &Path,
        _duration_ms: u64,
    ) -> BrowserResult<AdapterCapture> {
        Err(BrowserError::Unavailable("record"))
    }
}

/// Stable digest for a page identity and visible outline.
pub(crate) fn digest_page(url: &str, title: &str, outline: &str) -> ContentHash {
    let mut material = String::with_capacity(url.len() + title.len() + outline.len() + 2);
    material.push_str(url);
    material.push('\n');
    material.push_str(title);
    material.push('\n');
    material.push_str(outline);
    ContentHash::compute_bytes(material.as_bytes())
}

pub(crate) fn action_arguments(
    tab: BrowseTab,
    action: &AdapterAction,
) -> BrowserResult<(&'static str, Value)> {
    let tab_id = tab.value();
    let target = &action.reference;
    let pair = match action.action {
        ActAction::Click => ("click", json!({ "tab": tab_id, "target": target })),
        ActAction::Fill => {
            let value = action
                .value
                .as_ref()
                .ok_or(BrowserError::InvalidRequest("value"))?;
            (
                "fill",
                json!({ "tab": tab_id, "target": target, "value": value.expose() }),
            )
        }
        ActAction::Type => {
            let value = action
                .value
                .as_ref()
                .ok_or(BrowserError::InvalidRequest("value"))?;
            (
                "type",
                json!({ "tab": tab_id, "target": target, "text": value.expose() }),
            )
        }
        ActAction::Press => {
            let key = action
                .key
                .as_ref()
                .ok_or(BrowserError::InvalidRequest("key"))?;
            ("press", json!({ "tab": tab_id, "key": key }))
        }
        ActAction::Select => {
            let value = action
                .value
                .as_ref()
                .ok_or(BrowserError::InvalidRequest("value"))?;
            (
                "select",
                json!({ "tab": tab_id, "target": target, "value": value.expose() }),
            )
        }
        ActAction::Drag => {
            let value = action
                .value
                .as_ref()
                .ok_or(BrowserError::InvalidRequest("value"))?;
            (
                "drag",
                json!({ "tab": tab_id, "from": target, "to": value.expose() }),
            )
        }
    };
    Ok(pair)
}

pub(crate) fn page_from_value(value: &Value, tab: BrowseTab) -> AdapterPage {
    let outline = value
        .get("outline")
        .or_else(|| value.get("text"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    page_from_outline(value, tab, outline)
}

pub(crate) fn page_from_outline(value: &Value, tab: BrowseTab, outline: &str) -> AdapterPage {
    let url = value
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let title = value
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    AdapterPage {
        tab,
        page_digest: digest_page(&url, &title, outline),
        url,
        title,
        challenge: challenge_from_value(value),
    }
}

pub(crate) fn challenge_from_value(value: &Value) -> Option<String> {
    let challenge = value.get("challenge")?;
    if let Some(text) = challenge.as_str() {
        return Some(text.to_owned());
    }
    challenge
        .get("message")
        .or_else(|| challenge.get("type"))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

pub(crate) fn content_text(value: &Value) -> String {
    let Some(items) = value.get("content").and_then(Value::as_array) else {
        return String::new();
    };
    let mut text = String::new();
    for item in items {
        if let Some(part) = item.get("text").and_then(Value::as_str) {
            text.push_str(part);
        }
    }
    text
}

pub(crate) fn text_value(value: &Value) -> String {
    if let Some(text) = value.as_str() {
        return text.to_owned();
    }
    for key in ["result", "value", "text"] {
        if let Some(text) = value.get(key).and_then(Value::as_str) {
            return text.to_owned();
        }
    }
    content_text(value)
}

pub(crate) fn capture_from_value(value: &Value) -> AdapterCapture {
    let text = text_value(value);
    let bytes = value
        .get("bytes")
        .and_then(Value::as_u64)
        .unwrap_or(text.len() as u64);
    let redactions = value
        .get("redactions")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    AdapterCapture {
        text,
        bytes,
        truncated: value
            .get("truncated")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        redactions,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sensitive_values_are_redacted_in_debug() {
        let value = SensitiveString::new("hunter2");
        assert_eq!(format!("{value:?}"), "<redacted>");
        assert!(!format!("{value:?}").contains("hunter2"));
        assert_eq!(value.digest(), ContentHash::compute_bytes(b"hunter2"));
    }

    #[test]
    fn page_digest_is_stable_and_sensitive_to_content() {
        let first = digest_page("https://example.com", "t", "body");
        let second = digest_page("https://example.com", "t", "body");
        let changed = digest_page("https://example.com", "t", "body2");
        assert_eq!(first, second);
        assert_ne!(first, changed);
    }

    #[test]
    fn format_extensions_match_the_artifact_store() {
        assert_eq!(ScreenshotFormat::Jpeg.extension(), "jpg");
        assert_eq!(ScreenshotFormat::Webp.as_str(), "webp");
    }
}
