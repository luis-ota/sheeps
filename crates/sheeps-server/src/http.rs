//! Minimal, strict HTTP/1.1 without a shell.
//!
//! The edge accepts only typed methods and routes, size-limited JSON bodies
//! and unambiguous framing: `Transfer-Encoding` is rejected, duplicate framing
//! headers are rejected and the body is read by its exact bytes. There is no
//! generic proxy, tunnel, command execution or file access.

use std::collections::HashMap;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::error::{ServerError, ServerResult};

/// Header size limit in bytes.
pub const MAX_HEADER_BYTES: usize = 16 * 1024;
/// Body limit for webhooks.
pub const HOOK_BODY_LIMIT: usize = 256 * 1024;
/// Body limit for API/MCP.
pub const API_BODY_LIMIT: usize = 1024 * 1024;

/// Headers with names normalized to lowercase.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Headers {
    values: HashMap<String, String>,
}

impl std::fmt::Debug for Headers {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        const REDACTED: &[&str] = &[
            "authorization",
            "proxy-authorization",
            "cookie",
            "set-cookie",
            "sheeps-signature",
            "x-api-key",
        ];
        let mut map = formatter.debug_map();
        for (name, value) in &self.values {
            if REDACTED.contains(&name.as_str()) {
                map.entry(name, &"[REDACTED]");
            } else {
                map.entry(name, value);
            }
        }
        map.finish()
    }
}

impl Headers {
    /// Empty map.
    pub fn new() -> Self {
        Self::default()
    }

    /// Inserts/overwrites a header (last one wins; the parser rejects duplicate
    /// framing headers before reaching this point).
    pub fn insert(&mut self, name: &str, value: &str) {
        self.values
            .insert(name.to_ascii_lowercase(), value.trim().to_owned());
    }

    /// Reads a header by name, case-insensitively.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.values
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
    }

    /// Iterates the headers.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.values
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
    }
}

/// Already framed request.
#[derive(Clone)]
pub struct Request {
    /// Uppercase method.
    pub method: String,
    /// Path without query.
    pub path: String,
    /// Query string without `?` (may be empty).
    pub query: String,
    /// Normalized headers.
    pub headers: Headers,
    /// Raw body.
    pub body: Vec<u8>,
    /// Connection came from loopback.
    pub loopback: bool,
}

impl Request {
    /// Is Content-Type JSON (with optional charset)?
    pub fn is_json(&self) -> bool {
        self.headers
            .get("content-type")
            .map(|value| {
                let value = value.to_ascii_lowercase();
                value == "application/json" || value.starts_with("application/json;")
            })
            .unwrap_or(false)
    }
}

impl std::fmt::Debug for Request {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Request")
            .field("method", &self.method)
            .field("path", &self.path)
            .field("query", &self.query)
            .field("headers", &self.headers)
            .field("body_len", &self.body.len())
            .field("loopback", &self.loopback)
            .finish()
    }
}

/// HTTP response.
#[derive(Debug, Clone)]
pub struct Response {
    /// Status.
    pub status: u16,
    /// Extra headers.
    pub headers: Vec<(String, String)>,
    /// Body.
    pub body: Vec<u8>,
}

impl Response {
    /// JSON response.
    pub fn json(status: u16, value: &serde_json::Value) -> Self {
        Self {
            status,
            headers: vec![(
                "Content-Type".into(),
                "application/json; charset=utf-8".into(),
            )],
            body: serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec()),
        }
    }

    /// Stable error response.
    pub fn error(error: &ServerError, request_id: &str) -> Self {
        Self::json(
            error.http_status(),
            &serde_json::json!({
                "error": {
                    "code": error.code(),
                    "message": error.public_message(),
                    "request_id": request_id,
                    "retryable": error.retryable(),
                }
            }),
        )
    }

    /// Plain text.
    pub fn text(status: u16, body: impl Into<String>) -> Self {
        Self {
            status,
            headers: vec![("Content-Type".into(), "text/plain; charset=utf-8".into())],
            body: body.into().into_bytes(),
        }
    }

    /// Serializes for the connection.
    pub fn encode(&self) -> Vec<u8> {
        let reason = reason_phrase(self.status);
        let mut head = format!("HTTP/1.1 {status} {reason}\r\n", status = self.status);
        for (name, value) in &self.headers {
            head.push_str(name);
            head.push_str(": ");
            head.push_str(value);
            head.push_str("\r\n");
        }
        head.push_str(&format!("Content-Length: {len}\r\n", len = self.body.len()));
        head.push_str("Connection: close\r\n");
        head.push_str("X-Content-Type-Options: nosniff\r\n");
        head.push_str("\r\n");
        let mut bytes = head.into_bytes();
        bytes.extend_from_slice(&self.body);
        bytes
    }
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        410 => "Gone",
        411 => "Length Required",
        413 => "Payload Too Large",
        415 => "Unsupported Media Type",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "Unknown",
    }
}

