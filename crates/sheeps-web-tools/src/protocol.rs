//! Bot-facing JSON contracts for `search.*` and `web.*`.

use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sheeps_core::hash::ContentHash;
use sheeps_core::time::Timestamp;

use crate::artifact::ArtifactReceipt;
pub use crate::authorization::ToolCall;
use crate::authorization::{ApprovalRequest, SearchRegion};
use crate::class::DataClass;
use crate::class::{SearchTool, WebTool};
use crate::error::{ToolError, ToolResult};

/// Exa search mode exposed by `search.query`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SearchType {
    /// Balanced neural search.
    Auto,
    /// Cache-only, lower-cost search.
    Lite,
}

/// Exa deep mode exposed by `search.deep`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeepSearchType {
    /// Lighter multi-step synthesis.
    DeepLite,
    /// Full multi-step synthesis.
    Deep,
}

impl DeepSearchType {
    /// Provider type name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DeepLite => "deep-lite",
            Self::Deep => "deep",
        }
    }
}

/// Arguments for `search.query`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchQueryArgs {
    /// Natural-language query, 1–512 Unicode characters after normalization.
    pub query: String,
    /// Optional ranking objective; never a substitute for the query.
    #[serde(default)]
    pub objective: Option<String>,
    /// Search mode.
    #[serde(default = "default_search_type")]
    pub search_type: SearchType,
    /// Requested result count, 1–10.
    #[serde(default = "default_num_results")]
    pub num_results: u8,
    /// Hard domain filters.
    #[serde(default)]
    pub include_domains: Vec<String>,
    /// Excluded domains or paths.
    #[serde(default)]
    pub exclude_domains: Vec<String>,
    /// Inclusive RFC 3339 lower publication date.
    #[serde(default)]
    pub start_published_date: Option<String>,
    /// Inclusive RFC 3339 upper publication date.
    #[serde(default)]
    pub end_published_date: Option<String>,
    /// Maximum content age in hours; zero means live and is never cached.
    #[serde(default)]
    pub freshness_hours: Option<u32>,
    /// ISO 3166-1 alpha-2 country code.
    #[serde(default)]
    pub country: Option<String>,
    /// Whether to request query-focused highlights.
    #[serde(default = "default_true")]
    pub highlights: bool,
    /// Maximum highlight characters per result.
    #[serde(default = "default_highlight_chars")]
    pub max_characters_per_result: u32,
}

impl fmt::Debug for SearchQueryArgs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SearchQueryArgs")
            .field("query", &"<redacted>")
            .field("objective", &"<redacted>")
            .field("search_type", &self.search_type)
            .field("num_results", &self.num_results)
            .field("freshness_hours", &self.freshness_hours)
            .finish()
    }
}

fn default_search_type() -> SearchType {
    SearchType::Auto
}

fn default_num_results() -> u8 {
    5
}

fn default_true() -> bool {
    true
}

fn default_highlight_chars() -> u32 {
    2_000
}

/// Arguments for `search.deep`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchDeepArgs {
    /// Natural-language query.
    pub query: String,
    /// Optional ranking objective.
    #[serde(default)]
    pub objective: Option<String>,
    /// Deep mode.
    #[serde(default = "default_deep_type")]
    pub search_type: DeepSearchType,
    /// Requested result count, 1–10.
    #[serde(default = "default_num_results")]
    pub num_results: u8,
    /// Hard domain filters.
    #[serde(default)]
    pub include_domains: Vec<String>,
    /// Excluded domains or paths.
    #[serde(default)]
    pub exclude_domains: Vec<String>,
    /// Inclusive RFC 3339 lower publication date.
    #[serde(default)]
    pub start_published_date: Option<String>,
    /// Inclusive RFC 3339 upper publication date.
    #[serde(default)]
    pub end_published_date: Option<String>,
    /// Country code.
    #[serde(default)]
    pub country: Option<String>,
    /// Whether to request highlights.
    #[serde(default = "default_true")]
    pub highlights: bool,
    /// Maximum highlight characters per result.
    #[serde(default = "default_highlight_chars")]
    pub max_characters_per_result: u32,
    /// JSON Schema with at most ten top-level properties and depth two.
    pub output_schema: Value,
    /// Optional synthesis instruction, 1–2,048 characters.
    #[serde(default)]
    pub system_prompt: Option<String>,
}

