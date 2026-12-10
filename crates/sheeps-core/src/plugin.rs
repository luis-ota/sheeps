//! Subprocess JSONL plugin protocol (docs/engineering/foundation.md §9).
//!
//! Defines the plugin manifest (`sheeps-plugin.toml`), the versioned JSONL
//! stdin/stdout request/response protocol (`describe`, `handle_event`),
//! stable error codes, and the [`PluginHost`] port trait.

use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::events::DomainEvent;
use crate::hash::ContentHash;

/// Current version of the JSONL stdin/stdout plugin protocol.
pub const PLUGIN_PROTOCOL_VERSION: u32 = 1;

/// Default execution timeout per plugin invocation in milliseconds.
pub const DEFAULT_PLUGIN_TIMEOUT_MS: u64 = 5_000;

/// Default maximum stdout/stderr bytes accepted from a plugin invocation.
pub const DEFAULT_PLUGIN_MAX_OUTPUT_BYTES: usize = 64 * 1024;

/// Manifest of a subprocess plugin (`sheeps-plugin.toml`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PluginManifest {
    /// Unique plugin name.
    pub name: String,
    /// Semantic or package version of the plugin.
    #[serde(default)]
    pub version: String,
    /// Version of the JSONL stdin/stdout protocol.
    pub protocol_version: u32,
    /// Executable path or binary name.
    #[serde(default)]
    pub executable: String,
    /// Static arguments passed to the executable before the JSONL session.
    #[serde(default)]
    pub argv: Vec<String>,
    /// Expected SHA-256 digest of the plugin executable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<ContentHash>,
    /// Declarative capability guardrails requested by the plugin.
    #[serde(default)]
    pub capabilities: Vec<String>,
    /// Per-invocation timeout in milliseconds.
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    /// Maximum stdout/stderr output size in bytes.
    #[serde(default = "default_max_output_bytes")]
    pub max_output_bytes: usize,
    /// Domain event kinds this plugin subscribes to.
    #[serde(default)]
    pub subscribed_events: Vec<String>,
}

impl PluginManifest {
    /// Parses a TOML manifest in memory.
    pub fn parse_toml(input: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(input)
    }

    /// Validates the manifest fields without performing I/O.
    pub fn validate(&self) -> Result<(), PluginError> {
        if self.name.trim().is_empty() {
            return Err(PluginError::new(
                PluginErrorCode::ExecutionFailed,
                "plugin name must not be empty",
            ));
        }
        if self.protocol_version != PLUGIN_PROTOCOL_VERSION {
            return Err(PluginError::new(
                PluginErrorCode::UnsupportedProtocol,
                format!(
                    "unsupported plugin protocol version {}; expected {}",
                    self.protocol_version, PLUGIN_PROTOCOL_VERSION
                ),
            ));
        }
        if self.timeout_ms == 0 {
            return Err(PluginError::new(
                PluginErrorCode::ExecutionFailed,
                "plugin timeout_ms must be greater than zero",
            ));
        }
        if self.max_output_bytes == 0 {
            return Err(PluginError::new(
                PluginErrorCode::ExecutionFailed,
                "plugin max_output_bytes must be greater than zero",
            ));
        }
        Ok(())
    }
}

/// Versioned JSONL request sent to a plugin over stdin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginRequest {
    /// Protocol version (`1`).
    pub protocol_version: u32,
    /// Caller-assigned request identifier echoed in the response.
    pub request_id: String,
    /// Operation to execute.
    #[serde(flatten)]
    pub op: PluginOp,
}

impl PluginRequest {
    /// Creates a `describe` request for protocol version 1.
    pub fn describe(request_id: impl Into<String>) -> Self {
        Self {
            protocol_version: PLUGIN_PROTOCOL_VERSION,
            request_id: request_id.into(),
            op: PluginOp::Describe,
        }
    }

    /// Creates a `handle_event` request for protocol version 1.
    pub fn handle_event(request_id: impl Into<String>, event: DomainEvent) -> Self {
        Self {
            protocol_version: PLUGIN_PROTOCOL_VERSION,
            request_id: request_id.into(),
            op: PluginOp::HandleEvent {
                event: Box::new(event),
            },
        }
    }

