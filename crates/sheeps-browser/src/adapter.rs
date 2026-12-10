//! Browse adapter boundary.
//!
//! The gateway is the only owner of an adapter. A bot never receives an
//! adapter, the relay token, the MCP server, a real tab id, or a browser id.
//! The adapter is the only component that speaks Browse. One generic
//! [`wire::WireAdapter`] implements [`BrowseAdapter`] over a [`wire::Wire`];
//! `CliWire` and `McpWire` only move bytes.
//!
//! Adapter types never appear in a bot-facing `ToolOutcome`.

pub mod cli;
#[cfg(test)]
pub(crate) mod fake;
pub mod mcp;
pub mod wire;

use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;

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
    /// Storage directory reported by Browse, when available.
    pub profile_dir: Option<String>,
    /// Dedicated browser process id reported by Browse, when available.
    pub pid: Option<u32>,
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
    /// Browse's own operator guidance. Backend/diagnostic only: it is never
    /// surfaced through a bot-facing outcome.
    pub next_step: Option<String>,
    /// Storage directory reported by Browse at status level, when available.
    pub profile_dir: Option<String>,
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
    /// Browse browser id, already verified against live status.
    pub browser_id: String,
    /// Dedicated `0700` per-profile storage directory owned by the gateway.
    pub profile_dir: PathBuf,
}

/// Outline items requested for every page-identity snapshot.
///
/// The digest is only stable if every observation asks for the same number of
/// items; a smaller `find` page must not produce a different digest for the
/// same page.
pub(crate) const OBSERVE_ITEMS: u16 = 200;

/// Page location returned by every adapter call.
///
/// It deliberately carries no digest: the only page digest in this crate is
/// the one computed from a snapshot, so two calls can never disagree about
/// what "the same page" means. A reported browser id, when present, is
/// checked against the browser the tab was opened in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterPage {
    /// Real Browse tab id.
    pub tab: BrowseTab,
    /// Browser id that owns the tab, when Browse reports it.
    pub browser_id: Option<String>,
    /// Current URL; empty when the response did not report one.
    pub url: String,
    /// Current title.
    pub title: String,
    /// Challenge text detected by Browse, if any.
    pub challenge: Option<String>,
    /// Storage directory reported by Browse for this tab, when available.
    pub profile_dir: Option<String>,
}

/// Snapshot outline and the single page digest derived from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterSnapshot {
    /// Page location.
    pub page: AdapterPage,
    /// Compact outline.
    pub outline: String,
    /// Whether Browse truncated the outline.
    pub truncated: bool,
    /// Digest of url, title, and outline.
    pub digest: ContentHash,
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
    /// Digest of the same observation that produced the text.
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

/// Final result of a human handoff.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandoffOutcome {
    /// The human continued.
    Continued,
    /// The handoff timed out.
    TimedOut,
    /// The tab or browser closed.
    Closed,
}

/// Progress of a started handoff.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandoffStatus {
    /// A human has not decided yet.
    Pending,
    /// The handoff ended.
    Done(HandoffOutcome),
}

/// Adapter-owned reference to one started handoff.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct HandoffTicket(u64);

impl HandoffTicket {
    /// Wrap an adapter-local id.
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    /// Adapter-local id.
    pub const fn value(self) -> u64 {
        self.0
    }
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
    /// Prove that this profile maps to an exclusive browser process and
    /// storage directory. The default is fail-closed: ordinary Browse browser
    /// ids do not establish profile/cookie isolation.
    fn profile_isolation_proven(&self, _profile: &crate::profile::ProfileBinding) -> bool {
        false
    }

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

    /// Ask a human to continue; returns at once with a ticket to poll.
    fn handoff_start(
        &self,
        tab: BrowseTab,
        reason: &str,
        timeout_ms: u64,
    ) -> BrowserResult<HandoffTicket>;

    /// Poll a started handoff without blocking.
    fn handoff_poll(&self, ticket: HandoffTicket) -> BrowserResult<HandoffStatus>;

