//! Exa HTTP adapter. It speaks JSON directly and never exposes an MCP or key.

use std::sync::Arc;
use std::time::Duration;

use secrecy::{ExposeSecret, SecretString};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::authorization::SearchRegion;
use crate::error::{ToolError, ToolResult};
use crate::http::{HttpRequest, HttpTransport, ReqwestTransport};
use crate::ports::EgressProof;

/// Retry policy for logical search calls.
#[derive(Debug, Clone, Copy)]
pub struct RetryPolicy {
    /// Total attempts for retryable HTTP statuses.
    pub status_attempts: u8,
    /// Total attempts for transport failures and timeouts.
    pub transport_attempts: u8,
    /// Base backoff in milliseconds.
    pub base_backoff_ms: u64,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            status_attempts: 3,
            transport_attempts: 2,
            base_backoff_ms: 100,
        }
    }
}

/// Validated provider request built by the gateway.
#[derive(Clone)]
pub struct ExaRequest {
    /// Normalized query.
    pub query: String,
    /// Normalized objective.
    pub objective: Option<String>,
    /// `auto`, `lite`, `deep`, or `deep-lite`.
    pub search_type: String,
    /// Result cap.
    pub num_results: u8,
    /// Include filters.
    pub include_domains: Vec<String>,
    /// Exclude filters.
    pub exclude_domains: Vec<String>,
    /// Publication date filters.
    pub start_published_date: Option<String>,
    /// Publication date filters.
    pub end_published_date: Option<String>,
    /// Provider content max age.
    pub freshness_hours: Option<u32>,
    /// Country code.
    pub country: Option<String>,
    /// Whether highlights were requested.
    pub highlights: bool,
    /// Highlight character cap.
    pub max_characters_per_result: u32,
    /// Opaque workspace/run hash injected by the gateway.
    pub user_identifier: String,
    /// Deep-only output schema.
    pub output_schema: Option<Value>,
    /// Deep-only synthesis instruction.
    pub system_prompt: Option<String>,
}

impl ExaRequest {
    fn body(&self) -> ToolResult<Value> {
        let mut contents = serde_json::Map::new();
        if self.highlights {
            contents.insert(
                "highlights".into(),
                json!({"maxCharacters": self.max_characters_per_result}),
            );
        }
        if let Some(hours) = self.freshness_hours {
            contents.insert("maxAgeHours".into(), json!(hours));
        }
        let mut body = serde_json::Map::new();
        body.insert("query".into(), json!(self.query));
        body.insert("type".into(), json!(self.search_type));
        body.insert("numResults".into(), json!(self.num_results));
        body.insert("userIdentifier".into(), json!(self.user_identifier));
        if !contents.is_empty() {
            body.insert("contents".into(), Value::Object(contents));
        }
        if let Some(objective) = &self.objective {
            body.insert("objective".into(), json!(objective));
        }
        if !self.include_domains.is_empty() {
            body.insert("includeDomains".into(), json!(self.include_domains));
        }
        if !self.exclude_domains.is_empty() {
            body.insert("excludeDomains".into(), json!(self.exclude_domains));
        }
        if let Some(date) = &self.start_published_date {
            body.insert("startPublishedDate".into(), json!(date));
        }
        if let Some(date) = &self.end_published_date {
            body.insert("endPublishedDate".into(), json!(date));
        }
        if let Some(country) = &self.country {
            body.insert("userLocation".into(), json!({"country": country}));
        }
        if let Some(schema) = &self.output_schema {
            body.insert("outputSchema".into(), schema.clone());
        }
        if let Some(prompt) = &self.system_prompt {
            body.insert("systemPrompt".into(), json!(prompt));
        }
        Ok(Value::Object(body))
    }
}

impl std::fmt::Debug for ExaRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExaRequest")
            .field("query", &"<redacted>")
            .field("objective", &"<redacted>")
            .field("system_prompt", &"<redacted>")
            .field("search_type", &self.search_type)
            .field("num_results", &self.num_results)
            .finish()
    }
}

#[derive(Debug, Clone)]
pub struct ExaResponse {
    /// Provider request id.
    pub request_id: Option<String>,
    /// Requested mode.
    pub search_type: String,
    /// Provider search time.
    pub search_time_ms: Option<f64>,
    /// Results.
    pub results: Vec<ExaResult>,
    /// Notices intended for the model.
    pub notices: Vec<String>,
    /// Deep synthesis output, when present.
    pub output: Option<Value>,
    /// Actual total cost in micro-dollars, when supplied.
    pub actual_cost_micros: Option<u64>,
}