    /// Encodes the request as a single JSONL line (without trailing newline).
    pub fn to_jsonl(&self) -> Result<String, PluginError> {
        serde_json::to_string(self).map_err(|err| {
            PluginError::new(
                PluginErrorCode::InvalidJsonl,
                format!("failed to encode plugin request: {err}"),
            )
        })
    }

    /// Decodes a single JSONL line into a [`PluginRequest`].
    pub fn from_jsonl(line: &str) -> Result<Self, PluginError> {
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.contains('\n') || trimmed.contains('\r') {
            return Err(PluginError::new(
                PluginErrorCode::InvalidJsonl,
                "plugin JSONL request must be a single line",
            ));
        }
        let req: Self = serde_json::from_str(trimmed).map_err(|err| {
            PluginError::new(
                PluginErrorCode::InvalidJsonl,
                format!("invalid plugin JSONL request: {err}"),
            )
        })?;
        if req.protocol_version != PLUGIN_PROTOCOL_VERSION {
            return Err(PluginError::new(
                PluginErrorCode::UnsupportedProtocol,
                format!("unsupported protocol_version {}", req.protocol_version),
            ));
        }
        Ok(req)
    }
}

/// Supported operations in the plugin JSONL protocol.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum PluginOp {
    /// Query plugin metadata, capabilities, and subscribed events.
    Describe,
    /// Deliver a domain event to the plugin.
    HandleEvent {
        /// Domain event payload.
        event: Box<DomainEvent>,
    },
}

/// Versioned JSONL response emitted by a plugin on stdout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginResponse {
    /// Protocol version (`1`).
    pub protocol_version: u32,
    /// Request identifier echoed from [`PluginRequest::request_id`].
    pub request_id: String,
    /// Whether the operation succeeded.
    pub ok: bool,
    /// Operation result when `ok == true`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<PluginResponseResult>,
    /// Error details when `ok == false`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<PluginErrorDetail>,
}

impl PluginResponse {
    /// Builds a successful `describe` response.
    pub fn ok_describe(request_id: impl Into<String>, result: DescribeResult) -> Self {
        Self {
            protocol_version: PLUGIN_PROTOCOL_VERSION,
            request_id: request_id.into(),
            ok: true,
            result: Some(PluginResponseResult::Describe(result)),
            error: None,
        }
    }

    /// Builds a successful `handle_event` response.
    pub fn ok_handle_event(request_id: impl Into<String>, result: HandleEventResult) -> Self {
        Self {
            protocol_version: PLUGIN_PROTOCOL_VERSION,
            request_id: request_id.into(),
            ok: true,
            result: Some(PluginResponseResult::HandleEvent(result)),
            error: None,
        }
    }

    /// Builds an error response.
    pub fn err(
        request_id: impl Into<String>,
        code: PluginErrorCode,
        message: impl Into<String>,
    ) -> Self {
        Self {
            protocol_version: PLUGIN_PROTOCOL_VERSION,
            request_id: request_id.into(),
            ok: false,
            result: None,
            error: Some(PluginErrorDetail {
                code,
                message: message.into(),
            }),
        }
    }

    /// Encodes the response as a single JSONL line (without trailing newline).
    pub fn to_jsonl(&self) -> Result<String, PluginError> {
        serde_json::to_string(self).map_err(|err| {
            PluginError::new(
                PluginErrorCode::InvalidJsonl,
                format!("failed to encode plugin response: {err}"),
            )
        })
    }

    /// Decodes a single JSONL line into a [`PluginResponse`].
    pub fn from_jsonl(line: &str) -> Result<Self, PluginError> {
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.contains('\n') || trimmed.contains('\r') {
            return Err(PluginError::new(
                PluginErrorCode::InvalidJsonl,
                "plugin JSONL response must be a single line",
            ));
        }
        let resp: Self = serde_json::from_str(trimmed).map_err(|err| {
            PluginError::new(
                PluginErrorCode::InvalidJsonl,
                format!("invalid plugin JSONL response: {err}"),
            )
        })?;
        if resp.protocol_version != PLUGIN_PROTOCOL_VERSION {
            return Err(PluginError::new(
                PluginErrorCode::UnsupportedProtocol,
                format!("unsupported protocol_version {}", resp.protocol_version),
            ));
        }
        Ok(resp)
    }
}

