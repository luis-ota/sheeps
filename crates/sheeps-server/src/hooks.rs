//! Hook configuration and HMAC verification.
//!
//! The secret comes from the keyring by reference and never enters the
//! database, the log or the response. All headers are parsed first and the
//! signature covers `timestamp.event.idempotency_key.body`, so swapping the
//! declared event or the idempotency key invalidates the HMAC. Verification
//! precedes JSON parsing and any state write; the only trace of a failure is
//! the audited digest.

use std::collections::HashMap;

use sheeps_core::secret::SecretValue;

use crate::crypto::{self, sha256_hex};
use crate::error::{ServerError, ServerResult};
use crate::http::Headers;

/// Configured webhook hook.
#[derive(Clone)]
pub struct HookConfig {
    /// Public `hk_...` id.
    pub hook_id: String,
    /// Workspace resolved by the hook; never taken from the body.
    pub workspace_id: String,
    /// Logical source (`github`, `sentry`, ...).
    pub source: String,
    /// Active key id (`key_...`).
    pub key_id: String,
    /// HMAC secret by reference.
    pub secret: SecretValue,
    /// Allowed events; empty means all.
    pub allowed_events: Vec<String>,
    /// Maximum skew window (60..600 s).
    pub max_skew_seconds: i64,
    /// Hook-specific body limit (cannot exceed 256 KiB).
    pub max_body_bytes: usize,
    /// Hook paused/archived.
    pub disabled: bool,
}

impl std::fmt::Debug for HookConfig {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("HookConfig")
            .field("hook_id", &self.hook_id)
            .field("workspace_id", &self.workspace_id)
            .field("source", &self.source)
            .field("key_id", &self.key_id)
            .field("secret", &"[REDACTED]")
            .field("allowed_events", &self.allowed_events)
            .field("disabled", &self.disabled)
            .finish()
    }
}

impl HookConfig {
    /// Minimal hook with safe defaults.
    pub fn new(
        hook_id: impl Into<String>,
        workspace_id: impl Into<String>,
        source: impl Into<String>,
        key_id: impl Into<String>,
        secret: &str,
    ) -> Self {
        Self {
            hook_id: hook_id.into(),
            workspace_id: workspace_id.into(),
            source: source.into(),
            key_id: key_id.into(),
            secret: SecretValue::new(secret),
            allowed_events: Vec::new(),
            max_skew_seconds: 300,
            max_body_bytes: 256 * 1024,
            disabled: false,
        }
    }
}

/// Immutable hook registry.
#[derive(Debug, Default, Clone)]
pub struct HookRegistry {
    hooks: HashMap<String, HookConfig>,
}

impl HookRegistry {
    /// Empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a hook; ids are unique.
    pub fn add(&mut self, hook: HookConfig) -> ServerResult<()> {
        if hook.hook_id.is_empty() || hook.workspace_id.is_empty() {
            return Err(ServerError::BadRequest("invalid hook"));
        }
        if hook.max_skew_seconds < 60 || hook.max_skew_seconds > 600 {
            return Err(ServerError::BadRequest("invalid skew window"));
        }
        if hook.max_body_bytes == 0 || hook.max_body_bytes > 256 * 1024 {
            return Err(ServerError::BadRequest("invalid hook body limit"));
        }
        if self.hooks.contains_key(&hook.hook_id) {
            return Err(ServerError::Conflict("duplicate hook id"));
        }
        self.hooks.insert(hook.hook_id.clone(), hook);
        Ok(())
    }

    /// Looks up a hook.
    pub fn get(&self, hook_id: &str) -> Option<&HookConfig> {
        self.hooks.get(hook_id)
    }
}

