//! In-memory Browse double. Compiled only for tests.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

use crate::adapter::{
    AdapterAction, AdapterActionResult, AdapterCapture, AdapterOpen, AdapterPage,
    AdapterScreenshot, AdapterSnapshot, AdapterText, AdapterWait, BrowseAdapter, BrowseStatus,
    BrowserSummary, HandoffOutcome, HandoffStatus, HandoffTicket, ScreenshotFormat, WaitCondition,
    digest_page,
};
use crate::error::{BrowserError, BrowserResult};
use crate::session::BrowseTab;
use sheeps_core::hash::ContentHash;

#[derive(Debug, Clone)]
struct FakeTab {
    url: String,
    title: String,
    text: String,
    read_only: bool,
    browser_id: String,
    group: String,
}

impl FakeTab {
    fn page(&self, tab: BrowseTab, challenge: Option<String>) -> AdapterPage {
        AdapterPage {
            tab,
            browser_id: Some(self.browser_id.clone()),
            url: self.url.clone(),
            title: self.title.clone(),
            challenge,
            profile_dir: None,
        }
    }
}

#[derive(Debug)]
struct FakeState {
    next_tab: u32,
    tabs: BTreeMap<u32, FakeTab>,
    calls: Vec<String>,
    offline: bool,
    connected: bool,
    browsers: Vec<(String, bool)>,
    challenge_on_open: Option<String>,
    challenge_on_snapshot: Option<String>,
    handoff: HandoffOutcome,
    pending_polls: u32,
    handoff_polls: BTreeMap<u64, u32>,
    next_ticket: u64,
    close_fails: bool,
    act_fails: bool,
    ambiguous_open: bool,
    snapshot_url: Option<String>,
    opened_browsers: Vec<String>,
    opened_groups: Vec<String>,
    screenshot_path: Option<std::path::PathBuf>,
    snapshot_limits: Vec<u16>,
    upload_paths: Vec<std::path::PathBuf>,
}

/// Deterministic Browse implementation for gateway tests.
#[derive(Debug, Clone)]
pub(crate) struct FakeBrowse {
    state: Arc<Mutex<FakeState>>,
}