/// Typed result payload inside [`PluginResponse`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PluginResponseResult {
    /// Result of a `describe` operation.
    Describe(DescribeResult),
    /// Result of a `handle_event` operation.
    HandleEvent(HandleEventResult),
}

/// Metadata returned by a plugin in response to `describe`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DescribeResult {
    /// Plugin name.
    pub name: String,
    /// Plugin version.
    pub version: String,
    /// Supported protocol version.
    pub protocol_version: u32,
    /// Capabilities declared by the plugin.
    #[serde(default)]
    pub capabilities: Vec<String>,
    /// Event kinds subscribed to by the plugin.
    #[serde(default)]
    pub subscribed_events: Vec<String>,
}

/// Outcome returned by a plugin in response to `handle_event`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandleEventResult {
    /// Whether the plugin processed the event.
    pub handled: bool,
    /// Optional non-sensitive diagnostic notes.
    #[serde(default)]
    pub notes: Vec<String>,
}

/// Structured error payload inside [`PluginResponse`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginErrorDetail {
    /// Stable machine-readable error code.
    pub code: PluginErrorCode,
    /// Human-readable error description (never includes secrets).
    pub message: String,
}

/// Stable error codes for plugin execution and protocol failures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Error)]
#[serde(rename_all = "snake_case")]
pub enum PluginErrorCode {
    /// Subprocess exceeded `timeout_ms`.
    #[error("plugin timed out")]
    Timeout,
    /// Subprocess output exceeded `max_output_bytes`.
    #[error("plugin output limit exceeded")]
    OutputLimitExceeded,
    /// Malformed or multi-line JSONL message.
    #[error("invalid plugin JSONL")]
    InvalidJsonl,
    /// Protocol version mismatch.
    #[error("unsupported plugin protocol")]
    UnsupportedProtocol,
    /// Subprocess exited with a non-zero exit code.
    #[error("plugin exited with non-zero status")]
    NonZeroExit,
    /// Executable SHA-256 digest did not match the installed manifest.
    #[error("plugin digest mismatch")]
    DigestMismatch,
    /// Plugin is installed but disabled.
    #[error("plugin is disabled")]
    Disabled,
    /// Other subprocess spawn or I/O failure.
    #[error("plugin execution failed")]
    ExecutionFailed,
}

impl PluginErrorCode {
    /// Returns the stable `snake_case` identifier for this error code.
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Timeout => "timeout",
            Self::OutputLimitExceeded => "output_limit_exceeded",
            Self::InvalidJsonl => "invalid_jsonl",
            Self::UnsupportedProtocol => "unsupported_protocol",
            Self::NonZeroExit => "non_zero_exit",
            Self::DigestMismatch => "digest_mismatch",
            Self::Disabled => "disabled",
            Self::ExecutionFailed => "execution_failed",
        }
    }
}

/// Error returned by [`PluginHost`] operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginError {
    /// Stable error code.
    pub code: PluginErrorCode,
    /// Safe diagnostic message.
    pub message: String,
}

impl PluginError {
    /// Creates a new [`PluginError`].
    pub fn new(code: PluginErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for PluginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code.as_str(), self.message)
    }
}

impl std::error::Error for PluginError {}

/// Port trait implemented by the subprocess plugin host adapter.
pub trait PluginHost: Send + Sync {
    /// Queries plugin metadata via the `describe` JSONL operation.
    fn describe(&self, manifest: &PluginManifest) -> Result<DescribeResult, PluginError>;

    /// Delivers a [`DomainEvent`] to the plugin via `handle_event`.
    fn handle_event(
        &self,
        manifest: &PluginManifest,
        event: &DomainEvent,
    ) -> Result<HandleEventResult, PluginError>;
}