impl fmt::Debug for SearchDeepArgs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SearchDeepArgs")
            .field("query", &"<redacted>")
            .field("objective", &"<redacted>")
            .field("system_prompt", &"<redacted>")
            .field("search_type", &self.search_type)
            .field("num_results", &self.num_results)
            .finish()
    }
}

fn default_deep_type() -> DeepSearchType {
    DeepSearchType::Deep
}

/// Empty arguments for tools without inputs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmptyArgs {}

/// Arguments for `web.read`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebReadArgs {
    /// Absolute public HTTP(S) URL.
    pub url: String,
}

impl fmt::Debug for WebReadArgs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebReadArgs")
            .field("url", &"<redacted>")
            .finish()
    }
}

/// Arguments for `web.find_links`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebFindLinksArgs {
    /// Absolute public HTTP(S) entry URL.
    pub url: String,
    /// Maximum links to return, 1–500.
    #[serde(default = "default_link_limit")]
    pub limit: u16,
}

impl fmt::Debug for WebFindLinksArgs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebFindLinksArgs")
            .field("url", &"<redacted>")
            .field("limit", &self.limit)
            .finish()
    }
}

fn default_link_limit() -> u16 {
    100
}

/// Arguments for `web.batch`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebBatchArgs {
    /// Explicit public URL list, 1–50.
    pub urls: Vec<String>,
}

impl fmt::Debug for WebBatchArgs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebBatchArgs")
            .field("url_count", &self.urls.len())
            .finish()
    }
}

/// Arguments for `web.crawl.start`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebCrawlStartArgs {
    /// Absolute public HTTP(S) entry URL.
    pub url: String,
    /// Page limit, 1–200.
    #[serde(default = "default_crawl_pages")]
    pub limit: u16,
    /// Depth limit, 1–4.
    #[serde(default = "default_crawl_depth")]
    pub max_depth: u8,
    /// Optional path allowlist.
    #[serde(default)]
    pub include_paths: Vec<String>,
    /// Optional path denylist.
    #[serde(default)]
    pub exclude_paths: Vec<String>,
}

impl fmt::Debug for WebCrawlStartArgs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebCrawlStartArgs")
            .field("url", &"<redacted>")
            .field("limit", &self.limit)
            .field("max_depth", &self.max_depth)
            .finish()
    }
}

fn default_crawl_pages() -> u16 {
    50
}

fn default_crawl_depth() -> u8 {
    2
}

/// Arguments for `web.crawl.status` and `web.crawl.cancel`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebCrawlHandleArgs {
    /// Opaque gateway-owned `wh_` handle.
    pub handle: String,
}

/// Parsed typed request. The gateway never dispatches a raw provider primitive.
#[derive(Debug, Clone, Serialize)]
#[allow(clippy::large_enum_variant)]
pub enum ToolRequest {
    /// `search.query`.
    SearchQuery(SearchQueryArgs),
    /// `search.deep`.
    SearchDeep(SearchDeepArgs),
    /// `search.status`.
    SearchStatus(EmptyArgs),
    /// `search.cache.purge`.
    SearchCachePurge(EmptyArgs),
    /// `web.read`.
    WebRead(WebReadArgs),
    /// `web.find_links`.
    WebFindLinks(WebFindLinksArgs),
    /// `web.batch`.
    WebBatch(WebBatchArgs),
    /// `web.crawl.start`.
    WebCrawlStart(WebCrawlStartArgs),
    /// `web.crawl.status`.
    WebCrawlStatus(WebCrawlHandleArgs),
    /// `web.crawl.cancel`.
    WebCrawlCancel(WebCrawlHandleArgs),
}