/// One provider result before gateway truncation and provenance wrapping.
#[derive(Debug, Clone)]
pub struct ExaResult {
    /// Title.
    pub title: Option<String>,
    /// URL exactly as returned.
    pub url: String,
    /// Publication date.
    pub published_date: Option<String>,
    /// Highlights.
    pub highlights: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct RawResponse {
    #[serde(default, alias = "requestId")]
    requestid: Option<String>,
    #[serde(default)]
    request_id: Option<String>,
    #[serde(default, alias = "searchTime")]
    searchtime: Option<f64>,
    #[serde(default)]
    search_time: Option<f64>,
    #[serde(default)]
    results: Vec<RawResult>,
    #[serde(default)]
    notices: Vec<Value>,
    #[serde(default)]
    warnings: Vec<Value>,
    #[serde(default)]
    output: Option<Value>,
    #[serde(default, alias = "costDollars")]
    costdollars: Option<RawCost>,
}

#[derive(Debug, Deserialize)]
struct RawResult {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    url: String,
    #[serde(default, alias = "publishedDate")]
    publisheddate: Option<String>,
    #[serde(default)]
    published_date: Option<String>,
    #[serde(default)]
    highlights: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct RawCost {
    #[serde(default)]
    total: Option<f64>,
}

#[derive(Debug, Deserialize)]
struct RawError {
    #[serde(default)]
    tag: Option<String>,
}

/// Exa client with a private key and injectable HTTP transport.
pub struct ExaClient {
    region: SearchRegion,
    endpoint: String,
    key: SecretString,
    transport: Arc<dyn HttpTransport>,
    retry: RetryPolicy,
}

/// A failed logical search and whether a provider charge may have happened.
///
/// `may_have_charged` is false only when every attempt ended in a refusal the
/// provider documents as uncharged (400, 401, 402, 403, 429). The caller must
/// keep its reservation whenever it is true.
#[derive(Debug, Clone, PartialEq)]
pub struct ExaFailure {
    /// Error reported to the caller.
    pub error: ToolError,
    /// Whether any attempt may have been charged.
    pub may_have_charged: bool,
}

fn failure(error: ToolError, may_have_charged: bool) -> ExaFailure {
    ExaFailure {
        error,
        may_have_charged,
    }
}

impl ExaFailure {
    /// Failure before any request was sent.
    fn definitive(error: ToolError) -> Self {
        failure(error, false)
    }
}

impl ExaClient {
    /// Region this client is configured for. The gateway refuses a principal
    /// asking for any other region before cache lookup or HTTP dispatch.
    pub const fn region(&self) -> SearchRegion {
        self.region
    }

    /// Build a production client for the fixed regional endpoint. Every request
    /// goes through the proof's egress proxy, which must list the regional
    /// origin; there is no direct transport.
    pub fn via_egress_proxy(
        region: SearchRegion,
        key: SecretString,
        proof: &EgressProof,
    ) -> ToolResult<Self> {
        Self::with_transport(
            region,
            key,
            Arc::new(ReqwestTransport::via_egress_proxy(proof)?),
            RetryPolicy::default(),
        )
    }

    /// Build a client with an injected transport, for tests and cell composition.
    pub fn with_transport(
        region: SearchRegion,
        key: SecretString,
        transport: Arc<dyn HttpTransport>,
        retry: RetryPolicy,
    ) -> ToolResult<Self> {
        Ok(Self {
            region,
            endpoint: region.endpoint().to_owned(),
            key,
            transport,
            retry,
        })
    }

    /// Operator/test constructor for a local fake HTTP endpoint.
    ///
    /// The endpoint is never model-controlled. Cell egress policy remains the
    /// boundary that restricts production credentials to Exa's fixed hosts.
    pub fn with_endpoint(
        region: SearchRegion,
        endpoint: impl Into<String>,
        key: SecretString,
        transport: Arc<dyn HttpTransport>,
        retry: RetryPolicy,
    ) -> ToolResult<Self> {
        let endpoint = endpoint.into().trim_end_matches('/').to_owned();
        let parsed =
            url::Url::parse(&endpoint).map_err(|_| ToolError::InvalidRequest("endpoint"))?;
        // This constructor exists for an operator-configured local cell. A
        // remote authority, implicit port, or path would let a caller steer
        // provider credentials outside the pinned regional endpoint.
        let loopback = parsed
            .host_str()
            .and_then(|host| host.parse::<std::net::IpAddr>().ok())
            .is_some_and(|address| address.is_loopback());
        if parsed.scheme() != "http"
            || !loopback
            || parsed.port().is_none()
            || !parsed.username().is_empty()
            || parsed.password().is_some()
            || parsed.query().is_some()
            || parsed.fragment().is_some()
            || !matches!(parsed.path(), "" | "/")
        {
            return Err(ToolError::InvalidRequest("endpoint"));
        }
        Ok(Self {
            region,
            endpoint,
            key,
            transport,
            retry,
        })
    }