const fn default_timeout_ms() -> u64 {
    DEFAULT_PLUGIN_TIMEOUT_MS
}

const fn default_max_output_bytes() -> usize {
    DEFAULT_PLUGIN_MAX_OUTPUT_BYTES
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::{EventMeta, EventPayload};
    use crate::ids::{BotId, CorrelationId, EventId};
    use crate::time::Timestamp;
    use ulid::Ulid;

    fn sample_event() -> DomainEvent {
        let meta = EventMeta {
            event_id: EventId::from_ulid(Ulid::from_parts(1_700_000_000_000, 1)),
            occurred_at: Timestamp::from_millis(1_700_000_000_000),
            correlation_id: CorrelationId::from_ulid(Ulid::from_parts(1_700_000_000_000, 2)),
        };
        let bot_id = BotId::from_ulid(Ulid::from_parts(1_700_000_000_000, 3));
        DomainEvent::new(EventPayload::BotCreated { bot_id }, bot_id, meta)
    }

    #[test]
    fn manifest_parses_toml() {
        let manifest: PluginManifest =
            toml::from_str("name = \"eco\"\nprotocol_version = 1\n").expect("valid manifest");
        assert_eq!(manifest.name, "eco");
        assert_eq!(manifest.protocol_version, 1);
        assert_eq!(manifest.timeout_ms, DEFAULT_PLUGIN_TIMEOUT_MS);
        assert_eq!(manifest.max_output_bytes, DEFAULT_PLUGIN_MAX_OUTPUT_BYTES);
    }

    #[test]
    fn full_manifest_roundtrips_toml_and_validates() {
        let digest = ContentHash::compute_bytes(b"plugin-binary");
        let toml_input = format!(
            "name = \"audit-sink\"\n\
             version = \"0.2.1\"\n\
             protocol_version = 1\n\
             executable = \"/usr/local/bin/audit-sink\"\n\
             argv = [\"--jsonl\"]\n\
             digest = \"{digest}\"\n\
             capabilities = [\"read_events\"]\n\
             timeout_ms = 2500\n\
             max_output_bytes = 16384\n\
             subscribed_events = [\"run.completed\", \"approval.decided\"]\n"
        );
        let manifest = PluginManifest::parse_toml(&toml_input).expect("full manifest parses");
        manifest.validate().expect("manifest is valid");
        assert_eq!(manifest.digest, Some(digest));
        assert_eq!(manifest.argv, vec!["--jsonl"]);
        assert_eq!(manifest.timeout_ms, 2500);
        assert_eq!(manifest.max_output_bytes, 16384);

        let reencoded = toml::to_string_pretty(&manifest).expect("serializes");
        let reparsed = PluginManifest::parse_toml(&reencoded).expect("reparses");
        assert_eq!(reparsed, manifest);
    }

    #[test]
    fn manifest_validation_rejects_invalid_fields() {
        let base = PluginManifest::parse_toml("name = \"eco\"\nprotocol_version = 1\n").unwrap();

        let mut bad_proto = base.clone();
        bad_proto.protocol_version = 2;
        assert_eq!(
            bad_proto.validate().unwrap_err().code,
            PluginErrorCode::UnsupportedProtocol
        );

        let mut empty_name = base.clone();
        empty_name.name = "  ".to_owned();
        assert_eq!(
            empty_name.validate().unwrap_err().code,
            PluginErrorCode::ExecutionFailed
        );

        let mut zero_timeout = base;
        zero_timeout.timeout_ms = 0;
        assert_eq!(
            zero_timeout.validate().unwrap_err().code,
            PluginErrorCode::ExecutionFailed
        );
    }

    #[test]
    fn jsonl_request_and_response_roundtrip() {
        let describe_req = PluginRequest::describe("req-1");
        let line = describe_req.to_jsonl().expect("encodes describe");
        assert!(!line.contains('\n'));
        assert_eq!(PluginRequest::from_jsonl(&line).unwrap(), describe_req);

        let event_req = PluginRequest::handle_event("req-2", sample_event());
        let event_line = event_req.to_jsonl().expect("encodes handle_event");
        assert!(!event_line.contains('\n'));
        assert_eq!(PluginRequest::from_jsonl(&event_line).unwrap(), event_req);

        let describe_resp = PluginResponse::ok_describe(
            "req-1",
            DescribeResult {
                name: "eco".to_owned(),
                version: "1.0.0".to_owned(),
                protocol_version: 1,
                capabilities: vec!["read_events".to_owned()],
                subscribed_events: vec!["bot.created".to_owned()],
            },
        );
        let resp_line = describe_resp.to_jsonl().expect("encodes response");
        assert_eq!(
            PluginResponse::from_jsonl(&resp_line).unwrap(),
            describe_resp
        );

        let handle_resp = PluginResponse::ok_handle_event(
            "req-2",
            HandleEventResult {
                handled: true,
                notes: vec!["recorded".to_owned()],
            },
        );
        let handle_line = handle_resp.to_jsonl().expect("encodes handle_event resp");
        assert_eq!(
            PluginResponse::from_jsonl(&handle_line).unwrap(),
            handle_resp
        );

        let err_resp = PluginResponse::err("req-3", PluginErrorCode::Timeout, "exceeded 5000ms");
        let err_line = err_resp.to_jsonl().expect("encodes error resp");
        assert_eq!(PluginResponse::from_jsonl(&err_line).unwrap(), err_resp);
    }

    #[test]
    fn jsonl_rejects_multiline_and_unsupported_protocol() {
        let err = PluginRequest::from_jsonl(
            "{\"protocol_version\":1,\"request_id\":\"1\",\"op\":\"describe\"}\n{\"extra\":1}",
        )
        .unwrap_err();
        assert_eq!(err.code, PluginErrorCode::InvalidJsonl);

        let err = PluginResponse::from_jsonl(
            "{\"protocol_version\":99,\"request_id\":\"1\",\"ok\":true}",
        )
        .unwrap_err();
        assert_eq!(err.code, PluginErrorCode::UnsupportedProtocol);
    }

    #[test]
    fn error_codes_are_stable() {
        assert_eq!(PluginErrorCode::Timeout.as_str(), "timeout");
        assert_eq!(
            PluginErrorCode::OutputLimitExceeded.as_str(),
            "output_limit_exceeded"
        );
        assert_eq!(PluginErrorCode::InvalidJsonl.as_str(), "invalid_jsonl");
        assert_eq!(
            PluginErrorCode::UnsupportedProtocol.as_str(),
            "unsupported_protocol"
        );
        assert_eq!(PluginErrorCode::NonZeroExit.as_str(), "non_zero_exit");
        assert_eq!(PluginErrorCode::DigestMismatch.as_str(), "digest_mismatch");
        assert_eq!(PluginErrorCode::Disabled.as_str(), "disabled");
        assert_eq!(
            PluginErrorCode::ExecutionFailed.as_str(),
            "execution_failed"
        );
    }

    struct StubHost;
    impl PluginHost for StubHost {
        fn describe(&self, manifest: &PluginManifest) -> Result<DescribeResult, PluginError> {
            manifest.validate()?;
            Ok(DescribeResult {
                name: manifest.name.clone(),
                version: manifest.version.clone(),
                protocol_version: manifest.protocol_version,
                capabilities: manifest.capabilities.clone(),
                subscribed_events: manifest.subscribed_events.clone(),
            })
        }

        fn handle_event(
            &self,
            manifest: &PluginManifest,
            _event: &DomainEvent,
        ) -> Result<HandleEventResult, PluginError> {
            manifest.validate()?;
            Ok(HandleEventResult {
                handled: true,
                notes: Vec::new(),
            })
        }
    }

    #[test]
    fn plugin_host_trait_is_object_safe_and_callable() {
        let host: Box<dyn PluginHost> = Box::new(StubHost);
        let manifest =
            PluginManifest::parse_toml("name = \"eco\"\nprotocol_version = 1\n").unwrap();
        let desc = host.describe(&manifest).unwrap();
        assert_eq!(desc.name, "eco");
        let res = host.handle_event(&manifest, &sample_event()).unwrap();
        assert!(res.handled);
    }
}