    /// Cancel a started handoff and release adapter-side tracking.
    ///
    /// The gateway calls this when the tab closes, the run ends, or the
    /// handoff deadline passes, so a cancelled human prompt cannot outlive the
    /// session it belonged to.
    fn handoff_cancel(&self, ticket: HandoffTicket) -> BrowserResult<()>;

    /// Close a tab.
    fn close_tab(&self, tab: BrowseTab) -> BrowserResult<()>;

    /// Abandon every tab in a run group after an ambiguous open.
    ///
    /// The gateway never received a handle for a tab that may exist, so the
    /// only safe compensation is group-wide. A wire without a group close
    /// returns `Unavailable` and the leak is a declared gap.
    fn close_group(&self, group: &str) -> BrowserResult<()>;

    /// Capture redacted network metadata.
    fn capture_network(
        &self,
        tab: BrowseTab,
        duration_ms: u64,
        max_bytes: u64,
    ) -> BrowserResult<AdapterCapture>;

    /// Capture console output.
    fn capture_console(&self, tab: BrowseTab, max_bytes: u64) -> BrowserResult<AdapterCapture>;

    /// Record the tab into `path`.
    fn record(
        &self,
        tab: BrowseTab,
        path: &Path,
        duration_ms: u64,
    ) -> BrowserResult<AdapterCapture>;
}

