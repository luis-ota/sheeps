//! Firecrawl Local v2 HTTP adapter. Cloud fallback is rejected fail-closed.

use std::net::{IpAddr, Ipv6Addr};
use std::sync::Arc;
use std::time::Duration;

use secrecy::{ExposeSecret, SecretString};
use serde::Deserialize;
use serde_json::{Value, json};
use url::Url;

use crate::error::{ToolError, ToolResult};
use crate::http::{HttpMethod, HttpRequest, HttpTransport, ReqwestTransport};
use crate::protocol::WebLink;

/// One parsed local scrape result.
#[derive(Debug, Clone)]
pub struct ScrapeResponse {
    /// Sanitized markdown from the local engine.
    pub markdown: String,
    /// Links from the local engine.
    pub links: Vec<WebLink>,
    /// Target status code; target 4xx/5xx are results, not tool failures.
    pub status_code: Option<u16>,
    /// Final URL reported by the engine, when present.
    pub source_url: Option<String>,
}

/// Map response.
#[derive(Debug, Clone)]
pub struct MapResponse {
    /// Links discovered from the entry page and sitemap.
    pub links: Vec<WebLink>,
}

/// Crawl/batch start response. The raw id stays at the adapter boundary.
#[derive(Clone)]
pub struct JobStart {
    /// Raw Firecrawl job id; never returned to a sheep.
    pub id: String,
    /// Initial status.
    pub status: String,
}

impl std::fmt::Debug for JobStart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JobStart")
            .field("id", &"<redacted>")
            .field("status", &self.status)
            .finish()
    }
}

/// Crawl/batch status response.
#[derive(Debug, Clone)]
pub struct JobStatus {
    /// Engine status.
    pub status: String,
    /// Completed page count.
    pub completed: u16,
    /// Total page count.
    pub total: u16,
    /// Completed page payloads.
    pub pages: Vec<ScrapeResponse>,
}

/// Only responses explicitly labelled with this source are local. Any other
/// `source` value is treated as a cloud fallback.
const DEFAULT_LOCAL_SOURCE: &str = "local";

/// Firecrawl Local client with a private local token.
pub struct FirecrawlClient {
    endpoint: String,
    token: SecretString,
    transport: Arc<dyn HttpTransport>,
    timeout: Duration,
    local_source: String,
}

impl FirecrawlClient {
    /// Build a production client for a loopback Firecrawl Local endpoint. The
    /// endpoint is validated as loopback before any request. This client reaches
    /// only that engine; public-web egress is performed by the engine inside the
    /// cell, which must be confined by netns and proxy configuration.
    pub fn new(endpoint: impl Into<String>, token: SecretString) -> ToolResult<Self> {
        Self::with_transport(
            endpoint,
            token,
            Arc::new(ReqwestTransport::loopback_engine()?),
            Duration::from_secs(30),
        )
    }

    /// Production constructor. The operator's `FIRECRAWL_CLOUD` value must be
    /// exactly `off`; any other value, or none, refuses construction.
    pub fn from_cloud_setting(
        endpoint: impl Into<String>,
        token: SecretString,
        cloud_setting: Option<&str>,
    ) -> ToolResult<Self> {
        crate::secrets::require_firecrawl_cloud_off(cloud_setting)?;
        Self::new(endpoint, token)
    }

    /// Build a client with an injected transport and deadline.
    pub fn with_transport(
        endpoint: impl Into<String>,
        token: SecretString,
        transport: Arc<dyn HttpTransport>,
        timeout: Duration,
    ) -> ToolResult<Self> {
        let endpoint = endpoint.into().trim_end_matches('/').to_owned();
        let parsed =
            Url::parse(&endpoint).map_err(|_| ToolError::InvalidRequest("web_endpoint"))?;
        if !matches!(parsed.scheme(), "http" | "https")
            || !parsed.username().is_empty()
            || parsed.password().is_some()
            || parsed.query().is_some()
            || parsed.fragment().is_some()
            || !parsed.path().is_empty() && parsed.path() != "/"
            || !loopback_host(
                parsed
                    .host_str()
                    .ok_or(ToolError::InvalidRequest("web_endpoint"))?,
            )
        {
            return Err(ToolError::InvalidRequest("web_endpoint"));
        }
        Ok(Self {
            endpoint,
            token,
            transport,
            timeout,
            local_source: DEFAULT_LOCAL_SOURCE.to_owned(),
        })
    }