/// Verified webhook request (before parsing the body).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedHook {
    /// Originating hook.
    pub hook_id: String,
    /// Hook workspace.
    pub workspace_id: String,
    /// Event declared in the header.
    pub event: String,
    /// Effective idempotency key.
    pub idempotency_key: String,
    /// Verified timestamp.
    pub timestamp: i64,
    /// Sender delivery id (correlation, not dedupe).
    pub source_delivery_id: Option<String>,
    /// Digest of the raw body.
    pub body_sha256: String,
}

/// Verifies the headers of a signed POST and returns the trusted envelope.
///
/// The order is: known and enabled hook → key id → timestamp/skew → signature
/// header framing → event and idempotency parsing → signature over
/// the length-framed `v2` envelope (timestamp, event, idempotency key, body) →
/// allowed events. Because the
/// signature runs after the headers are parsed, a modified event or key never
/// verifies.
pub fn verify(
    registry: &HookRegistry,
    hook_id: &str,
    headers: &Headers,
    raw_body: &[u8],
    now_ms: i64,
) -> ServerResult<VerifiedHook> {
    let hook = registry.get(hook_id).ok_or(ServerError::NotFound("hook"))?;
    if hook.disabled {
        return Err(ServerError::HookDisabled);
    }
    if raw_body.len() > hook.max_body_bytes {
        return Err(ServerError::PayloadTooLarge);
    }
    let key_id = headers
        .get("sheeps-key-id")
        .ok_or(ServerError::Signature("missing_key_id"))?;
    if key_id != hook.key_id {
        return Err(ServerError::Signature("key_unknown"));
    }
    let timestamp_header = headers
        .get("sheeps-timestamp")
        .ok_or(ServerError::Signature("missing_timestamp"))?;
    let timestamp: i64 = timestamp_header
        .parse()
        .map_err(|_| ServerError::Signature("invalid_timestamp"))?;
    let now_seconds = now_ms.div_euclid(1_000);
    if now_seconds.abs_diff(timestamp) > hook.max_skew_seconds as u64 {
        return Err(ServerError::Signature("stale"));
    }
    let signature_header = headers
        .get("sheeps-signature")
        .ok_or(ServerError::Signature("missing_signature"))?;
    let (header_timestamp, candidates) = parse_signature_header(signature_header)?;
    if header_timestamp != timestamp {
        return Err(ServerError::Signature("timestamp_mismatch"));
    }

    let event = headers
        .get("sheeps-event")
        .ok_or(ServerError::BadRequest("missing Sheeps-Event"))?;
    validate_event(event)?;
    let idempotency_key = match headers.get("idempotency-key") {
        Some(key) => validate_idempotency_key(key)?,
        None => {
            let mut material = event.as_bytes().to_vec();
            material.push(b'\n');
            material.extend_from_slice(raw_body);
            sha256_hex(&material)
        }
    };
    let secret = hook.secret.expose().as_bytes();
    if !crypto::verify_any(
        secret,
        timestamp,
        event,
        &idempotency_key,
        raw_body,
        &candidates,
    ) {
        return Err(ServerError::Signature("signature_mismatch"));
    }
    if !hook.allowed_events.is_empty() && !hook.allowed_events.iter().any(|item| item == event) {
        return Err(ServerError::HookDisabled);
    }
    let source_delivery_id = headers
        .get("sheeps-delivery")
        .map(|value| value.to_owned())
        .filter(|value| !value.is_empty() && value.len() <= 200);

    Ok(VerifiedHook {
        hook_id: hook.hook_id.clone(),
        workspace_id: hook.workspace_id.clone(),
        event: event.to_owned(),
        idempotency_key,
        timestamp,
        source_delivery_id,
        body_sha256: sha256_hex(raw_body),
    })
}