/// Stable digest for a page identity and visible outline.
///
/// Every field is length-prefixed so no two distinct `(url, title, outline)`
/// triples can produce the same byte stream. A plain separator would let a
/// title absorb bytes from the outline and collide.
pub(crate) fn digest_page(url: &str, title: &str, outline: &str) -> ContentHash {
    let mut material = Vec::with_capacity(url.len() + title.len() + outline.len() + 32);
    material.extend_from_slice(b"sheeps-page-v1");
    for field in [url, title, outline] {
        material.extend_from_slice(&(field.len() as u64).to_le_bytes());
        material.extend_from_slice(field.as_bytes());
    }
    ContentHash::compute_bytes(&material)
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

pub(crate) fn page_of(value: &Value, tab: BrowseTab) -> AdapterPage {
    AdapterPage {
        tab,
        browser_id: value
            .get("browserId")
            .or_else(|| value.get("browser"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        url: value
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        title: value
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        challenge: challenge_from_value(value),
        profile_dir: readback_profile_dir(value),
    }
}

/// Read a reported storage directory from a Browse JSON payload.
pub(crate) fn readback_profile_dir(value: &Value) -> Option<String> {
    value
        .get("profileDir")
        .or_else(|| value.get("userDataDir"))
        .or_else(|| value.get("storageDir"))
        .and_then(Value::as_str)
        .filter(|dir| !dir.is_empty())
        .map(str::to_owned)
}

/// Verify that `path` is an existing, non-symlink directory with `0700`
/// permissions (on Unix) and return its canonical path.
pub(crate) fn verify_profile_dir(path: &Path) -> BrowserResult<PathBuf> {
    if path.as_os_str().is_empty() {
        return Err(BrowserError::Unavailable("profile_dir_unverified"));
    }
    let metadata = std::fs::symlink_metadata(path)
        .map_err(|_| BrowserError::Unavailable("profile_dir_unverified"))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(BrowserError::Unavailable("profile_dir_unverified"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if (metadata.permissions().mode() & 0o777) != 0o700 {
            return Err(BrowserError::Unavailable("profile_dir_permissions"));
        }
    }
    std::fs::canonicalize(path).map_err(|_| BrowserError::Unavailable("profile_dir_unverified"))
}

/// Read a tab id without truncating a value that does not fit in `u32`.
pub(crate) fn tab_from_value(value: &Value, operation: &'static str) -> BrowserResult<BrowseTab> {
    let failure = BrowserError::AdapterFailure {
        operation,
        retryable: false,
    };
    let raw = value
        .get("tab")
        .and_then(Value::as_u64)
        .ok_or_else(|| failure.clone())?;
    let id = u32::try_from(raw).map_err(|_| failure)?;
    Ok(BrowseTab::new(id))
}

/// Environment variables a Browse child may inherit. Everything else,
/// including relay tokens and cloud credentials, is dropped.
const ENVIRONMENT_ALLOWLIST: [&str; 12] = [
    "PATH",
    "HOME",
    "USER",
    "LANG",
    "LC_ALL",
    "TMPDIR",
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "XAUTHORITY",
    "XDG_RUNTIME_DIR",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
];

/// Browse primitives a public wire path may dispatch. `eval` is deliberately
/// absent; the fixed text extraction is a separate internal path.
pub(crate) const PUBLIC_PRIMITIVES: [&str; 19] = [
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
    "network",
    "console",
    "recording",
];

/// Primitives that must never be exposed or dispatched by a public path.
pub(crate) const FORBIDDEN_PRIMITIVES: [&str; 4] = ["eval", "execute", "settings", "webmcp"];

/// Minimum Browse tool surface the gateway needs from an MCP catalog.
pub(crate) const REQUIRED_PRIMITIVES: [&str; 16] = [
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

/// Whether a primitive may be dispatched through a public wire path.
pub(crate) fn is_public_primitive(name: &str) -> bool {
    PUBLIC_PRIMITIVES.contains(&name) && !FORBIDDEN_PRIMITIVES.contains(&name)
}

/// Clear the environment and copy back only the allowlist.
pub(crate) fn restrict_environment(command: &mut Command) {
    command.env_clear();
    for key in ENVIRONMENT_ALLOWLIST {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    command.env("OPENCODE_BROWSER_TOOLS", OsString::from("plain"));
    command.env("OPENCODE_BROWSER_AUTO_UPDATE", OsString::from("off"));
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

/// Whether a wire error payload says the tab no longer exists.
///
/// Browse has no documented structured code for this, so the check is
/// conservative: an explicit tab code or a phrase that names a missing tab.
/// A match lets `tabs.close` forget the handle; anything else stays ambiguous.
pub(crate) fn indicates_tab_gone(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    if lower.contains("tab_not_found") || lower.contains("tab_gone") {
        return true;
    }
    lower.contains("tab")
        && (lower.contains("not found")
            || lower.contains("no such")
            || lower.contains("does not exist")
            || lower.contains("already closed")
            || lower.contains("is gone")
            || lower.contains("no longer"))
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
    fn page_digest_cannot_be_moved_between_fields() {
        // A separator-only encoding would make these two triples collide.
        assert_ne!(digest_page("ab", "c", ""), digest_page("a", "bc", ""));
        assert_ne!(digest_page("", "a", "bc"), digest_page("", "ab", "c"));
        assert_ne!(digest_page("a", "", "bc"), digest_page("a", "b", "c"));
    }

    #[test]
    fn format_extensions_match_the_artifact_store() {
        assert_eq!(ScreenshotFormat::Jpeg.extension(), "jpg");
        assert_eq!(ScreenshotFormat::Webp.as_str(), "webp");
    }

    #[test]
    fn tab_ids_are_not_truncated() {
        let fits = serde_json::json!({"tab": 7});
        assert_eq!(
            tab_from_value(&fits, "navigate").unwrap(),
            BrowseTab::new(7)
        );
        let overflow = serde_json::json!({"tab": 4_294_967_303_u64});
        assert!(tab_from_value(&overflow, "navigate").is_err());
        assert!(tab_from_value(&serde_json::json!({}), "navigate").is_err());
    }

    #[test]
    fn environment_is_cleared_to_an_allowlist() {
        let mut command = Command::new("true");
        restrict_environment(&mut command);
        let keys: Vec<String> = command
            .get_envs()
            .filter_map(|(key, value)| value.map(|_| key.to_string_lossy().into_owned()))
            .collect();
        assert!(keys.iter().any(|key| key == "OPENCODE_BROWSER_TOOLS"));
        for key in &keys {
            assert!(
                ENVIRONMENT_ALLOWLIST.contains(&key.as_str())
                    || key.starts_with("OPENCODE_BROWSER_"),
                "leaked {key}"
            );
        }
    }
}