    /// Configure the exact `source` label this cell's local engine reports.
    /// Every other source value is refused as a cloud fallback.
    pub fn with_local_source(mut self, label: impl Into<String>) -> ToolResult<Self> {
        let label = label.into();
        if label.is_empty()
            || label.len() > 64
            || label.chars().any(char::is_control)
            || label.trim() != label
        {
            return Err(ToolError::InvalidRequest("local_source"));
        }
        self.local_source = label;
        Ok(self)
    }

    /// Scrape one public URL as fixed local formats.
    pub async fn scrape(&self, url: &str) -> ToolResult<ScrapeResponse> {
        let response = self
            .send(
                HttpMethod::Post,
                "/v2/scrape",
                Some(json!({
                    "url": url,
                    "formats": ["markdown", "links"],
                    "onlyMainContent": true,
                    "timeout": self.timeout.as_secs() * 1_000
                })),
            )
            .await?;
        let raw: RawScrape = parse_response(response)?;
        let data = raw.data.unwrap_or(RawScrapeData {
            markdown: raw.markdown.unwrap_or_default(),
            links: raw.links.unwrap_or_default(),
            metadata: raw.metadata.unwrap_or_default(),
        });
        Ok(ScrapeResponse {
            markdown: data.markdown,
            links: data.links.into_iter().map(Into::into).collect(),
            status_code: data.metadata.status_code,
            source_url: data.metadata.source_url,
        })
    }

    /// Map one public site.
    pub async fn map(&self, url: &str, limit: u16) -> ToolResult<MapResponse> {
        let response = self
            .send(
                HttpMethod::Post,
                "/v2/map",
                Some(json!({"url": url, "limit": limit})),
            )
            .await?;
        let raw: RawMap = parse_response(response)?;
        let links = raw
            .data
            .map(|data| data.links)
            .or(raw.links)
            .unwrap_or_default();
        Ok(MapResponse {
            links: links.into_iter().map(Into::into).collect(),
        })
    }

    /// Start an explicit batch scrape.
    pub async fn batch_start(&self, urls: &[String]) -> ToolResult<JobStart> {
        let response = self
            .send(
                HttpMethod::Post,
                "/v2/batch/scrape",
                Some(json!({
                    "urls": urls,
                    "formats": ["markdown", "links"],
                    "onlyMainContent": true
                })),
            )
            .await?;
        let raw: RawJobStart = parse_response(response)?;
        Ok(JobStart {
            id: raw
                .data
                .unwrap_or(RawJobId {
                    id: raw.id.unwrap_or_default(),
                })
                .id,
            status: raw.status.unwrap_or_else(|| "queued".into()),
        })
    }

    /// Read batch status.
    pub async fn batch_status(&self, id: &str) -> ToolResult<JobStatus> {
        self.job_status(HttpMethod::Get, &format!("/v2/batch/scrape/{id}"), None)
            .await
    }

    /// Start a bounded crawl.
    pub async fn crawl_start(
        &self,
        url: &str,
        limit: u16,
        max_depth: u8,
        include_paths: &[String],
        exclude_paths: &[String],
    ) -> ToolResult<JobStart> {
        let mut body = serde_json::Map::new();
        body.insert("url".into(), json!(url));
        body.insert("limit".into(), json!(limit));
        body.insert("maxDepth".into(), json!(max_depth));
        body.insert("formats".into(), json!(["markdown", "links"]));
        body.insert("onlyMainContent".into(), json!(true));
        if !include_paths.is_empty() {
            body.insert("includePaths".into(), json!(include_paths));
        }
        if !exclude_paths.is_empty() {
            body.insert("excludePaths".into(), json!(exclude_paths));
        }
        let response = self
            .send(HttpMethod::Post, "/v2/crawl", Some(Value::Object(body)))
            .await?;
        let raw: RawJobStart = parse_response(response)?;
        Ok(JobStart {
            id: raw
                .data
                .unwrap_or(RawJobId {
                    id: raw.id.unwrap_or_default(),
                })
                .id,
            status: raw.status.unwrap_or_else(|| "queued".into()),
        })
    }