/// Reads a request from a socket with a timeout and limits.
pub async fn read_request(
    stream: &mut TcpStream,
    loopback: bool,
    timeout: Duration,
) -> ServerResult<Request> {
    let (header_bytes, mut body) = tokio::time::timeout(timeout, read_until_headers(stream))
        .await
        .map_err(|_| ServerError::BadRequest("header timeout"))??;
    let (request_line, header_block) = split_head(&header_bytes)?;
    let (method, target, version) = parse_request_line(&request_line)?;
    if version != "HTTP/1.1" && version != "HTTP/1.0" {
        return Err(ServerError::BadRequest("unsupported http version"));
    }
    let (path, query) = split_target(target)?;
    let headers = parse_headers(&header_block)?;
    if headers.get("transfer-encoding").is_some() {
        return Err(ServerError::BadRequest(
            "transfer-encoding is not supported",
        ));
    }
    let content_length = match headers.get("content-length") {
        Some(value) => value
            .parse::<usize>()
            .map_err(|_| ServerError::BadRequest("invalid content-length"))?,
        None => 0,
    };
    let limit = if path.starts_with("/v1/hooks/") {
        HOOK_BODY_LIMIT
    } else {
        API_BODY_LIMIT
    };
    if content_length > limit {
        return Err(ServerError::PayloadTooLarge);
    }
    if content_length > 0 && matches!(method.as_str(), "GET" | "HEAD" | "DELETE") {
        return Err(ServerError::BadRequest("body not allowed"));
    }
    if body.len() > content_length {
        return Err(ServerError::BadRequest("body exceeds content-length"));
    }
    let buffered_body_len = body.len();
    body.resize(content_length, 0);
    if buffered_body_len < content_length {
        tokio::time::timeout(timeout, stream.read_exact(&mut body[buffered_body_len..]))
            .await
            .map_err(|_| ServerError::BadRequest("body timeout"))??;
    }
    Ok(Request {
        method,
        path,
        query,
        headers,
        body,
        loopback,
    })
}

async fn read_until_headers(stream: &mut TcpStream) -> ServerResult<(Vec<u8>, Vec<u8>)> {
    let mut buffer = Vec::with_capacity(1024);
    let mut chunk = [0_u8; 1024];
    loop {
        let read = stream.read(&mut chunk).await?;
        if read == 0 {
            return Err(ServerError::BadRequest("connection closed"));
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(position) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            let header_end = position + 4;
            if header_end > MAX_HEADER_BYTES {
                return Err(ServerError::PayloadTooLarge);
            }
            let body = buffer.split_off(header_end);
            return Ok((buffer, body));
        }
        if buffer.len() > MAX_HEADER_BYTES {
            return Err(ServerError::PayloadTooLarge);
        }
    }
}

fn split_head(bytes: &[u8]) -> ServerResult<(String, String)> {
    let text =
        std::str::from_utf8(bytes).map_err(|_| ServerError::BadRequest("headers are not utf-8"))?;
    let (head, _) = text
        .split_once("\r\n\r\n")
        .ok_or(ServerError::BadRequest("incomplete headers"))?;
    let (request_line, header_block) = head
        .split_once("\r\n")
        .map_or((head, ""), |(line, rest)| (line, rest));
    Ok((request_line.to_owned(), header_block.to_owned()))
}

fn parse_request_line(line: &str) -> ServerResult<(String, &str, &str)> {
    let mut parts = line.split(' ');
    let method = parts.next().unwrap_or_default();
    let target = parts.next().unwrap_or_default();
    let version = parts.next().unwrap_or_default();
    if parts.next().is_some() || method.is_empty() || target.is_empty() || version.is_empty() {
        return Err(ServerError::BadRequest("malformed request line"));
    }
    if method.len() > 16 || !method.bytes().all(|byte| byte.is_ascii_uppercase()) {
        return Err(ServerError::BadRequest("invalid method"));
    }
    Ok((method.to_owned(), target, version))
}

fn split_target(target: &str) -> ServerResult<(String, String)> {
    if !target.starts_with('/') || target.len() > 2_048 {
        return Err(ServerError::BadRequest("absolute or invalid target"));
    }
    if target.contains('#') || target.contains('\\') {
        return Err(ServerError::BadRequest("invalid target"));
    }
    match target.split_once('?') {
        Some((path, query)) => {
            if query.len() > 512 {
                return Err(ServerError::BadRequest("query too long"));
            }
            Ok((path.to_owned(), query.to_owned()))
        }
        None => Ok((target.to_owned(), String::new())),
    }
}

