//! Permission classes `a0` through `a3` and the typed `browser.*` catalog.
//!
//! A class is never chosen by the model. The gateway derives the effective
//! class from the tool and the profile data class, then intersects it with the
//! grant ceiling.

use std::fmt;

use crate::error::{BrowserError, BrowserResult};
use crate::profile::DataClass;

/// Capataz approval class.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ApprovalClass {
    /// Read or reversible internal effect; no notification.
    A0,
    /// Reversible, limited mutation; notification only.
    A1,
    /// Human approval before the effect.
    A2,
    /// Double confirmation plus local step-up.
    A3,
}

impl ApprovalClass {
    /// Stable lowercase name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::A0 => "a0",
            Self::A1 => "a1",
            Self::A2 => "a2",
            Self::A3 => "a3",
        }
    }

    /// Numeric rank, ordered from least to most restrictive.
    pub const fn rank(self) -> u8 {
        match self {
            Self::A0 => 0,
            Self::A1 => 1,
            Self::A2 => 2,
            Self::A3 => 3,
        }
    }

    /// Whether this class fits under a grant ceiling.
    pub const fn fits(self, ceiling: Self) -> bool {
        self.rank() <= ceiling.rank()
    }

    /// Whether a human must decide before dispatch.
    pub const fn needs_human(self) -> bool {
        matches!(self, Self::A2 | Self::A3)
    }

    /// Whether a local step-up is also required.
    pub const fn needs_step_up(self) -> bool {
        matches!(self, Self::A3)
    }
}

impl fmt::Display for ApprovalClass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Every tool the sheep catalog can contain.
///
/// `eval`, `execute`, `settings`, and `webmcp` are deliberately absent: they
/// are not `browser.*` tools and they never reach a bot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BrowserTool {
    /// Relay, extension, profile, and tab health for the current run.
    Status,
    /// Open a new tab at a granted origin.
    Open,
    /// Return the fixed text extraction of the current tab.
    Read,
    /// Locate text or refs in the snapshot outline.
    Find,
    /// Capture the viewport as an artifact.
    Screenshot,
    /// Wait for text, URL, selector, or load state.
    Wait,
    /// Scroll the page.
    Scroll,
    /// Hover an element.
    Hover,
    /// Click, fill, type, press, select, or drag.
    Act,
    /// Upload an artifact into a file input.
    Upload,
    /// Import a download with a scan.
    Download,
    /// Ask a human to complete login, 2FA, captcha, or payment.
    Handoff,
    /// Capture redacted network metadata.
    CaptureNetwork,
    /// Capture page console output.
    CaptureConsole,
    /// Record a short tab video.
    Record,
    /// Close a tab owned by this run.
    TabsClose,
    /// Bind a persistent profile; human-only.
    ProfileBind,
    /// Lend the pastor's browser tab; human-only.
    PastorLend,
}

impl BrowserTool {
    /// Tools visible to a granted sheep, in catalog order.
    pub const ALL: [Self; 18] = [
        Self::Status,
        Self::Open,
        Self::Read,
        Self::Find,
        Self::Screenshot,
        Self::Wait,
        Self::Scroll,
        Self::Hover,
        Self::Act,
        Self::Upload,
        Self::Download,
        Self::Handoff,
        Self::CaptureNetwork,
        Self::CaptureConsole,
        Self::Record,
        Self::TabsClose,
        Self::ProfileBind,
        Self::PastorLend,
    ];

    /// Canonical `browser.*` name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Status => "browser.status",
            Self::Open => "browser.open",
            Self::Read => "browser.read",
            Self::Find => "browser.find",
            Self::Screenshot => "browser.screenshot",
            Self::Wait => "browser.wait",
            Self::Scroll => "browser.scroll",
            Self::Hover => "browser.hover",
            Self::Act => "browser.act",
            Self::Upload => "browser.upload",
            Self::Download => "browser.download",
            Self::Handoff => "browser.handoff",
            Self::CaptureNetwork => "browser.capture_network",
            Self::CaptureConsole => "browser.capture_console",
            Self::Record => "browser.record",
            Self::TabsClose => "browser.tabs.close",
            Self::ProfileBind => "browser.profile.bind",
            Self::PastorLend => "browser.pastor_lend",
        }
    }

    /// Base class before profile data classification is applied.
    pub const fn base_class(self) -> ApprovalClass {
        match self {
            Self::Status
            | Self::Read
            | Self::Find
            | Self::Screenshot
            | Self::Wait
            | Self::TabsClose => ApprovalClass::A0,
            Self::Open | Self::Scroll | Self::Hover | Self::Handoff | Self::CaptureConsole => {
                ApprovalClass::A1
            }
            Self::Act | Self::Upload | Self::Download | Self::CaptureNetwork | Self::Record => {
                ApprovalClass::A2
            }
            Self::ProfileBind | Self::PastorLend => ApprovalClass::A3,
        }
    }

    /// Effective class after the profile data class is known.
    ///
    /// Reading a confidential profile is visible but notified (`a1`); a
    /// restricted profile escalates reads to `a2`. Classification belongs to
    /// the profile and origin, never to the model.
    pub const fn class_for(self, data_class: DataClass) -> ApprovalClass {
        match (self, data_class) {
            (Self::Read | Self::Find | Self::Screenshot, DataClass::Confidential) => {
                ApprovalClass::A1
            }
            (Self::Read | Self::Find | Self::Screenshot, DataClass::Restricted) => {
                ApprovalClass::A2
            }
            _ => self.base_class(),
        }
    }

    /// Whether the gateway may replay this tool on a retry.
    pub const fn idempotent(self) -> bool {
        matches!(
            self,
            Self::Status
                | Self::Open
                | Self::Read
                | Self::Find
                | Self::Screenshot
                | Self::Wait
                | Self::Scroll
                | Self::Hover
                | Self::TabsClose
        )
    }

    /// Parse a canonical `browser.*` tool name.
    pub fn parse(name: &str) -> BrowserResult<Self> {
        let Some(short) = name.strip_prefix("browser.") else {
            return Err(BrowserError::UnknownTool);
        };
        match short {
            "status" => Ok(Self::Status),
            "open" => Ok(Self::Open),
            "read" => Ok(Self::Read),
            "find" => Ok(Self::Find),
            "screenshot" => Ok(Self::Screenshot),
            "wait" => Ok(Self::Wait),
            "scroll" => Ok(Self::Scroll),
            "hover" => Ok(Self::Hover),
            "act" => Ok(Self::Act),
            "upload" => Ok(Self::Upload),
            "download" => Ok(Self::Download),
            "handoff" => Ok(Self::Handoff),
            "capture_network" => Ok(Self::CaptureNetwork),
            "capture_console" => Ok(Self::CaptureConsole),
            "record" => Ok(Self::Record),
            "tabs.close" => Ok(Self::TabsClose),
            "profile.bind" => Ok(Self::ProfileBind),
            "pastor_lend" => Ok(Self::PastorLend),
            _ => Err(BrowserError::UnknownTool),
        }
    }
}