impl ToolRequest {
    /// Parse a model call, rejecting unknown tools and credential-bearing keys.
    pub fn parse(call: &ToolCall) -> ToolResult<Self> {
        reject_credential_keys(&call.arguments)?;
        match call.name.as_str() {
            "search.query" => Ok(Self::SearchQuery(parse_value(call.arguments.clone())?)),
            "search.deep" => Ok(Self::SearchDeep(parse_value(call.arguments.clone())?)),
            "search.status" => Ok(Self::SearchStatus(parse_value(call.arguments.clone())?)),
            "search.cache.purge" => {
                Ok(Self::SearchCachePurge(parse_value(call.arguments.clone())?))
            }
            "web.read" => Ok(Self::WebRead(parse_value(call.arguments.clone())?)),
            "web.find_links" => Ok(Self::WebFindLinks(parse_value(call.arguments.clone())?)),
            "web.batch" => Ok(Self::WebBatch(parse_value(call.arguments.clone())?)),
            "web.crawl.start" => Ok(Self::WebCrawlStart(parse_value(call.arguments.clone())?)),
            "web.crawl.status" => Ok(Self::WebCrawlStatus(parse_value(call.arguments.clone())?)),
            "web.crawl.cancel" => Ok(Self::WebCrawlCancel(parse_value(call.arguments.clone())?)),
            _ => Err(ToolError::UnknownTool),
        }
    }

    /// Canonical tool name.
    pub fn name(&self) -> &'static str {
        match self {
            Self::SearchQuery(_) => SearchTool::Query.as_str(),
            Self::SearchDeep(_) => SearchTool::Deep.as_str(),
            Self::SearchStatus(_) => SearchTool::Status.as_str(),
            Self::SearchCachePurge(_) => SearchTool::CachePurge.as_str(),
            Self::WebRead(_) => WebTool::Read.as_str(),
            Self::WebFindLinks(_) => WebTool::FindLinks.as_str(),
            Self::WebBatch(_) => WebTool::Batch.as_str(),
            Self::WebCrawlStart(_) => WebTool::CrawlStart.as_str(),
            Self::WebCrawlStatus(_) => WebTool::CrawlStatus.as_str(),
            Self::WebCrawlCancel(_) => WebTool::CrawlCancel.as_str(),
        }
    }
}

fn parse_value<T: for<'de> Deserialize<'de>>(value: Value) -> ToolResult<T> {
    serde_json::from_value(value).map_err(|_| ToolError::InvalidRequest("arguments"))
}

fn reject_credential_keys(value: &Value) -> ToolResult<()> {
    let Some(object) = value.as_object() else {
        return Err(ToolError::InvalidRequest("arguments"));
    };
    for key in object.keys() {
        let normalized = key
            .chars()
            .filter(|character| character.is_ascii_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect::<String>();
        if matches!(
            normalized.as_str(),
            "authorization"
                | "cookie"
                | "cookies"
                | "header"
                | "headers"
                | "token"
                | "apikey"
                | "exaapikey"
                | "firecrawltoken"
                | "grant"
                | "grantid"
                | "session"
                | "sessionid"
                | "profile"
                | "profileid"
                | "proxy"
                | "password"
                | "secret"
                | "credential"
                | "credentials"
        ) {
            return Err(ToolError::CredentialInPayload);
        }
    }
    Ok(())
}

/// Cost recorded for one call, in micro-dollars.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CostInfo {
    /// Estimate reserved before provider dispatch.
    pub estimated_usd_micros: u64,
    /// Actual settled cost; zero for cache hits and local web calls.
    pub actual_usd_micros: u64,
    /// Whether actual cost came from the provider.
    pub source: CostSource,
}

/// Source of settled cost.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CostSource {
    /// No provider call occurred.
    #[default]
    NotBilled,
    /// Provider returned `costDollars.total`.
    Provider,
    /// Provider omitted cost; estimate is used.
    Estimated,
}

/// Cache disposition returned to the model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CacheInfo {
    /// Whether a gateway cache was used.
    pub hit: bool,
    /// Age of the cached entry in seconds.
    pub age_seconds: u64,
    /// Whether the entry is stale and served only after provider failure.
    pub stale: bool,
}