    /// Read crawl status.
    pub async fn crawl_status(&self, id: &str) -> ToolResult<JobStatus> {
        self.job_status(HttpMethod::Get, &format!("/v2/crawl/{id}"), None)
            .await
    }

    /// Idempotently cancel a crawl.
    pub async fn crawl_cancel(&self, id: &str) -> ToolResult<()> {
        let response = self
            .send(HttpMethod::Delete, &format!("/v2/crawl/{id}"), None)
            .await?;
        let _: RawCancel = parse_response(response)?;
        Ok(())
    }

    /// Check local health without calling any cloud route.
    pub async fn health(&self) -> ToolResult<()> {
        let response = self.send(HttpMethod::Get, "/health", None).await?;
        if response.status == 200 {
            Ok(())
        } else {
            Err(ToolError::WebUnavailable)
        }
    }

    async fn job_status(
        &self,
        method: HttpMethod,
        path: &str,
        body: Option<Value>,
    ) -> ToolResult<JobStatus> {
        let response = self.send(method, path, body).await?;
        let raw: RawJobStatus = parse_response(response)?;
        let (data_status, data_completed, data_total, pages) = match raw.data {
            Some(RawJobDataValue::Object(data)) => (
                data.status,
                data.completed,
                data.total,
                data.pages.unwrap_or_default(),
            ),
            Some(RawJobDataValue::Pages(pages)) => (None, None, None, pages),
            None => (None, None, None, Vec::new()),
        };
        let status = raw
            .status
            .or(data_status)
            .unwrap_or_else(|| "unknown".into());
        let completed = data_completed.or(raw.completed).unwrap_or(0);
        let total = data_total.or(raw.total).unwrap_or(completed);
        let pages = pages.into_iter().map(parse_scrape_data).collect();
        Ok(JobStatus {
            status,
            completed,
            total,
            pages,
        })
    }

    async fn send(
        &self,
        method: HttpMethod,
        path: &str,
        body: Option<Value>,
    ) -> ToolResult<crate::http::HttpResponse> {
        let url = format!("{}{path}", self.endpoint);
        let request = match method {
            HttpMethod::Get => HttpRequest::get(url),
            HttpMethod::Post => {
                let body = body.ok_or(ToolError::Internal("missing_body"))?;
                HttpRequest::post_json(url, &body)?
            }
            HttpMethod::Delete => HttpRequest::delete(url),
        }
        .header(
            "Authorization",
            format!("Bearer {}", self.token.expose_secret()),
        )
        .timeout(self.timeout);
        let response = self
            .transport
            .send(request)
            .await
            .map_err(|error| match error {
                ToolError::HttpTimeout => ToolError::WebUnavailable,
                other => other,
            })?;
        ensure_local(&response, &self.local_source)?;
        if response.status == 401 || response.status == 403 {
            return Err(ToolError::WebUnavailable);
        }
        if response.status == 404 {
            return Err(ToolError::WebUnknown);
        }
        if !(200..300).contains(&response.status) {
            return Err(ToolError::WebUnavailable);
        }
        Ok(response)
    }
}

fn parse_response<T: serde::de::DeserializeOwned>(
    response: crate::http::HttpResponse,
) -> ToolResult<T> {
    if response.body.is_empty() {
        return Err(ToolError::Http);
    }
    response.json()
}

fn ensure_local(response: &crate::http::HttpResponse, local_source: &str) -> ToolResult<()> {
    // A header is authoritative even for an empty body: the engine may signal
    // its cloud fallback without returning a document.
    if response
        .header("x-firecrawl-cloud")
        .is_some_and(|value| !is_off_header(value))
    {
        return Err(ToolError::CloudFallback);
    }
    if response
        .header("x-firecrawl-source")
        .is_some_and(|value| !value.trim().eq_ignore_ascii_case(local_source))
    {
        return Err(ToolError::CloudFallback);
    }
    if response.body.is_empty() {
        return Ok(());
    }
    let value: Value = serde_json::from_slice(&response.body).map_err(|_| ToolError::Http)?;
    if contains_cloud_source(&value, local_source) {
        return Err(ToolError::CloudFallback);
    }
    Ok(())
}

