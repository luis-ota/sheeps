//! Narrow HTTP transport shared by the Exa and Firecrawl Local adapters.

use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

use async_trait::async_trait;
use reqwest::header::{HeaderName, HeaderValue};
use reqwest::{Client, Method, Url};

use crate::error::{ToolError, ToolResult};
use crate::ports::EgressProof;

/// Maximum response body accepted from either provider.
pub const MAX_HTTP_BODY: usize = 2 * 1024 * 1024;

/// HTTP method used by the adapters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HttpMethod {
    /// GET.
    Get,
    /// POST.
    Post,
    /// DELETE.
    Delete,
}

/// One provider request. Debug output redacts headers and body.
#[derive(Clone)]
pub struct HttpRequest {
    /// Method.
    pub method: HttpMethod,
    /// Absolute URL fixed by adapter configuration.
    pub url: String,
    /// Headers; may contain provider credentials.
    pub headers: Vec<(String, String)>,
    /// JSON or empty body.
    pub body: Vec<u8>,
    /// Total request deadline.
    pub timeout: Duration,
}

impl fmt::Debug for HttpRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpRequest")
            .field("method", &self.method)
            .field("url", &self.url)
            .field("headers", &"<redacted>")
            .field("body", &"<redacted>")
            .field("timeout", &self.timeout)
            .finish()
    }
}

impl HttpRequest {
    /// Build a JSON POST request.
    pub fn post_json(url: impl Into<String>, body: &serde_json::Value) -> ToolResult<Self> {
        Ok(Self {
            method: HttpMethod::Post,
            url: url.into(),
            headers: vec![("content-type".into(), "application/json".into())],
            body: serde_json::to_vec(body).map_err(|_| ToolError::Internal("json_encode"))?,
            timeout: Duration::from_secs(30),
        })
    }

    /// Build a GET request.
    pub fn get(url: impl Into<String>) -> Self {
        Self {
            method: HttpMethod::Get,
            url: url.into(),
            headers: Vec::new(),
            body: Vec::new(),
            timeout: Duration::from_secs(30),
        }
    }

    /// Build a DELETE request.
    pub fn delete(url: impl Into<String>) -> Self {
        Self {
            method: HttpMethod::Delete,
            url: url.into(),
            headers: Vec::new(),
            body: Vec::new(),
            timeout: Duration::from_secs(30),
        }
    }

    /// Add a header. The production transport marks it sensitive.
    pub fn header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    /// Set the total deadline.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }
}

/// Provider HTTP response with a bounded body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    /// HTTP status.
    pub status: u16,
    /// Lowercase response headers.
    pub headers: BTreeMap<String, String>,
    /// Raw bytes, never included in errors or audit.
    pub body: Vec<u8>,
}

impl HttpResponse {
    /// Parse a JSON response body.
    pub fn json<T: serde::de::DeserializeOwned>(&self) -> ToolResult<T> {
        serde_json::from_slice(&self.body).map_err(|_| ToolError::Http)
    }

    /// Case-insensitive header lookup.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
    }
}

/// Transport port. Production uses reqwest; tests use a local fake HTTP server.
#[async_trait]
pub trait HttpTransport: Send + Sync {
    /// Send one request without automatically following redirects.
    async fn send(&self, request: HttpRequest) -> ToolResult<HttpResponse>;
}

/// Production HTTP transport with rustls, no cookies, and no redirects.
///
/// There is no general-purpose constructor. A transport either tunnels every
/// public-web connection through the cell's [`EgressProxy`](crate::egress::EgressProxy)
/// or talks only to the loopback Firecrawl Local engine.
pub struct ReqwestTransport {
    client: Client,
}

impl ReqwestTransport {
    /// Transport that sends every request through the proof's loopback egress
    /// proxy. Reqwest then issues `CONNECT` for each HTTPS origin, so the proxy
    /// performs the only DNS lookup and pins the dialed addresses. Redirects are
    /// disabled so provider keys are never forwarded to a different origin.
    ///
    /// Explicit proxies disable reqwest's automatic system-proxy lookup, so the
    /// environment cannot add a route around the cell proxy.
    pub fn via_egress_proxy(proof: &EgressProof) -> ToolResult<Self> {
        let proxy = reqwest::Proxy::all(proof.proxy.as_str())
            .map_err(|_| ToolError::EgressCellUnverified)?;
        let client = Client::builder()
            .proxy(proxy)
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(concat!("sheeps-web-tools/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|_| ToolError::Http)?;
        Ok(Self { client })
    }

    /// Transport for the loopback Firecrawl Local engine only. It ignores every
    /// proxy setting. Callers must validate the endpoint as loopback first; the
    /// engine's own public egress is confined by the cell netns and its proxy
    /// configuration, which this client does not control.
    pub fn loopback_engine() -> ToolResult<Self> {
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(concat!("sheeps-web-tools/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|_| ToolError::Http)?;
        Ok(Self { client })
    }
}

#[async_trait]
impl HttpTransport for ReqwestTransport {
    async fn send(&self, request: HttpRequest) -> ToolResult<HttpResponse> {
        let url = Url::parse(&request.url).map_err(|_| ToolError::Http)?;
        let method = match request.method {
            HttpMethod::Get => Method::GET,
            HttpMethod::Post => Method::POST,
            HttpMethod::Delete => Method::DELETE,
        };
        let mut builder = self.client.request(method, url).timeout(request.timeout);
        for (name, value) in request.headers {
            let header_name =
                HeaderName::from_bytes(name.as_bytes()).map_err(|_| ToolError::Http)?;
            let mut header_value = HeaderValue::from_str(&value).map_err(|_| ToolError::Http)?;
            header_value.set_sensitive(true);
            builder = builder.header(header_name, header_value);
        }
        let response = builder.body(request.body).send().await.map_err(|error| {
            if error.is_timeout() {
                ToolError::HttpTimeout
            } else {
                ToolError::Http
            }
        })?;
        let status = response.status().as_u16();
        let mut headers = BTreeMap::new();
        for (name, value) in response.headers() {
            if let Ok(value) = value.to_str() {
                headers.insert(name.as_str().to_ascii_lowercase(), value.to_owned());
            }
        }
        let mut response = response;
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|error| {
            if error.is_timeout() {
                ToolError::HttpTimeout
            } else {
                ToolError::Http
            }
        })? {
            if body.len().saturating_add(chunk.len()) > MAX_HTTP_BODY {
                return Err(ToolError::ResponseTooLarge);
            }
            body.extend_from_slice(&chunk);
        }
        Ok(HttpResponse {
            status,
            headers,
            body,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_debug_redacts_credentials_and_query_body() {
        let request = HttpRequest::post_json(
            "https://api.exa.ai/search",
            &serde_json::json!({"query": "private"}),
        )
        .unwrap()
        .header("x-api-key", "secret");
        let rendered = format!("{request:?}");
        assert!(!rendered.contains("private"));
        assert!(!rendered.contains("secret"));
    }
}