/// One untrusted search result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchResult {
    /// Result title.
    pub title: Option<String>,
    /// URL exactly as returned by the provider; readers must revalidate it.
    pub url: String,
    /// Publication date, when supplied.
    pub published_date: Option<String>,
    /// Query-focused highlights.
    pub highlights: Vec<String>,
    /// Lowercase source domain, when the URL parses.
    pub source_domain: Option<String>,
}

/// Deep-search synthesis output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeepOutput {
    /// Synthesized content.
    pub content: Value,
    /// Provider grounding references.
    pub grounding: Option<Value>,
}

/// Provenance attached to every successful public-web result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Provenance {
    /// Gateway retrieval time.
    pub retrieved_at: Timestamp,
    /// Digest of the query or canonical URL set.
    pub input_digest: ContentHash,
    /// Content trust marker.
    pub trust: &'static str,
}

/// Successful `search.query` or `search.deep` output.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SearchOutcome {
    /// Provider name.
    pub provider: &'static str,
    /// Processing region.
    pub region: SearchRegion,
    /// Provider request id.
    pub request_id: Option<String>,
    /// Requested mode.
    pub search_type: String,
    /// Provider search time in milliseconds.
    pub search_time_ms: Option<f64>,
    /// Untrusted results.
    pub results: Vec<SearchResult>,
    /// Provider notices safe to show the model.
    pub notices: Vec<String>,
    /// Deep synthesis, only for `search.deep`.
    pub deep_output: Option<DeepOutput>,
    /// Cost disposition.
    pub cost: CostInfo,
    /// Cache disposition.
    pub cache: CacheInfo,
    /// Whether `auto` degraded once to `lite`.
    pub degraded: bool,
    /// Reason for degradation.
    pub degraded_reason: Option<&'static str>,
    /// Whether any highlight was truncated.
    pub truncated: bool,
    /// Provenance.
    pub provenance: Provenance,
}

/// Local `search.status` output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SearchStatusOutcome {
    /// Configured region.
    pub region: SearchRegion,
    /// Workspace data class.
    pub data_class: DataClass,
    /// Query provider calls in this run.
    pub query_calls: u32,
    /// Deep provider calls in this run.
    pub deep_calls: u32,
    /// Query spend reserved or settled in this run.
    pub query_spent_usd_micros: u64,
    /// Deep spend reserved or settled in this run.
    pub deep_spent_usd_micros: u64,
    /// Total search spend for this bot today.
    pub daily_spent_usd_micros: u64,
    /// Whether stale cache fallback is enabled.
    pub stale_fallback_enabled: bool,
}

/// `search.cache.purge` output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CachePurgeOutcome {
    /// Workspace whose cache was purged.
    pub workspace_id: String,
    /// Number of persistent entries removed.
    pub purged_entries: u64,
}

/// One public link returned by `web.*`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WebLink {
    /// Canonical public URL.
    pub url: String,
    /// Optional link text.
    pub title: Option<String>,
}

/// Successful `web.read` output.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WebReadOutcome {
    /// Canonical requested URL.
    pub url: String,
    /// Canonical origin.
    pub origin: String,
    /// Target HTTP status, including target 4xx/5xx results.
    pub status_code: Option<u16>,
    /// Sanitized inline markdown.
    pub markdown: String,
    /// Bounded links.
    pub links: Vec<WebLink>,
    /// Whether inline markdown was truncated.
    pub truncated: bool,
    /// Full-content artifact when truncation occurred.
    pub artifact: Option<ArtifactReceipt>,
    /// Provenance.
    pub provenance: Provenance,
}

/// Successful `web.find_links` output.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WebLinksOutcome {
    /// Canonical entry URL.
    pub url: String,
    /// Canonical origin.
    pub origin: String,
    /// Same-origin links only.
    pub links: Vec<WebLink>,
    /// Provenance.
    pub provenance: Provenance,
}

/// Successful `web.batch` output.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WebBatchOutcome {
    /// Opaque one-call batch handle.
    pub handle: String,
    /// Pages requested.
    pub pages_requested: usize,
    /// Pages completed.
    pub pages_done: usize,
    /// JSON artifact containing per-page markdown and metadata.
    pub artifact: ArtifactReceipt,
    /// Provenance.
    pub provenance: Provenance,
}