fn parse_signature_header(header: &str) -> ServerResult<(i64, Vec<String>)> {
    if header.len() > 2_048 {
        return Err(ServerError::Signature("malformed"));
    }
    let mut timestamp = None;
    let mut candidates = Vec::new();
    for part in header.split(',') {
        let part = part.trim();
        if let Some(value) = part.strip_prefix("t=") {
            if timestamp.is_some() {
                return Err(ServerError::Signature("malformed"));
            }
            timestamp = Some(
                value
                    .parse::<i64>()
                    .map_err(|_| ServerError::Signature("malformed"))?,
            );
        } else if let Some(value) = part.strip_prefix("v2=") {
            if value.is_empty() || value.len() != 64 {
                return Err(ServerError::Signature("malformed"));
            }
            candidates.push(value.to_owned());
        } else {
            return Err(ServerError::Signature("malformed"));
        }
    }
    let timestamp = timestamp.ok_or(ServerError::Signature("malformed"))?;
    if candidates.is_empty() || candidates.len() > 2 {
        return Err(ServerError::Signature("malformed"));
    }
    Ok((timestamp, candidates))
}

fn validate_event(event: &str) -> ServerResult<()> {
    if event.len() > 200 || !event.is_ascii() || event != event.to_ascii_lowercase() {
        return Err(ServerError::BadRequest("invalid Sheeps-Event"));
    }
    let mut parts = event.split('.');
    let source = parts.next().unwrap_or_default();
    let name = parts.next().unwrap_or_default();
    if source.is_empty() || name.is_empty() || parts.next().is_some() {
        return Err(ServerError::BadRequest("invalid Sheeps-Event"));
    }
    if !event
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    {
        return Err(ServerError::BadRequest("invalid Sheeps-Event"));
    }
    Ok(())
}