fn parse_headers(block: &str) -> ServerResult<Headers> {
    let mut headers = Headers::new();
    let mut seen = HashMap::<String, u32>::new();
    for line in block.split("\r\n").filter(|line| !line.is_empty()) {
        if line.starts_with(' ') || line.starts_with('\t') {
            return Err(ServerError::BadRequest("obsolete line folding"));
        }
        let (name, value) = line
            .split_once(':')
            .ok_or(ServerError::BadRequest("malformed header"))?;
        let name = name.trim();
        if name.is_empty()
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        {
            return Err(ServerError::BadRequest("invalid header name"));
        }
        let value = value.trim();
        if value.len() > 8_192 || value.chars().any(char::is_control) {
            return Err(ServerError::BadRequest("invalid header value"));
        }
        let normalized = name.to_ascii_lowercase();
        let count = seen.entry(normalized.clone()).or_insert(0);
        *count += 1;
        if *count > 1 {
            // Rejecting every duplicate prevents smuggling and token/signature
            // ambiguity. Repeatable headers are not used here.
            return Err(ServerError::BadRequest("duplicate header"));
        }
        headers.insert(&normalized, value);
    }
    Ok(headers)
}

/// Writes a response and closes the connection.
pub async fn write_response(stream: &mut TcpStream, response: &Response) -> ServerResult<()> {
    stream.write_all(&response.encode()).await?;
    stream.flush().await?;
    Ok(())
}

/// Encodes the HTTP/1.1 response head for an SSE stream.
pub fn sse_response_head(request_id: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 200 OK\r\n\
         Content-Type: text/event-stream; charset=utf-8\r\n\
         Cache-Control: no-cache\r\n\
         Connection: close\r\n\
         X-Content-Type-Options: nosniff\r\n\
         X-Request-Id: {request_id}\r\n\r\n"
    )
    .into_bytes()
}

/// Formats a single SSE frame with `id: <workspace>:<seq>`, `event:`, and `data:`.
pub fn format_sse_event(
    workspace_id: &str,
    seq: i64,
    kind: &str,
    data: &serde_json::Value,
) -> Vec<u8> {
    let json = serde_json::to_string(data).unwrap_or_else(|_| "{}".to_owned());
    format!("id: {workspace_id}:{seq}\nevent: {kind}\ndata: {json}\n\n").into_bytes()
}

/// Writes an SSE chunk to the stream with a bounded write timeout.
pub async fn write_sse_bytes(
    stream: &mut TcpStream,
    bytes: &[u8],
    timeout: Duration,
) -> ServerResult<()> {
    tokio::time::timeout(timeout, async {
        stream.write_all(bytes).await?;
        stream.flush().await?;
        Ok::<(), std::io::Error>(())
    })
    .await
    .map_err(|_| {
        ServerError::Io(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "sse write",
        ))
    })??;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headers_are_case_insensitive() {
        let mut headers = Headers::new();
        headers.insert("Sheeps-Event", "github.push");
        assert_eq!(headers.get("sheeps-event"), Some("github.push"));
    }

    #[test]
    fn response_has_content_length_and_nosniff() {
        let response = Response::text(200, "ok");
        let encoded = String::from_utf8(response.encode()).unwrap();
        assert!(encoded.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(encoded.contains("Content-Length: 2\r\n"));
        assert!(encoded.contains("X-Content-Type-Options: nosniff"));
    }

    #[test]
    fn large_body_maps_to_413_without_allocating() {
        let response = Response::error(&ServerError::PayloadTooLarge, "req_1");
        assert_eq!(response.status, 413);
        assert!(
            String::from_utf8(response.body)
                .unwrap()
                .contains("E_PAYLOAD_TOO_LARGE")
        );
    }

    #[test]
    fn parser_rejects_folding_and_duplicates() {
        assert!(parse_headers("A: 1\r\n B: 2").is_err());
        assert!(parse_headers("Content-Length: 1\r\ncontent-length: 2").is_err());
    }

    #[test]
    fn debug_redacts_credentials_and_body() {
        let mut headers = Headers::new();
        headers.insert("authorization", "Bearer tok_secret_value");
        headers.insert("sheeps-signature", "t=1,v2=abcdef");
        headers.insert("sheeps-event", "github.push");
        let request = Request {
            method: "POST".to_owned(),
            path: "/v1/hooks/hk_1".to_owned(),
            query: String::new(),
            headers,
            body: b"private body".to_vec(),
            loopback: false,
        };
        let rendered = format!("{request:?}");
        assert!(!rendered.contains("tok_secret_value"));
        assert!(!rendered.contains("abcdef"));
        assert!(!rendered.contains("private body"));
        assert!(rendered.contains("[REDACTED]"));
        assert!(rendered.contains("body_len"));
    }
}