/// Successful `web.crawl.start` output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CrawlStartOutcome {
    /// Opaque gateway-owned handle; never the Firecrawl id.
    pub handle: String,
    /// Current status.
    pub status: String,
    /// Gateway expiry, earlier than the engine's one-hour TTL.
    pub expires_at: Timestamp,
}

/// One crawl error count.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CrawlErrorCount {
    /// Sanitized error class.
    pub kind: String,
    /// Count.
    pub count: u64,
}

/// Successful `web.crawl.status` output.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CrawlStatusOutcome {
    /// Opaque gateway-owned handle.
    pub handle: String,
    /// Current status.
    pub status: String,
    /// Pages requested.
    pub pages_requested: u16,
    /// Pages completed.
    pub pages_done: u16,
    /// Error counts by class.
    pub errors: Vec<CrawlErrorCount>,
    /// Full crawl artifact once available.
    pub artifact: Option<ArtifactReceipt>,
    /// Gateway expiry.
    pub expires_at: Timestamp,
}

/// Successful `web.crawl.cancel` output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CrawlCancelOutcome {
    /// Opaque handle.
    pub handle: String,
    /// Terminal or cancelled status.
    pub status: String,
}

/// Every gateway outcome.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "tool", content = "result", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
pub enum ToolOutcome {
    /// A human decision is required before dispatch.
    #[serde(rename = "approval")]
    NeedsApproval(ApprovalRequest),
    /// Search query or deep result.
    #[serde(rename = "search.query")]
    Search(SearchOutcome),
    /// Search status.
    #[serde(rename = "search.status")]
    SearchStatus(SearchStatusOutcome),
    /// Cache purge result.
    #[serde(rename = "search.cache.purge")]
    CachePurged(CachePurgeOutcome),
    /// Public page read.
    #[serde(rename = "web.read")]
    WebRead(WebReadOutcome),
    /// Same-origin links.
    #[serde(rename = "web.find_links")]
    WebLinks(WebLinksOutcome),
    /// Batch artifact.
    #[serde(rename = "web.batch")]
    WebBatch(WebBatchOutcome),
    /// Crawl started.
    #[serde(rename = "web.crawl.start")]
    CrawlStarted(CrawlStartOutcome),
    /// Crawl status.
    #[serde(rename = "web.crawl.status")]
    CrawlStatus(CrawlStatusOutcome),
    /// Crawl cancelled.
    #[serde(rename = "web.crawl.cancel")]
    CrawlCancelled(CrawlCancelOutcome),
}

impl ToolOutcome {
    /// Whether this outcome is an approval gate.
    pub const fn needs_approval(&self) -> bool {
        matches!(self, Self::NeedsApproval(_))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn query_debug_redacts_egress_text() {
        let args = SearchQueryArgs {
            query: "secret query".into(),
            objective: Some("secret objective".into()),
            search_type: SearchType::Auto,
            num_results: 5,
            include_domains: vec![],
            exclude_domains: vec![],
            start_published_date: None,
            end_published_date: None,
            freshness_hours: None,
            country: None,
            highlights: true,
            max_characters_per_result: 2_000,
        };
        let rendered = format!("{args:?}");
        assert!(!rendered.contains("secret query"));
        assert!(!rendered.contains("secret objective"));
    }

    #[test]
    fn credential_keys_are_rejected_before_deserialization() {
        let call = ToolCall {
            name: "web.read".into(),
            arguments: json!({"url": "https://example.com", "Cookie": "secret"}),
        };
        assert_eq!(
            ToolRequest::parse(&call).unwrap_err().code(),
            "E_CREDENTIAL_IN_PAYLOAD"
        );
    }

    #[test]
    fn unknown_fields_are_rejected() {
        let call = ToolCall {
            name: "web.read".into(),
            arguments: json!({"url": "https://example.com", "actions": []}),
        };
        assert_eq!(
            ToolRequest::parse(&call).unwrap_err().code(),
            "E_INVALID_REQUEST"
        );
    }
}
