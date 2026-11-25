//! In-memory Browse double. Compiled only for tests.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

use sheeps_core::hash::ContentHash;

use crate::adapter::{
    ActAction, AdapterAction, AdapterActionResult, AdapterCapture, AdapterOpen, AdapterPage,
    AdapterScreenshot, AdapterSnapshot, AdapterText, AdapterWait, BrowseAdapter, BrowseStatus,
    HandoffOutcome, ScreenshotFormat, WaitCondition, digest_page,
};
use crate::error::{BrowserError, BrowserResult};
use crate::session::BrowseTab;

#[derive(Debug, Clone)]
struct FakeTab {
    url: String,
    title: String,
    text: String,
    digest: ContentHash,
    read_only: bool,
}

impl FakeTab {
    fn page(&self, tab: BrowseTab, challenge: Option<String>) -> AdapterPage {
        AdapterPage {
            tab,
            url: self.url.clone(),
            title: self.title.clone(),
            page_digest: self.digest,
            challenge,
        }
    }

    fn refresh(&mut self) {
        self.digest = digest_page(&self.url, &self.title, &self.text);
    }
}

#[derive(Debug)]
struct FakeState {
    next_tab: u32,
    tabs: BTreeMap<u32, FakeTab>,
    calls: Vec<String>,
    offline: bool,
    challenge_on_open: Option<String>,
    handoff: HandoffOutcome,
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
                challenge_on_open: None,
                handoff: HandoffOutcome::Continued,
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

    /// Make the next open return a challenge.
    pub(crate) fn set_challenge_on_open(&self, challenge: Option<&str>) {
        self.lock().challenge_on_open = challenge.map(str::to_owned);
    }

    /// Configure the next handoff result.
    pub(crate) fn set_handoff(&self, outcome: HandoffOutcome) {
        self.lock().handoff = outcome;
    }

    /// Calls observed, in order.
    pub(crate) fn calls(&self) -> Vec<String> {
        self.lock().calls.clone()
    }

    /// Number of live tabs.
    pub(crate) fn tab_count(&self) -> usize {
        self.lock().tabs.len()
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
    fn status(&self) -> BrowserResult<BrowseStatus> {
        let mut state = self.lock();
        Self::record(&mut state, "status");
        if state.offline {
            return Err(BrowserError::BrowserOffline);
        }
        Ok(BrowseStatus {
            version: "0.1.5".into(),
            connected: true,
            browsers: vec![crate::adapter::BrowserSummary {
                id: "fake-chrome".into(),
                kind: "chromium".into(),
                connected: true,
            }],
            extension_protocol: Some("1".into()),
            next_step: None,
        })
    }

    fn open(&self, request: &AdapterOpen) -> BrowserResult<AdapterPage> {
        let mut state = self.lock();
        Self::record(&mut state, "open");
        if state.offline {
            return Err(BrowserError::BrowserOffline);
        }
        state.next_tab += 1;
        let id = state.next_tab;
        let text = format!("page at {}", request.url);
        let digest = digest_page(&request.url, "Fake", &text);
        let tab = FakeTab {
            url: request.url.clone(),
            title: "Fake".into(),
            text,
            digest,
            read_only: request.read_only,
        };
        let page = tab.page(BrowseTab::new(id), None);
        state.tabs.insert(id, tab);
        let challenge = state.challenge_on_open.clone();
        Ok(AdapterPage { challenge, ..page })
    }

    fn snapshot(&self, tab: BrowseTab, _max_items: u16) -> BrowserResult<AdapterSnapshot> {
        let mut state = self.lock();
        Self::record(&mut state, "snapshot");
        if state.offline {
            return Err(BrowserError::BrowserOffline);
        }
        let page = Self::tab(&state, tab)?.page(tab, None);
        let outline = Self::tab(&state, tab)?.text.clone();
        Ok(AdapterSnapshot {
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
        Ok(AdapterText {
            page: source.page(tab, None),
            digest: ContentHash::compute_bytes(text.as_bytes()),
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
        let page = Self::tab(&state, tab)?.page(tab, None);
        Ok(AdapterScreenshot {
            page,
            path: path.to_path_buf(),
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
        if !matched {
            return Err(BrowserError::Unavailable("wait_timeout"));
        }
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
        let source = Self::tab_mut(&mut state, tab)?;
        if source.read_only {
            return Err(BrowserError::ReadOnly);
        }
        source.text.push_str(&format!(
            " [{}:{}]",
            action.action.as_str(),
            action.reference
        ));
        source.refresh();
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
        source.refresh();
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
        source.refresh();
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
        if !path.is_file() {
            return Err(BrowserError::ArtifactDenied("missing"));
        }
        let source = Self::tab_mut(&mut state, tab)?;
        if source.read_only {
            return Err(BrowserError::ReadOnly);
        }
        source.text.push_str(&format!(" [upload:{reference}]"));
        source.refresh();
        Ok(AdapterActionResult {
            page: source.page(tab, None),
            message: None,
        })
    }

    fn handoff(
        &self,
        tab: BrowseTab,
        _reason: &str,
        _timeout_ms: u64,
    ) -> BrowserResult<HandoffOutcome> {
        let mut state = self.lock();
        Self::record(&mut state, "handoff");
        if state.offline {
            return Err(BrowserError::BrowserOffline);
        }
        let _ = Self::tab(&state, tab)?;
        Ok(state.handoff)
    }

    fn close_tab(&self, tab: BrowseTab) -> BrowserResult<()> {
        let mut state = self.lock();
        Self::record(&mut state, "close_tab");
        if state.offline {
            return Err(BrowserError::BrowserOffline);
        }
        state
            .tabs
            .remove(&tab.value())
            .map(|_| ())
            .ok_or(BrowserError::TabGone)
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
    use super::*;

    fn open(fake: &FakeBrowse) -> AdapterPage {
        fake.open(&AdapterOpen {
            url: "https://example.com".into(),
            read_only: false,
            group: "run".into(),
            allowed_origins: vec!["https://example.com".into()],
            profile_id: "ephemeral".into(),
        })
        .unwrap()
    }

    #[test]
    fn fake_open_read_and_act_change_the_page_digest() {
        let fake = FakeBrowse::new();
        let page = open(&fake);
        let before = fake.snapshot(page.tab, 80).unwrap();
        fake.act(
            page.tab,
            &AdapterAction {
                action: ActAction::Click,
                reference: "e1".into(),
                role: Some("button".into()),
                name: Some("Send".into()),
                value: None,
                key: None,
            },
        )
        .unwrap();
        let after = fake.snapshot(page.tab, 80).unwrap();
        assert_ne!(before.page.page_digest, after.page.page_digest);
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
                profile_id: "ephemeral".into(),
            })
            .unwrap();
        let error = fake
            .act(
                page.tab,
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
        assert_eq!(error, BrowserError::ReadOnly);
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
}