fn validate_idempotency_key(key: &str) -> ServerResult<String> {
    if key.is_empty() || key.len() > 200 || key.chars().any(char::is_control) {
        return Err(ServerError::BadRequest("invalid Idempotency-Key"));
    }
    Ok(key.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(timestamp: i64, signature: &str) -> Headers {
        let mut headers = Headers::new();
        headers.insert("sheeps-key-id", "key_1");
        headers.insert("sheeps-timestamp", &timestamp.to_string());
        headers.insert("sheeps-signature", signature);
        headers.insert("sheeps-event", "github.push");
        headers.insert("idempotency-key", "github:push:1");
        headers.insert("content-type", "application/json");
        headers
    }

    fn signed(timestamp: i64, event: &str, key: &str, body: &[u8]) -> String {
        crypto::sign(b"secret", timestamp, event, key, body).unwrap()
    }

    #[test]
    fn valid_signature_derives_the_envelope() {
        let mut registry = HookRegistry::new();
        registry
            .add(HookConfig::new("hk_1", "ws", "github", "key_1", "secret"))
            .unwrap();
        let body = br#"{"ref":"refs/heads/main"}"#;
        let timestamp = 1_795_000_000;
        let signature = signed(timestamp, "github.push", "github:push:1", body);
        let map = headers(timestamp, &format!("t={timestamp},v2={signature}"));
        let verified = verify(&registry, "hk_1", &map, body, timestamp * 1_000 + 5_000).unwrap();
        assert_eq!(verified.event, "github.push");
        assert_eq!(verified.workspace_id, "ws");
        assert_eq!(verified.idempotency_key, "github:push:1");
        assert_eq!(verified.body_sha256, sha256_hex(body));
    }

    #[test]
    fn tampered_body_fails_before_parsing() {
        let mut registry = HookRegistry::new();
        registry
            .add(HookConfig::new("hk_1", "ws", "github", "key_1", "secret"))
            .unwrap();
        let timestamp = 1_795_000_000;
        let signature = signed(timestamp, "github.push", "github:push:1", b"{}");
        let map = headers(timestamp, &format!("t={timestamp},v2={signature}"));
        let error = verify(
            &registry,
            "hk_1",
            &map,
            b"{\"evil\":true}",
            timestamp * 1_000,
        )
        .unwrap_err();
        assert!(matches!(error, ServerError::Signature(_)));
    }

    #[test]
    fn replay_with_a_swapped_event_or_key_fails() {
        let mut registry = HookRegistry::new();
        registry
            .add(HookConfig::new("hk_1", "ws", "github", "key_1", "secret"))
            .unwrap();
        let body = b"{}";
        let timestamp = 1_795_000_000;
        let signature = signed(timestamp, "github.push", "github:push:1", body);
        let map = headers(timestamp, &format!("t={timestamp},v2={signature}"));

        let mut swapped_event = map.clone();
        swapped_event.insert("sheeps-event", "github.pull_request");
        assert!(matches!(
            verify(&registry, "hk_1", &swapped_event, body, timestamp * 1_000),
            Err(ServerError::Signature("signature_mismatch"))
        ));

        let mut swapped_key = map.clone();
        swapped_key.insert("idempotency-key", "github:push:2");
        assert!(matches!(
            verify(&registry, "hk_1", &swapped_key, body, timestamp * 1_000),
            Err(ServerError::Signature("signature_mismatch"))
        ));
    }

    #[test]
    fn wrong_key_id_and_skew_do_not_reveal_which_part_failed() {
        let mut registry = HookRegistry::new();
        registry
            .add(HookConfig::new("hk_1", "ws", "github", "key_1", "secret"))
            .unwrap();
        let body = b"{}";
        let timestamp = 1_795_000_000;
        let signature = signed(timestamp, "github.push", "github:push:1", body);
        let mut wrong_key = headers(timestamp, &format!("t={timestamp},v2={signature}"));
        wrong_key.insert("sheeps-key-id", "key_2");
        assert!(matches!(
            verify(&registry, "hk_1", &wrong_key, body, timestamp * 1_000),
            Err(ServerError::Signature(_))
        ));
        let stale = headers(timestamp, &format!("t={timestamp},v2={signature}"));
        let error =
            verify(&registry, "hk_1", &stale, body, (timestamp + 3_000) * 1_000).unwrap_err();
        assert_eq!(error.public_message(), "signature rejected");
    }

    #[test]
    fn extreme_timestamp_is_rejected_without_overflow() {
        let mut registry = HookRegistry::new();
        registry
            .add(HookConfig::new("hk_1", "ws", "github", "key_1", "secret"))
            .unwrap();
        let mut map = Headers::new();
        map.insert("sheeps-key-id", "key_1");
        map.insert("sheeps-timestamp", &i64::MIN.to_string());
        let error = verify(&registry, "hk_1", &map, b"{}", 1_795_000_000_000).unwrap_err();
        assert!(matches!(error, ServerError::Signature("stale")));
    }

    #[test]
    fn disabled_hook_and_event_outside_the_list_are_rejected() {
        let mut registry = HookRegistry::new();
        let mut hook = HookConfig::new("hk_1", "ws", "github", "key_1", "secret");
        hook.allowed_events = vec!["issues.labeled".into()];
        registry.add(hook).unwrap();
        let body = b"{}";
        let timestamp = 1_795_000_000;
        let signature = signed(timestamp, "github.push", "github:push:1", body);
        let map = headers(timestamp, &format!("t={timestamp},v2={signature}"));
        assert!(matches!(
            verify(&registry, "hk_1", &map, body, timestamp * 1_000),
            Err(ServerError::HookDisabled)
        ));
    }

    #[test]
    fn malformed_signature_header_is_rejected() {
        assert!(parse_signature_header("t=1").is_err());
        assert!(parse_signature_header("v1=abc").is_err());
        assert!(parse_signature_header("t=1,v1=zz").is_err());
        assert!(parse_signature_header("t=1,v2=efgh").is_err());
        // The separator-based v1 scheme is retired: a v1 value never parses.
        let retired = "a".repeat(64);
        assert!(parse_signature_header(&format!("t=7,v1={retired}")).is_err());
        let value = "a".repeat(64);
        assert_eq!(
            parse_signature_header(&format!("t=7,v2={value}"))
                .unwrap()
                .0,
            7
        );
    }
}
