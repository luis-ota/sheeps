//! Permission classes and the fixed `search.*` / `web.*` catalog.

use serde::{Deserialize, Serialize};
use std::fmt;

use crate::error::{ToolError, ToolResult};
/// Capataz approval class, ordered from least to most restrictive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ApprovalClass {
    /// Read or reversible internal effect; no notification.
    A0,
    /// Reversible, limited mutation with notification.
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

    /// Numeric rank.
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

    /// Whether local step-up is also required.
    pub const fn needs_step_up(self) -> bool {
        matches!(self, Self::A3)
    }
}

impl fmt::Display for ApprovalClass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Workspace data classification applied to search egress.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DataClass {
    /// Public information.
    Public,
    /// Internal information with DLP screening.
    Internal,
    /// Confidential information requiring per-run egress approval.
    Confidential,
    /// Restricted information; never sent to a public search provider.
    Restricted,
}

/// Search family tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SearchTool {
    /// Semantic discovery with `auto` or `lite`.
    Query,
    /// Bounded deep search with synthesis and grounding.
    Deep,
    /// Local configuration, quota, and budget status.
    Status,
    /// Purge only the caller workspace's search cache.
    CachePurge,
}

impl SearchTool {
    /// Every search tool in catalog order.
    pub const ALL: [Self; 4] = [Self::Query, Self::Deep, Self::Status, Self::CachePurge];

    /// Canonical tool name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Query => "search.query",
            Self::Deep => "search.deep",
            Self::Status => "search.status",
            Self::CachePurge => "search.cache.purge",
        }
    }

    /// Base class before workspace data classification.
    pub const fn base_class(self) -> ApprovalClass {
        match self {
            Self::Query | Self::Deep | Self::Status => ApprovalClass::A0,
            Self::CachePurge => ApprovalClass::A2,
        }
    }

    /// Effective class for a workspace data class.
    pub fn class_for(self, data_class: DataClass) -> ApprovalClass {
        match self {
            Self::Query | Self::Deep if data_class == DataClass::Confidential => ApprovalClass::A2,
            _ => self.base_class(),
        }
    }

    /// Whether this tool reads search egress.
    pub const fn reads_query(self) -> bool {
        matches!(self, Self::Query | Self::Deep)
    }

    /// Parse a canonical name.
    pub fn parse(name: &str) -> ToolResult<Self> {
        match name {
            "search.query" => Ok(Self::Query),
            "search.deep" => Ok(Self::Deep),
            "search.status" => Ok(Self::Status),
            "search.cache.purge" => Ok(Self::CachePurge),
            _ => Err(ToolError::UnknownTool),
        }
    }
}

impl fmt::Display for SearchTool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Web family tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WebTool {
    /// Read one known public URL as sanitized markdown and links.
    Read,
    /// List same-origin links from one public site.
    FindLinks,
    /// Read an explicit bounded URL list into an artifact.
    Batch,
    /// Start a bounded crawl and return an opaque handle.
    CrawlStart,
    /// Inspect a crawl owned by this caller.
    CrawlStatus,
    /// Idempotently cancel a crawl owned by this caller.
    CrawlCancel,
}

impl WebTool {
    /// Every web tool in catalog order.
    pub const ALL: [Self; 6] = [
        Self::Read,
        Self::FindLinks,
        Self::Batch,
        Self::CrawlStart,
        Self::CrawlStatus,
        Self::CrawlCancel,
    ];

    /// Canonical tool name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Read => "web.read",
            Self::FindLinks => "web.find_links",
            Self::Batch => "web.batch",
            Self::CrawlStart => "web.crawl.start",
            Self::CrawlStatus => "web.crawl.status",
            Self::CrawlCancel => "web.crawl.cancel",
        }
    }

    /// Base class before a one-call cap raise.
    pub const fn base_class(self) -> ApprovalClass {
        match self {
            Self::Read | Self::FindLinks | Self::CrawlStatus | Self::CrawlCancel => {
                ApprovalClass::A0
            }
            Self::Batch | Self::CrawlStart => ApprovalClass::A1,
        }
    }

    /// Whether the tool starts a job that must never be replayed automatically.
    pub const fn starts_job(self) -> bool {
        matches!(self, Self::Batch | Self::CrawlStart)
    }

    /// Parse a canonical name.
    pub fn parse(name: &str) -> ToolResult<Self> {
        match name {
            "web.read" => Ok(Self::Read),
            "web.find_links" => Ok(Self::FindLinks),
            "web.batch" => Ok(Self::Batch),
            "web.crawl.start" => Ok(Self::CrawlStart),
            "web.crawl.status" => Ok(Self::CrawlStatus),
            "web.crawl.cancel" => Ok(Self::CrawlCancel),
            _ => Err(ToolError::UnknownTool),
        }
    }
}

impl fmt::Display for WebTool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Family recorded in audit and catalog output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Family {
    /// Exa-backed discovery.
    Search,
    /// Firecrawl Local public reading and crawl.
    Web,
}

/// One tool exposed to a granted sheep.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolDescriptor {
    /// Canonical name.
    pub name: String,
    /// Family.
    pub family: Family,
    /// Minimum effective class. A cap raise may escalate a call to `a3`.
    pub class: ApprovalClass,
    /// Whether the gateway may replay an identical read from its short cache.
    pub idempotent: bool,
    /// Non-sensitive description.
    pub description: &'static str,
}

impl ToolDescriptor {
    /// Build a search descriptor.
    pub fn search(tool: SearchTool, class: ApprovalClass) -> Self {
        Self {
            name: tool.as_str().to_owned(),
            family: Family::Search,
            class,
            idempotent: matches!(tool, SearchTool::Query | SearchTool::Status),
            description: match tool {
                SearchTool::Query => "Discover public pages with Exa; never fetches them.",
                SearchTool::Deep => "Run one bounded deep search with grounding.",
                SearchTool::Status => "Show this workspace's search status and budget.",
                SearchTool::CachePurge => "Purge this workspace's search cache after approval.",
            },
        }
    }

    /// Build a web descriptor.
    pub fn web(tool: WebTool) -> Self {
        Self {
            name: tool.as_str().to_owned(),
            family: Family::Web,
            class: tool.base_class(),
            idempotent: !tool.starts_job(),
            description: match tool {
                WebTool::Read => "Read one public URL as untrusted markdown.",
                WebTool::FindLinks => "List same-origin public links without page content.",
                WebTool::Batch => "Read a bounded URL list into an artifact.",
                WebTool::CrawlStart => "Start a bounded public crawl and return an opaque handle.",
                WebTool::CrawlStatus => "Inspect a crawl owned by this run.",
                WebTool::CrawlCancel => "Idempotently cancel a crawl owned by this run.",
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_classes_match_the_architecture() {
        assert_eq!(SearchTool::Query.base_class(), ApprovalClass::A0);
        assert_eq!(SearchTool::CachePurge.base_class(), ApprovalClass::A2);
        assert_eq!(WebTool::Read.base_class(), ApprovalClass::A0);
        assert_eq!(WebTool::Batch.base_class(), ApprovalClass::A1);
        assert_eq!(WebTool::CrawlStart.base_class(), ApprovalClass::A1);
        assert_eq!(
            SearchTool::Query.class_for(DataClass::Confidential),
            ApprovalClass::A2
        );
    }

    #[test]
    fn forbidden_surfaces_are_not_in_the_catalog() {
        for name in [
            "search.contents",
            "search.answer",
            "web.search",
            "web.act",
            "web.login",
            "browser.read",
        ] {
            assert!(SearchTool::parse(name).is_err());
            assert!(WebTool::parse(name).is_err());
        }
    }
}