impl Default for FakeBrowse {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeBrowse {
    /// Online fake with no tabs.
    pub(crate) fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(FakeState {
                next_tab: 0,
                tabs: BTreeMap::new(),
                calls: Vec::new(),
                offline: false,
                connected: true,
                browsers: vec![("fake-chrome".to_owned(), true)],
                challenge_on_open: None,
                challenge_on_snapshot: None,
                handoff: HandoffOutcome::Continued,
                pending_polls: 0,
                handoff_polls: BTreeMap::new(),
                next_ticket: 0,
                close_fails: false,
                act_fails: false,
                ambiguous_open: false,
                snapshot_url: None,
                opened_browsers: Vec::new(),
                opened_groups: Vec::new(),
                screenshot_path: None,
                snapshot_limits: Vec::new(),
                upload_paths: Vec::new(),
            })),
        }
    }

    fn lock(&self) -> MutexGuard<'_, FakeState> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    /// Simulate a relay or browser outage.
    pub(crate) fn set_offline(&self, offline: bool) {
        self.lock().offline = offline;
    }

    /// Make `status` report a disconnected extension.
    pub(crate) fn set_connected(&self, connected: bool) {
        self.lock().connected = connected;
    }

    /// Replace the browsers `status` reports.
    pub(crate) fn set_browsers(&self, browsers: Vec<(&str, bool)>) {
        self.lock().browsers = browsers
            .into_iter()
            .map(|(id, connected)| (id.to_owned(), connected))
            .collect();
    }

    /// Make `open` create a tab and then report an ambiguous result, so the
    /// gateway never receives a handle.
    pub(crate) fn set_ambiguous_open(&self, ambiguous: bool) {
        self.lock().ambiguous_open = ambiguous;
    }

    /// Make the next open return a challenge.
    pub(crate) fn set_challenge_on_open(&self, challenge: Option<&str>) {
        self.lock().challenge_on_open = challenge.map(str::to_owned);
    }

    /// Make every snapshot report a challenge.
    pub(crate) fn set_challenge_on_snapshot(&self, challenge: Option<&str>) {
        self.lock().challenge_on_snapshot = challenge.map(str::to_owned);
    }

    /// Forget a Browse tab, as if the browser closed it.
    pub(crate) fn forget_tab(&self, tab: BrowseTab) {
        self.lock().tabs.remove(&tab.value());
    }

    /// Configure the final handoff result.
    pub(crate) fn set_handoff(&self, outcome: HandoffOutcome) {
        self.lock().handoff = outcome;
    }

    /// Make a handoff stay pending for this many polls.
    pub(crate) fn set_pending_polls(&self, polls: u32) {
        self.lock().pending_polls = polls;
    }

    /// Make `close_tab` fail without closing.
    pub(crate) fn set_close_fails(&self, fails: bool) {
        self.lock().close_fails = fails;
    }

    /// Make `act` and `upload` fail after the request was "sent".
    pub(crate) fn set_act_fails(&self, fails: bool) {
        self.lock().act_fails = fails;
    }

    /// Report this URL from every snapshot, simulating a redirect.
    /// Replace the visible text (and therefore the outline) of every tab.
    pub(crate) fn set_text(&self, text: &str) {
        let mut state = self.lock();
        for tab in state.tabs.values_mut() {
            tab.text = text.to_owned();
        }
    }

    /// Snapshot item limits requested so far.
    pub(crate) fn snapshot_limits(&self) -> Vec<u16> {
        self.lock().snapshot_limits.clone()
    }

    pub(crate) fn set_snapshot_url(&self, url: Option<&str>) {
        self.lock().snapshot_url = url.map(str::to_owned);
    }

    /// Make the next screenshot report a path the gateway did not choose.
    pub(crate) fn set_screenshot_path(&self, path: Option<std::path::PathBuf>) {
        self.lock().screenshot_path = path;
    }

    /// Change every page behind the gateway's back.
    pub(crate) fn drift_pages(&self, suffix: &str) {
        for tab in self.lock().tabs.values_mut() {
            tab.text.push_str(suffix);
        }
    }

    /// Calls observed, in order.
    pub(crate) fn calls(&self) -> Vec<String> {
        self.lock().calls.clone()
    }

    /// Number of live tabs.
    pub(crate) fn tab_count(&self) -> usize {
        self.lock().tabs.len()
    }

    /// Browser ids passed to `open`.
    pub(crate) fn opened_browsers(&self) -> Vec<String> {
        self.lock().opened_browsers.clone()
    }

    pub(crate) fn opened_groups(&self) -> Vec<String> {
        self.lock().opened_groups.clone()
    }

    /// Paths handed to `upload`.
    pub(crate) fn upload_paths(&self) -> Vec<std::path::PathBuf> {
        self.lock().upload_paths.clone()
    }

    fn record(state: &mut FakeState, call: &str) {
        state.calls.push(call.to_owned());
    }

    fn tab(state: &FakeState, tab: BrowseTab) -> BrowserResult<&FakeTab> {
        state.tabs.get(&tab.value()).ok_or(BrowserError::TabGone)
    }

    fn tab_mut(state: &mut FakeState, tab: BrowseTab) -> BrowserResult<&mut FakeTab> {
        state
            .tabs
            .get_mut(&tab.value())
            .ok_or(BrowserError::TabGone)
    }
}

impl BrowseAdapter for FakeBrowse {
    fn profile_isolation_proven(&self, _profile: &crate::profile::ProfileBinding) -> bool {
        true
    }

    fn status(&self) -> BrowserResult<BrowseStatus> {
        let mut state = self.lock();
        Self::record(&mut state, "status");
        if state.offline {
            return Err(BrowserError::BrowserOffline);
        }
        Ok(BrowseStatus {
            version: "0.1.5".into(),
            connected: state.connected,
            browsers: state
                .browsers
                .iter()
                .map(|(id, connected)| BrowserSummary {
                    id: id.clone(),
                    kind: "chromium".into(),
                    connected: *connected,
                    profile_dir: None,
                    pid: None,
                })
                .collect(),
            extension_protocol: Some("1".into()),
            next_step: None,
            profile_dir: None,
        })
    }