fn is_off_header(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "" | "off" | "false" | "0" | "no" | "local"
    )
}

fn contains_cloud_source(value: &Value, local_source: &str) -> bool {
    match value {
        Value::Object(object) => object.iter().any(|(key, value)| {
            let flagged = match key.as_str() {
                // Fail closed on every unknown label, not just known cloud names.
                "source" => value
                    .as_str()
                    .is_some_and(|label| !label.eq_ignore_ascii_case(local_source)),
                "cloud" | "isCloud" | "cloudFallback" | "cloud_used" => {
                    value.as_bool() == Some(true)
                }
                _ => false,
            };
            flagged || contains_cloud_source(value, local_source)
        }),
        Value::Array(values) => values
            .iter()
            .any(|value| contains_cloud_source(value, local_source)),
        _ => false,
    }
}

fn loopback_host(host: &str) -> bool {
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(address)) => address.is_loopback(),
        Ok(IpAddr::V6(address)) => {
            address.is_loopback()
                || address == Ipv6Addr::LOCALHOST
                || address
                    .to_ipv4()
                    .is_some_and(|address| address.is_loopback())
        }
        Err(_) => false,
    }
}

#[derive(Debug, Deserialize)]
struct RawScrape {
    #[serde(default)]
    data: Option<RawScrapeData>,
    #[serde(default)]
    markdown: Option<String>,
    #[serde(default)]
    links: Option<Vec<RawLink>>,
    #[serde(default)]
    metadata: Option<RawMetadata>,
}

#[derive(Debug, Deserialize)]
struct RawScrapeData {
    #[serde(default)]
    markdown: String,
    #[serde(default)]
    links: Vec<RawLink>,
    #[serde(default)]
    metadata: RawMetadata,
}

#[derive(Debug, Default, Deserialize)]
struct RawMetadata {
    #[serde(default, alias = "statusCode")]
    status_code: Option<u16>,
    #[serde(default, alias = "sourceURL")]
    source_url: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum RawLink {
    Text(String),
    Object {
        url: String,
        #[serde(default)]
        title: Option<String>,
    },
}

impl From<RawLink> for WebLink {
    fn from(value: RawLink) -> Self {
        match value {
            RawLink::Text(url) => Self { url, title: None },
            RawLink::Object { url, title } => Self { url, title },
        }
    }
}

fn parse_scrape_data(data: RawScrapeData) -> ScrapeResponse {
    ScrapeResponse {
        markdown: data.markdown,
        links: data.links.into_iter().map(Into::into).collect(),
        status_code: data.metadata.status_code,
        source_url: data.metadata.source_url,
    }
}

#[derive(Debug, Deserialize)]
struct RawMap {
    #[serde(default)]
    data: Option<RawMapData>,
    #[serde(default)]
    links: Option<Vec<RawLink>>,
}

#[derive(Debug, Deserialize)]
struct RawMapData {
    #[serde(default)]
    links: Vec<RawLink>,
}

#[derive(Debug, Deserialize)]
struct RawJobStart {
    #[serde(default)]
    data: Option<RawJobId>,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    status: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawJobId {
    #[serde(default)]
    id: String,
}

#[derive(Debug, Deserialize)]
struct RawJobStatus {
    #[serde(default)]
    data: Option<RawJobDataValue>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    completed: Option<u16>,
    #[serde(default)]
    total: Option<u16>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum RawJobDataValue {
    Object(RawJobData),
    Pages(Vec<RawScrapeData>),
}

#[derive(Debug, Default, Deserialize)]
struct RawJobData {
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    completed: Option<u16>,
    #[serde(default)]
    total: Option<u16>,
    #[serde(default)]
    pages: Option<Vec<RawScrapeData>>,
}

#[derive(Debug, Deserialize)]
struct RawCancel {
    #[serde(default, alias = "success")]
    _success: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloud_source_is_detected_recursively() {
        let response = crate::http::HttpResponse {
            status: 200,
            headers: Default::default(),
            body: br#"{"data":{"metadata":{"source":"firecrawl-cloud"}}}"#.to_vec(),
        };
        assert_eq!(
            ensure_local(&response, "local").unwrap_err().code(),
            "E_CLOUD_FALLBACK"
        );
    }