impl fmt::Display for BrowserTool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Description of one granted tool, safe to send to an MCP bridge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolDescriptor {
    /// Canonical `browser.*` name.
    pub name: String,
    /// Effective class for the bound profile.
    pub class: ApprovalClass,
    /// Whether the gateway may replay it safely.
    pub idempotent: bool,
    /// Short, non-sensitive description.
    pub description: &'static str,
}

impl ToolDescriptor {
    /// Build a descriptor from a known tool.
    pub fn new(tool: BrowserTool, class: ApprovalClass) -> Self {
        Self {
            name: tool.as_str().to_owned(),
            class,
            idempotent: tool.idempotent(),
            description: description(tool),
        }
    }
}

const fn description(tool: BrowserTool) -> &'static str {
    match tool {
        BrowserTool::Status => "report the current run's browser health and tabs",
        BrowserTool::Open => "open a tab at a granted origin",
        BrowserTool::Read => "read the current tab as untrusted text",
        BrowserTool::Find => "find text or refs in the current snapshot",
        BrowserTool::Screenshot => "capture the viewport into an artifact",
        BrowserTool::Wait => "wait for text, URL, selector, or load state",
        BrowserTool::Scroll => "scroll the current tab",
        BrowserTool::Hover => "hover an element in the current tab",
        BrowserTool::Act => "click, fill, type, press, select, or drag after approval",
        BrowserTool::Upload => "upload an artifact into a file input after approval",
        BrowserTool::Download => "import a download after approval and a scan",
        BrowserTool::Handoff => "ask a human to complete a login, 2FA, captcha, or payment",
        BrowserTool::CaptureNetwork => "capture redacted network metadata after approval",
        BrowserTool::CaptureConsole => "capture page console output",
        BrowserTool::Record => "record a short tab video after approval",
        BrowserTool::TabsClose => "close a tab owned by this run",
        BrowserTool::ProfileBind => "bind a persistent profile; human-only",
        BrowserTool::PastorLend => "lend the operator browser; human-only",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_round_trips_through_its_name() {
        for tool in BrowserTool::ALL {
            assert_eq!(BrowserTool::parse(tool.as_str()).unwrap(), tool);
        }
    }

    #[test]
    fn raw_primitives_are_not_browser_tools() {
        for raw in [
            "eval",
            "execute",
            "settings",
            "webmcp",
            "browser.raw_eval",
            "browser.eval",
            "browser.execute",
            "browser.settings",
        ] {
            assert_eq!(BrowserTool::parse(raw), Err(BrowserError::UnknownTool));
        }
    }

    #[test]
    fn classes_match_the_architecture_catalog() {
        assert_eq!(BrowserTool::Read.base_class(), ApprovalClass::A0);
        assert_eq!(BrowserTool::Open.base_class(), ApprovalClass::A1);
        assert_eq!(BrowserTool::Act.base_class(), ApprovalClass::A2);
        assert_eq!(BrowserTool::Upload.base_class(), ApprovalClass::A2);
        assert_eq!(BrowserTool::ProfileBind.base_class(), ApprovalClass::A3);
        assert_eq!(BrowserTool::PastorLend.base_class(), ApprovalClass::A3);
    }

    #[test]
    fn confidential_and_restricted_reads_escalate() {
        assert_eq!(
            BrowserTool::Read.class_for(DataClass::Confidential),
            ApprovalClass::A1
        );
        assert_eq!(
            BrowserTool::Screenshot.class_for(DataClass::Restricted),
            ApprovalClass::A2
        );
        assert_eq!(
            BrowserTool::Act.class_for(DataClass::Restricted),
            ApprovalClass::A2
        );
    }

    #[test]
    fn ceiling_intersection_is_ordered() {
        assert!(ApprovalClass::A0.fits(ApprovalClass::A1));
        assert!(!ApprovalClass::A2.fits(ApprovalClass::A1));
        assert!(ApprovalClass::A3.needs_human());
        assert!(ApprovalClass::A3.needs_step_up());
    }
}