    fn open(&self, request: &AdapterOpen) -> BrowserResult<AdapterPage> {
        let mut state = self.lock();
        Self::record(&mut state, "open");
        if state.offline {
            return Err(BrowserError::BrowserOffline);
        }
        state.opened_browsers.push(request.browser_id.clone());
        state.opened_groups.push(request.group.clone());
        state.next_tab += 1;
        let id = state.next_tab;
        let tab = FakeTab {
            url: request.url.clone(),
            title: "Fake".into(),
            text: format!("page at {}", request.url),
            read_only: request.read_only,
            browser_id: request.browser_id.clone(),
            group: request.group.clone(),
        };
        let challenge = state.challenge_on_open.clone();
        let page = tab.page(BrowseTab::new(id), challenge);
        state.tabs.insert(id, tab);
        if state.ambiguous_open {
            // The tab exists but the gateway never gets its handle.
            return Err(BrowserError::AmbiguousResult("open"));
        }
        Ok(page)
    }

    fn snapshot(&self, tab: BrowseTab, max_items: u16) -> BrowserResult<AdapterSnapshot> {
        let mut state = self.lock();
        Self::record(&mut state, "snapshot");
        if state.offline {
            return Err(BrowserError::BrowserOffline);
        }
        state.snapshot_limits.push(max_items);
        let override_url = state.snapshot_url.clone();
        let challenge = state.challenge_on_snapshot.clone();
        let source = Self::tab(&state, tab)?;
        let mut page = source.page(tab, challenge);
        if let Some(url) = override_url {
            page.url = url;
        }
        let outline = source
            .text
            .lines()
            .take(usize::from(max_items))
            .collect::<Vec<_>>()
            .join("\n");
        Ok(AdapterSnapshot {
            digest: digest_page(&page.url, &page.title, &outline),
            page,
            outline,
            truncated: false,
        })
    }

    fn read_text(&self, tab: BrowseTab, max_bytes: usize) -> BrowserResult<AdapterText> {
        let mut state = self.lock();
        Self::record(&mut state, "read_text");
        if state.offline {
            return Err(BrowserError::BrowserOffline);
        }
        let source = Self::tab(&state, tab)?;
        let truncated = source.text.len() > max_bytes;
        let text = if truncated {
            source.text.chars().take(max_bytes).collect()
        } else {
            source.text.clone()
        };
        let full = source.text.clone();
        let page = source.page(tab, state.challenge_on_snapshot.clone());
        Ok(AdapterText {
            digest: digest_page(&page.url, &page.title, &full),
            page,
            text,
            truncated,
        })
    }

    fn screenshot(
        &self,
        tab: BrowseTab,
        path: &Path,
        _format: ScreenshotFormat,
        _full_page: bool,
    ) -> BrowserResult<AdapterScreenshot> {
        let mut state = self.lock();
        Self::record(&mut state, "screenshot");
        if state.offline {
            return Err(BrowserError::BrowserOffline);
        }
        let bytes = b"fake-image";
        std::fs::write(path, bytes).map_err(|_| BrowserError::Unavailable("fake_write"))?;
        let reported = state
            .screenshot_path
            .clone()
            .unwrap_or_else(|| path.to_path_buf());
        let page = Self::tab(&state, tab)?.page(tab, None);
        Ok(AdapterScreenshot {
            page,
            path: reported,
            bytes: bytes.len() as u64,
            digest: ContentHash::compute_bytes(bytes),
        })
    }

    fn wait(
        &self,
        tab: BrowseTab,
        condition: &WaitCondition,
        _timeout_ms: u64,
    ) -> BrowserResult<AdapterWait> {
        let mut state = self.lock();
        Self::record(&mut state, "wait");
        if state.offline {
            return Err(BrowserError::BrowserOffline);
        }
        let source = Self::tab(&state, tab)?;
        let matched = match condition {
            WaitCondition::Text(text) => source.text.contains(text),
            WaitCondition::UrlContains(url) => source.url.contains(url),
            WaitCondition::Selector(_) | WaitCondition::Load => true,
        };
        Ok(AdapterWait {
            page: source.page(tab, None),
            matched,
        })
    }

    fn act(&self, tab: BrowseTab, action: &AdapterAction) -> BrowserResult<AdapterActionResult> {
        let mut state = self.lock();
        Self::record(&mut state, "act");
        if state.offline {
            return Err(BrowserError::BrowserOffline);
        }
        if state.act_fails {
            return Err(BrowserError::AmbiguousResult("act"));
        }
        let source = Self::tab_mut(&mut state, tab)?;
        if source.read_only {
            return Err(BrowserError::ReadOnly);
        }
        source.text.push_str(&format!(
            " [{}:{}]",
            action.action.as_str(),
            action.reference
        ));
        Ok(AdapterActionResult {
            page: source.page(tab, None),
            message: Some(action.action.as_str().to_owned()),
        })
    }