    /// Execute one logical search with bounded retries.
    ///
    /// A failure reports whether any attempt may have been charged. Retries
    /// never clear that flag: a 5xx, a timeout or any unexpected status keeps
    /// the caller's reservation even when a later attempt is a refusal.
    pub async fn search(
        &self,
        request: ExaRequest,
        timeout: Duration,
    ) -> Result<ExaResponse, ExaFailure> {
        let body = request.body().map_err(ExaFailure::definitive)?;
        let url = format!("{}/search", self.endpoint);
        let mut status_attempts = 0;
        let mut transport_attempts = 0;
        let mut ambiguous = false;
        loop {
            let http = HttpRequest::post_json(&url, &body)
                .map_err(ExaFailure::definitive)?
                .header("x-api-key", self.key.expose_secret())
                .timeout(timeout);
            match self.transport.send(http).await {
                Ok(response) => {
                    // A received response may carry a charge, whatever its status.
                    verify_region(&response, self.region).map_err(|error| failure(error, true))?;
                    let status = response.status;
                    match status {
                        200 => {
                            return parse_success(response, request.search_type.clone())
                                .map_err(|error| failure(error, true));
                        }
                        400 => return Err(failure(ToolError::SearchBadRequest, ambiguous)),
                        401 => return Err(failure(ToolError::SearchAuth, ambiguous)),
                        402 => return Err(failure(ToolError::Budget("provider"), ambiguous)),
                        403 => {
                            let tag = response
                                .json::<RawError>()
                                .ok()
                                .and_then(|error| error.tag)
                                .unwrap_or_default()
                                .to_ascii_lowercase();
                            let error = if tag.contains("region") {
                                ToolError::SearchRegion
                            } else {
                                ToolError::SearchDenied
                            };
                            return Err(failure(error, ambiguous));
                        }
                        429 => {
                            status_attempts += 1;
                            if status_attempts >= self.retry.status_attempts {
                                return Err(failure(ToolError::RateLimit("exa"), ambiguous));
                            }
                            let retry_after = response
                                .header("retry-after")
                                .and_then(|raw| raw.parse::<u64>().ok())
                                .unwrap_or(0);
                            sleep_backoff(self.retry, status_attempts, retry_after).await;
                        }
                        500..=599 => {
                            ambiguous = true;
                            status_attempts += 1;
                            if status_attempts >= self.retry.status_attempts {
                                return Err(failure(ToolError::SearchUnavailable, true));
                            }
                            sleep_backoff(self.retry, status_attempts, 0).await;
                        }
                        // A status Exa does not list for /search: the outcome is
                        // unknown, so the reservation stays. Not a degradation
                        // trigger, and a stale entry is never served for it.
                        _ => return Err(failure(ToolError::SearchUndocumentedStatus, true)),
                    }
                }
                Err(error) => {
                    // The request may have reached the provider before it failed.
                    ambiguous = true;
                    transport_attempts += 1;
                    if transport_attempts >= self.retry.transport_attempts
                        || !matches!(
                            error,
                            ToolError::Http | ToolError::HttpTimeout | ToolError::SearchTimeout
                        )
                    {
                        let error = match error {
                            ToolError::HttpTimeout => ToolError::SearchTimeout,
                            other => other,
                        };
                        return Err(failure(error, true));
                    }
                    sleep_backoff(self.retry, transport_attempts, 0).await;
                }
            }
        }
    }
}

fn verify_region(response: &crate::http::HttpResponse, expected: SearchRegion) -> ToolResult<()> {
    match response.header("x-exa-processing-region") {
        Some(region) if region.eq_ignore_ascii_case(expected.as_str()) => Ok(()),
        // Error responses carry no data; a data-bearing response without an
        // explicit region cannot be trusted to be in the configured region.
        None if response.status != 200 => Ok(()),
        _ => Err(ToolError::ClientRegionDenied),
    }
}

fn parse_success(
    response: crate::http::HttpResponse,
    search_type: String,
) -> ToolResult<ExaResponse> {
    if response.body.is_empty() {
        return Err(ToolError::Http);
    }
    let raw: RawResponse = response.json()?;
    for warning in &raw.warnings {
        let code = warning
            .get("code")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        tracing::warn!(exa_warning = code, "Exa returned a response warning");
    }
    let actual_cost_micros = raw
        .costdollars
        .as_ref()
        .and_then(|cost| cost.total)
        .filter(|value| value.is_finite() && *value >= 0.0)
        .map(|value| (value * 1_000_000.0).round() as u64);
    Ok(ExaResponse {
        request_id: raw.requestid.or(raw.request_id),
        search_time_ms: raw.searchtime.or(raw.search_time),
        search_type,
        results: raw
            .results
            .into_iter()
            .map(|result| ExaResult {
                title: result.title,
                url: result.url,
                published_date: result.publisheddate.or(result.published_date),
                highlights: result.highlights,
            })
            .collect(),
        notices: raw
            .notices
            .into_iter()
            .map(|notice| {
                if let Some(text) = notice.as_str() {
                    text.to_owned()
                } else {
                    serde_json::to_string(&notice).unwrap_or_default()
                }
            })
            .collect(),
        output: raw.output,
        actual_cost_micros,
    })
}

async fn sleep_backoff(policy: RetryPolicy, attempt: u8, retry_after_secs: u64) {
    let exponential = policy
        .base_backoff_ms
        .saturating_mul(1_u64 << attempt.saturating_sub(1).min(4));
    let jitter = rand::random_range(0..=25);
    let delay = Duration::from_millis(
        retry_after_secs
            .saturating_mul(1_000)
            .max(exponential)
            .saturating_add(jitter),
    );
    tokio::time::sleep(delay).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_endpoint_is_loopback_only_with_an_explicit_port() {
        let transport: Arc<dyn crate::http::HttpTransport> =
            Arc::new(crate::http::ReqwestTransport::loopback_engine().unwrap());
        let key = SecretString::from("test-key");
        assert!(
            ExaClient::with_endpoint(
                SearchRegion::Us,
                "http://127.0.0.1:8080",
                key.clone(),
                Arc::clone(&transport),
                RetryPolicy::default()
            )
            .is_ok()
        );
        for endpoint in [
            "https://127.0.0.1:8080",
            "http://example.com:8080",
            "http://127.0.0.1",
            "http://127.0.0.1:8080/search",
            "http://user@127.0.0.1:8080",
        ] {
            assert!(
                ExaClient::with_endpoint(
                    SearchRegion::Us,
                    endpoint,
                    key.clone(),
                    Arc::clone(&transport),
                    RetryPolicy::default()
                )
                .is_err(),
                "{endpoint}"
            );
        }
    }

    #[test]
    fn region_verification_fails_closed_for_data_responses() {
        let response = |status: u16, region: Option<&str>| crate::http::HttpResponse {
            status,
            headers: region
                .map(|value| {
                    let mut headers = std::collections::BTreeMap::new();
                    headers.insert("x-exa-processing-region".into(), value.into());
                    headers
                })
                .unwrap_or_default(),
            body: Vec::new(),
        };
        assert!(verify_region(&response(200, Some("us")), SearchRegion::Us).is_ok());
        for region in [None, Some("eu")] {
            assert_eq!(
                verify_region(&response(200, region), SearchRegion::Us)
                    .unwrap_err()
                    .code(),
                "E_CLIENT_REGION_DENIED"
            );
        }
        assert!(verify_region(&response(403, None), SearchRegion::Us).is_ok());
    }

    #[test]
    fn lite_body_has_no_live_or_summary_fields() {
        let request = ExaRequest {
            query: "query".into(),
            objective: None,
            search_type: "lite".into(),
            num_results: 5,
            include_domains: vec![],
            exclude_domains: vec![],
            start_published_date: None,
            end_published_date: None,
            freshness_hours: None,
            country: Some("BR".into()),
            highlights: true,
            max_characters_per_result: 2_000,
            user_identifier: "opaque".into(),
            output_schema: None,
            system_prompt: None,
        };
        let body = request.body().unwrap();
        assert!(body["contents"]["highlights"].is_object());
        assert!(body.get("outputSchema").is_none());
        assert!(body["contents"].get("maxAgeHours").is_none());
        assert_eq!(body["userLocation"]["country"], json!("BR"));
    }
}