    #[test]
    fn cloud_markers_in_any_shape_fail_closed() {
        for body in [
            r#"{"source":"cloud"}"#,
            r#"{"data":{"metadata":{"source":"firecrawl-cloud-v2"}}}"#,
            r#"{"data":{"cloud":true}}"#,
            r#"{"pages":[{"isCloud":true}]}"#,
            r#"{"data":{"cloudFallback":true}}"#,
        ] {
            let response = crate::http::HttpResponse {
                status: 200,
                headers: Default::default(),
                body: body.as_bytes().to_vec(),
            };
            assert_eq!(
                ensure_local(&response, "local").unwrap_err().code(),
                "E_CLOUD_FALLBACK",
                "{body}"
            );
        }
        let local = crate::http::HttpResponse {
            status: 200,
            headers: Default::default(),
            body: br#"{"data":{"cloud":false,"source":"local"}}"#.to_vec(),
        };
        assert!(ensure_local(&local, "local").is_ok());
    }

    #[test]
    fn cloud_headers_fail_closed_even_without_a_body() {
        for (name, value) in [
            ("x-firecrawl-cloud", "true"),
            ("x-firecrawl-cloud", "1"),
            ("x-firecrawl-cloud", "cloud"),
            ("x-firecrawl-source", "firecrawl-cloud"),
            ("x-firecrawl-source", "scrape"),
        ] {
            let mut headers = std::collections::BTreeMap::new();
            headers.insert(name.to_owned(), value.to_owned());
            let response = crate::http::HttpResponse {
                status: 200,
                headers,
                body: Vec::new(),
            };
            assert_eq!(
                ensure_local(&response, "local").unwrap_err().code(),
                "E_CLOUD_FALLBACK",
                "{name}={value}"
            );
        }
        let mut headers = std::collections::BTreeMap::new();
        headers.insert("x-firecrawl-cloud".into(), "off".into());
        headers.insert("x-firecrawl-source".into(), "LOCAL".into());
        let local = crate::http::HttpResponse {
            status: 200,
            headers,
            body: Vec::new(),
        };
        assert!(ensure_local(&local, "local").is_ok());
    }

    #[test]
    fn any_source_other_than_the_configured_local_label_is_cloud() {
        for body in [
            r#"{"source":"scrape"}"#,
            r#"{"data":{"metadata":{"source":"firecrawl-cloud"}}}"#,
            r#"{"pages":[{"source":"remote"}]}"#,
        ] {
            let response = crate::http::HttpResponse {
                status: 200,
                headers: Default::default(),
                body: body.as_bytes().to_vec(),
            };
            assert_eq!(
                ensure_local(&response, "local").unwrap_err().code(),
                "E_CLOUD_FALLBACK",
                "{body}"
            );
        }
        let configured = crate::http::HttpResponse {
            status: 200,
            headers: Default::default(),
            body: br#"{"source":"cell-7"}"#.to_vec(),
        };
        assert!(ensure_local(&configured, "cell-7").is_ok());
    }

    #[test]
    fn construction_requires_cloud_off() {
        let token = || SecretString::from("token");
        for setting in [None, Some("on")] {
            assert_eq!(
                FirecrawlClient::from_cloud_setting("http://127.0.0.1:3002", token(), setting)
                    .err()
                    .map(|error| error.code()),
                Some("E_CLOUD_FALLBACK")
            );
        }
        assert!(
            FirecrawlClient::from_cloud_setting("http://127.0.0.1:3002", token(), Some("off"))
                .is_ok()
        );
    }

    #[test]
    fn endpoint_must_be_loopback() {
        assert!(
            FirecrawlClient::with_transport(
                "https://example.com",
                SecretString::from("token"),
                Arc::new(ReqwestTransport::loopback_engine().unwrap()),
                Duration::from_secs(1),
            )
            .is_err()
        );
    }
}