    fn scroll(
        &self,
        tab: BrowseTab,
        delta_x: i32,
        delta_y: i32,
    ) -> BrowserResult<AdapterActionResult> {
        let mut state = self.lock();
        Self::record(&mut state, "scroll");
        if state.offline {
            return Err(BrowserError::BrowserOffline);
        }
        let source = Self::tab_mut(&mut state, tab)?;
        source
            .text
            .push_str(&format!(" [scroll:{delta_x}:{delta_y}]"));
        Ok(AdapterActionResult {
            page: source.page(tab, None),
            message: None,
        })
    }

    fn hover(&self, tab: BrowseTab, reference: &str) -> BrowserResult<AdapterActionResult> {
        let mut state = self.lock();
        Self::record(&mut state, "hover");
        if state.offline {
            return Err(BrowserError::BrowserOffline);
        }
        let source = Self::tab_mut(&mut state, tab)?;
        source.text.push_str(&format!(" [hover:{reference}]"));
        Ok(AdapterActionResult {
            page: source.page(tab, None),
            message: None,
        })
    }

    fn upload(
        &self,
        tab: BrowseTab,
        reference: &str,
        path: &Path,
    ) -> BrowserResult<AdapterActionResult> {
        let mut state = self.lock();
        Self::record(&mut state, "upload");
        if state.offline {
            return Err(BrowserError::BrowserOffline);
        }
        if state.act_fails {
            return Err(BrowserError::AmbiguousResult("upload"));
        }
        if !path.is_file() {
            return Err(BrowserError::ArtifactDenied("missing"));
        }
        state.upload_paths.push(path.to_path_buf());
        let source = Self::tab_mut(&mut state, tab)?;
        if source.read_only {
            return Err(BrowserError::ReadOnly);
        }
        source.text.push_str(&format!(" [upload:{reference}]"));
        Ok(AdapterActionResult {
            page: source.page(tab, None),
            message: None,
        })
    }

    fn handoff_start(
        &self,
        tab: BrowseTab,
        _reason: &str,
        _timeout_ms: u64,
    ) -> BrowserResult<HandoffTicket> {
        let mut state = self.lock();
        Self::record(&mut state, "handoff_start");
        if state.offline {
            return Err(BrowserError::BrowserOffline);
        }
        let _ = Self::tab(&state, tab)?;
        state.next_ticket += 1;
        let id = state.next_ticket;
        let polls = state.pending_polls;
        state.handoff_polls.insert(id, polls);
        Ok(HandoffTicket::new(id))
    }

    fn handoff_poll(&self, ticket: HandoffTicket) -> BrowserResult<HandoffStatus> {
        let mut state = self.lock();
        Self::record(&mut state, "handoff_poll");
        let outcome = state.handoff;
        let remaining = state
            .handoff_polls
            .get_mut(&ticket.value())
            .ok_or(BrowserError::AmbiguousResult("handoff"))?;
        if *remaining > 0 {
            *remaining -= 1;
            return Ok(HandoffStatus::Pending);
        }
        state.handoff_polls.remove(&ticket.value());
        Ok(HandoffStatus::Done(outcome))
    }

    fn handoff_cancel(&self, ticket: HandoffTicket) -> BrowserResult<()> {
        let mut state = self.lock();
        Self::record(&mut state, "handoff_cancel");
        state.handoff_polls.remove(&ticket.value());
        Ok(())
    }

    fn close_tab(&self, tab: BrowseTab) -> BrowserResult<()> {
        let mut state = self.lock();
        Self::record(&mut state, "close_tab");
        if state.offline {
            return Err(BrowserError::BrowserOffline);
        }
        if state.close_fails {
            return Err(BrowserError::AmbiguousResult("tabs"));
        }
        state
            .tabs
            .remove(&tab.value())
            .map(|_| ())
            .ok_or(BrowserError::TabGone)
    }

    fn close_group(&self, group: &str) -> BrowserResult<()> {
        let mut state = self.lock();
        Self::record(&mut state, "close_group");
        if state.offline {
            return Err(BrowserError::BrowserOffline);
        }
        state.tabs.retain(|_, tab| tab.group != group);
        Ok(())
    }

    fn capture_network(
        &self,
        _tab: BrowseTab,
        _duration_ms: u64,
        _max_bytes: u64,
    ) -> BrowserResult<AdapterCapture> {
        let mut state = self.lock();
        Self::record(&mut state, "capture_network");
        if state.offline {
            return Err(BrowserError::BrowserOffline);
        }
        Ok(AdapterCapture {
            text: "GET https://example.com [authorization: redacted]".into(),
            bytes: 48,
            truncated: false,
            redactions: vec!["authorization".into()],
        })
    }

    fn capture_console(&self, _tab: BrowseTab, _max_bytes: u64) -> BrowserResult<AdapterCapture> {
        let mut state = self.lock();
        Self::record(&mut state, "capture_console");
        if state.offline {
            return Err(BrowserError::BrowserOffline);
        }
        Ok(AdapterCapture {
            text: "log: ready".into(),
            bytes: 10,
            truncated: false,
            redactions: Vec::new(),
        })
    }

    fn record(
        &self,
        _tab: BrowseTab,
        path: &Path,
        _duration_ms: u64,
    ) -> BrowserResult<AdapterCapture> {
        let mut state = self.lock();
        Self::record(&mut state, "record");
        if state.offline {
            return Err(BrowserError::BrowserOffline);
        }
        let bytes = b"fake-video";
        std::fs::write(path, bytes).map_err(|_| BrowserError::Unavailable("fake_write"))?;
        Ok(AdapterCapture {
            text: String::new(),
            bytes: bytes.len() as u64,
            truncated: false,
            redactions: Vec::new(),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::adapter::ActAction;

    fn open(fake: &FakeBrowse) -> AdapterPage {
        fake.open(&AdapterOpen {
            url: "https://example.com".into(),
            read_only: false,
            group: "run".into(),
            allowed_origins: vec!["https://example.com".into()],
            browser_id: "fake-chrome".into(),
            profile_dir: PathBuf::new(),
        })
        .unwrap()
    }

    fn click(reference: &str) -> AdapterAction {
        AdapterAction {
            action: ActAction::Click,
            reference: reference.into(),
            role: None,
            name: None,
            value: None,
            key: None,
        }
    }

    #[test]
    fn fake_act_changes_the_snapshot_digest() {
        let fake = FakeBrowse::new();
        let page = open(&fake);
        let before = fake.snapshot(page.tab, 80).unwrap();
        fake.act(page.tab, &click("e1")).unwrap();
        let after = fake.snapshot(page.tab, 80).unwrap();
        assert_ne!(before.digest, after.digest);
    }

    #[test]
    fn fake_read_only_refuses_actions() {
        let fake = FakeBrowse::new();
        let page = fake
            .open(&AdapterOpen {
                url: "https://example.com".into(),
                read_only: true,
                group: "run".into(),
                allowed_origins: vec!["https://example.com".into()],
                browser_id: "fake-chrome".into(),
                profile_dir: PathBuf::new(),
            })
            .unwrap();
        assert_eq!(
            fake.act(page.tab, &click("e1")).unwrap_err(),
            BrowserError::ReadOnly
        );
    }

    #[test]
    fn fake_challenge_and_offline_are_deterministic() {
        let fake = FakeBrowse::new();
        fake.set_challenge_on_open(Some("captcha"));
        let page = open(&fake);
        assert_eq!(page.challenge.as_deref(), Some("captcha"));
        fake.set_offline(true);
        assert_eq!(fake.status().unwrap_err(), BrowserError::BrowserOffline);
    }

    #[test]
    fn fake_handoff_stays_pending_then_finishes() {
        let fake = FakeBrowse::new();
        let page = open(&fake);
        fake.set_pending_polls(2);
        let ticket = fake.handoff_start(page.tab, "login", 1_000).unwrap();
        assert_eq!(fake.handoff_poll(ticket), Ok(HandoffStatus::Pending));
        assert_eq!(fake.handoff_poll(ticket), Ok(HandoffStatus::Pending));
        assert_eq!(
            fake.handoff_poll(ticket),
            Ok(HandoffStatus::Done(HandoffOutcome::Continued))
        );
    }
}
