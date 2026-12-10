//! Gateway-owned local capture sanitizer and subresource egress validator.
//!
//! Adapter-declared redaction labels are never trusted. Every network or
//! console capture is validated for subresource egress compliance and scrubbed
//! locally before leaving the gateway.

use std::collections::BTreeSet;

use crate::authorization::BrowserGrant;
use crate::error::{BrowserError, BrowserResult};
use crate::origin::{Origin, OriginPolicy};

/// Result of locally sanitizing a raw capture payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SanitizedCapture {
    /// Scrubbed capture text safe to wrap in `OpaqueText`.
    pub text: String,
    /// Distinct redaction categories applied locally by the gateway.
    pub redactions: Vec<String>,
}

/// Validate that every subresource URL observed in `raw` satisfies both
/// `policy` and `grant`. Fails closed on private/loopback/metadata IPs or
/// ungranted origins.
pub fn validate_capture_egress(
    raw: &str,
    policy: &OriginPolicy,
    grant: &BrowserGrant,
) -> BrowserResult<()> {
    for url in extract_urls(raw) {
        let normalized = if let Some(rest) = url.strip_prefix("wss://") {
            format!("https://{rest}")
        } else if let Some(rest) = url.strip_prefix("ws://") {
            format!("http://{rest}")
        } else {
            url.to_owned()
        };
        let origin = Origin::parse(&normalized)?;
        policy.validate(&origin)?;
        if !grant.allows_origin(&origin) {
            return Err(BrowserError::DeniedOrigin(origin.to_string()));
        }
    }
    Ok(())
}

/// Scrub secrets, tokens, cookies, auth headers, and PII from raw capture text.
///
/// Never trusts adapter-supplied redaction claims; returns only the categories
/// actually detected and redacted by this function.
pub fn sanitize_capture(raw: &str) -> SanitizedCapture {
    let mut redactions = BTreeSet::new();
    let step1 = redact_pem_blocks(raw, &mut redactions);
    let step2 = redact_sensitive_headers(&step1, &mut redactions);
    let step3 = redact_auth_schemes(&step2, &mut redactions);
    let step4 = redact_jwts(&step3, &mut redactions);
    let step5 = redact_known_prefixes(&step4, &mut redactions);
    let step6 = redact_query_secrets(&step5, &mut redactions);
    let step7 = redact_json_secret_fields(&step6, &mut redactions);
    let step8 = redact_pii(&step7, &mut redactions);
    SanitizedCapture {
        text: step8,
        redactions: redactions.into_iter().collect(),
    }
}

fn extract_urls(raw: &str) -> Vec<&str> {
    let mut urls = Vec::new();
    let lower = raw.to_ascii_lowercase();
    let mut cursor = 0;
    while cursor < lower.len() {
        let rest = &lower[cursor..];
        let next = ["https://", "http://", "wss://", "ws://"]
            .into_iter()
            .filter_map(|scheme| rest.find(scheme))
            .min();
        let Some(offset) = next else {
            break;
        };
        let start = cursor + offset;
        let end = raw[start..]
            .find(|ch: char| {
                ch.is_whitespace() || matches!(ch, '"' | '\'' | '<' | '>' | ')' | ']' | ',' | ';')
            })
            .map_or(raw.len(), |pos| start + pos);
        urls.push(&raw[start..end]);
        cursor = end.max(start + 1);
    }
    urls
}

fn redact_pem_blocks(input: &str, redactions: &mut BTreeSet<String>) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("-----BEGIN ") {
        out.push_str(&rest[..start]);
        if let Some(end_rel) = rest[start..].find("-----END ") {
            let after_end = start + end_rel;
            let tail = rest[after_end..]
                .find("-----")
                .map_or(rest.len(), |pos| after_end + pos + 5);
            let close_line = rest[tail..]
                .find("-----")
                .map_or(tail, |pos| tail + pos + 5);
            out.push_str("[REDACTED:private_key]");
            redactions.insert("private_key".to_owned());
            rest = &rest[close_line..];
        } else {
            out.push_str("[REDACTED:private_key]");
            redactions.insert("private_key".to_owned());
            rest = "";
        }
    }
    out.push_str(rest);
    out
}

fn redact_sensitive_headers(input: &str, redactions: &mut BTreeSet<String>) -> String {
    let mut out = String::with_capacity(input.len());
    let mut first = true;
    for line in input.split('\n') {
        if !first {
            out.push('\n');
        }
        first = false;
        let trimmed_cr = line.strip_suffix('\r');
        let content = trimmed_cr.unwrap_or(line);
        let lower = content.to_ascii_lowercase();
        let redacted_line = if let Some(colon) = content.find(':') {
            let header = lower[..colon].trim();
            let category = match header {
                "authorization" | "proxy-authorization" => Some("auth_header"),
                "cookie" | "set-cookie" => Some("cookie"),
                "x-api-key" | "x-auth-token" | "x-access-token" => Some("api_key"),
                "x-csrf-token" | "x-xsrf-token" | "x-session-id" => Some("session_token"),
                _ => None,
            };
            if let Some(kind) = category {
                redactions.insert(kind.to_owned());
                Some(format!("{}: [REDACTED:{kind}]", &content[..colon]))
            } else {
                None
            }
        } else {
            None
        };
        match redacted_line {
            Some(replaced) => out.push_str(&replaced),
            None => out.push_str(content),
        }
        if trimmed_cr.is_some() {
            out.push('\r');
        }
    }
    out
}

fn redact_auth_schemes(input: &str, redactions: &mut BTreeSet<String>) -> String {
    let mut current = input.to_owned();
    for (scheme, kind) in [("bearer ", "bearer_token"), ("basic ", "basic_auth")] {
        let mut out = String::with_capacity(current.len());
        let lower = current.to_ascii_lowercase();
        let mut cursor = 0;
        while let Some(offset) = lower[cursor..].find(scheme) {
            let start = cursor + offset;
            // Require word boundary before scheme name.
            let boundary_ok = start == 0 || !current.as_bytes()[start - 1].is_ascii_alphanumeric();
            let token_start = start + scheme.len();
            if !boundary_ok {
                out.push_str(&current[cursor..token_start]);
                cursor = token_start;
                continue;
            }
            out.push_str(&current[cursor..token_start]);
            if current[token_start..].starts_with("[REDACTED:") {
                cursor = token_start;
                continue;
            }
            let token_end = current[token_start..]
                .find(|ch: char| {
                    ch.is_whitespace() || matches!(ch, '"' | '\'' | ';' | ',' | ')' | '}')
                })
                .map_or(current.len(), |pos| token_start + pos);
            if token_end > token_start {
                out.push_str(&format!("[REDACTED:{kind}]"));
                redactions.insert(kind.to_owned());
                cursor = token_end;
            } else {
                cursor = token_start;
            }
        }
        out.push_str(&current[cursor..]);
        current = out;
    }
    current
}

fn redact_jwts(input: &str, redactions: &mut BTreeSet<String>) -> String {
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0;
    while let Some(offset) = input[cursor..].find("eyJ") {
        let start = cursor + offset;
        let end = input[start..]
            .find(|ch: char| !is_jwt_char(ch))
            .map_or(input.len(), |pos| start + pos);
        let candidate = &input[start..end];
        let mut parts = candidate.split('.');
        let is_jwt = matches!(
            (parts.next(), parts.next(), parts.next(), parts.next()),
            (Some(a), Some(b), Some(c), None)
                if a.len() >= 8 && b.len() >= 8 && c.len() >= 8
        );
        out.push_str(&input[cursor..start]);
        if is_jwt {
            out.push_str("[REDACTED:jwt]");
            redactions.insert("jwt".to_owned());
        } else {
            out.push_str(candidate);
        }
        cursor = end;
    }
    out.push_str(&input[cursor..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_capture_strips_tokens_cookies_headers_and_pii() {
        let raw = "\
GET https://example.com/api?token=supersecret123&ok=1\n\
Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.abc123def456\n\
Cookie: session=abc; csrftoken=xyz\n\
X-API-Key: sk-proj1234567890abcdef\n\
{\"access_token\": \"ghp_1234567890abcdefghij1234567890\", \"email\": \"alice@example.com\", \"ssn\": \"123-45-6789\"}\n\
-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEA\n-----END RSA PRIVATE KEY-----";
        let sanitized = sanitize_capture(raw);
        assert!(!sanitized.text.contains("supersecret123"));
        assert!(!sanitized.text.contains("eyJhbGciOiJIUzI1NiJ9"));
        assert!(!sanitized.text.contains("csrftoken=xyz"));
        assert!(!sanitized.text.contains("sk-proj1234567890abcdef"));
        assert!(
            !sanitized
                .text
                .contains("ghp_1234567890abcdefghij1234567890")
        );
        assert!(!sanitized.text.contains("alice@example.com"));
        assert!(!sanitized.text.contains("123-45-6789"));
        assert!(!sanitized.text.contains("MIIEowIBAAKCAQEA"));
        assert!(sanitized.redactions.contains(&"auth_header".to_owned()));
        assert!(sanitized.redactions.contains(&"cookie".to_owned()));
        assert!(sanitized.redactions.contains(&"api_key".to_owned()));
        assert!(sanitized.redactions.contains(&"query_secret".to_owned()));
        assert!(sanitized.redactions.contains(&"pii_email".to_owned()));
        assert!(sanitized.redactions.contains(&"pii_ssn".to_owned()));
        assert!(sanitized.redactions.contains(&"private_key".to_owned()));
    }

    #[test]
    fn validate_capture_egress_rejects_private_and_ungranted_subresources() {
        let policy = OriginPolicy::public_web();
        let grant =
            BrowserGrant::empty().allow_origin(Origin::parse("https://example.com").unwrap());
        assert!(
            validate_capture_egress("GET https://example.com/app.js 200", &policy, &grant).is_ok()
        );
        assert!(
            validate_capture_egress(
                "GET http://169.254.169.254/latest/meta-data",
                &policy,
                &grant
            )
            .is_err()
        );
        assert!(
            validate_capture_egress("GET http://127.0.0.1:8080/internal", &policy, &grant).is_err()
        );
        assert!(
            validate_capture_egress("GET https://evil.example/steal", &policy, &grant).is_err()
        );
    }
}

fn is_jwt_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.')
}

fn redact_known_prefixes(input: &str, redactions: &mut BTreeSet<String>) -> String {
    const PREFIXES: [&str; 11] = [
        "sk-", "pk_live_", "pk_test_", "ghp_", "gho_", "ghu_", "ghs_", "AKIA", "xoxb-", "xoxp-",
        "xoxa-",
    ];
    let mut current = input.to_owned();
    for prefix in PREFIXES {
        let mut out = String::with_capacity(current.len());
        let mut cursor = 0;
        while let Some(offset) = current[cursor..].find(prefix) {
            let start = cursor + offset;
            let boundary_ok = start == 0 || !current.as_bytes()[start - 1].is_ascii_alphanumeric();
            let end = current[start..]
                .find(|ch: char| !(ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_')))
                .map_or(current.len(), |pos| start + pos);
            let token_len = end - start;
            if boundary_ok && token_len >= prefix.len() + 12 {
                out.push_str(&current[cursor..start]);
                out.push_str("[REDACTED:api_key]");
                redactions.insert("api_key".to_owned());
                cursor = end;
            } else {
                out.push_str(&current[cursor..end.max(start + prefix.len())]);
                cursor = end.max(start + prefix.len());
            }
        }
        out.push_str(&current[cursor..]);
        current = out;
    }
    current
}

fn redact_query_secrets(input: &str, redactions: &mut BTreeSet<String>) -> String {
    const KEYS: [&str; 14] = [
        "access_token=",
        "refresh_token=",
        "id_token=",
        "client_secret=",
        "api_key=",
        "apikey=",
        "session_id=",
        "session=",
        "password=",
        "passwd=",
        "secret=",
        "token=",
        "auth=",
        "sig=",
    ];
    let mut current = input.to_owned();
    for key in KEYS {
        let mut out = String::with_capacity(current.len());
        let lower = current.to_ascii_lowercase();
        let mut cursor = 0;
        while let Some(offset) = lower[cursor..].find(key) {
            let start = cursor + offset;
            let boundary_ok = start == 0
                || matches!(
                    current.as_bytes()[start - 1],
                    b'?' | b'&' | b';' | b' ' | b'\t' | b'\n'
                );
            let val_start = start + key.len();
            if !boundary_ok || current[val_start..].starts_with("[REDACTED:") {
                out.push_str(&current[cursor..val_start]);
                cursor = val_start;
                continue;
            }
            let val_end = current[val_start..]
                .find(|ch: char| {
                    ch.is_whitespace() || matches!(ch, '&' | '"' | '\'' | '#' | '<' | '>')
                })
                .map_or(current.len(), |pos| val_start + pos);
            out.push_str(&current[cursor..val_start]);
            if val_end > val_start {
                out.push_str("[REDACTED:query_secret]");
                redactions.insert("query_secret".to_owned());
            }
            cursor = val_end;
        }
        out.push_str(&current[cursor..]);
        current = out;
    }
    current
}

fn redact_json_secret_fields(input: &str, redactions: &mut BTreeSet<String>) -> String {
    const FIELDS: [&str; 12] = [
        "password",
        "passwd",
        "secret",
        "client_secret",
        "access_token",
        "refresh_token",
        "id_token",
        "api_key",
        "apikey",
        "token",
        "cookie",
        "authorization",
    ];
    let mut current = input.to_owned();
    for field in FIELDS {
        let pattern = format!("\"{field}\"");
        let mut out = String::with_capacity(current.len());
        let lower = current.to_ascii_lowercase();
        let mut cursor = 0;
        while let Some(offset) = lower[cursor..].find(&pattern) {
            let start = cursor + offset;
            let after_key = start + pattern.len();
            let rest = &current[after_key..];
            let trimmed = rest.trim_start_matches([' ', '\t']);
            let ws_len = rest.len() - trimmed.len();
            if let Some(after_colon) = trimmed.strip_prefix(':') {
                let after_colon_trimmed = after_colon.trim_start_matches([' ', '\t']);
                let ws2_len = after_colon.len() - after_colon_trimmed.len();
                let val_quote_start = after_key + ws_len + 1 + ws2_len;
                if after_colon_trimmed.starts_with('"') {
                    let val_start = val_quote_start + 1;
                    if let Some(val_end_rel) = current[val_start..].find('"') {
                        let val_end = val_start + val_end_rel;
                        out.push_str(&current[cursor..val_start]);
                        if current[val_start..val_end].starts_with("[REDACTED:") {
                            out.push_str(&current[val_start..val_end]);
                        } else {
                            out.push_str("[REDACTED:secret]");
                            redactions.insert("secret".to_owned());
                        }
                        cursor = val_end;
                        continue;
                    }
                }
            }
            out.push_str(&current[cursor..after_key]);
            cursor = after_key;
        }
        out.push_str(&current[cursor..]);
        current = out;
    }
    current
}

fn redact_pii(input: &str, redactions: &mut BTreeSet<String>) -> String {
    let emails = redact_emails(input, redactions);
    redact_ssns(&emails, redactions)
}

fn redact_emails(input: &str, redactions: &mut BTreeSet<String>) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'@' {
            let mut left = i;
            while left > cursor && is_email_local(bytes[left - 1]) {
                left -= 1;
            }
            let mut right = i + 1;
            while right < bytes.len() && is_email_domain(bytes[right]) {
                right += 1;
            }
            let local = &input[left..i];
            let domain = &input[i + 1..right];
            let valid = !local.is_empty()
                && domain.contains('.')
                && !domain.starts_with('.')
                && !domain.ends_with('.')
                && domain.rsplit('.').next().is_some_and(|tld| {
                    tld.len() >= 2 && tld.bytes().all(|b| b.is_ascii_alphabetic())
                });
            if valid {
                out.push_str(&input[cursor..left]);
                out.push_str("[REDACTED:pii_email]");
                redactions.insert("pii_email".to_owned());
                cursor = right;
                i = right;
                continue;
            }
        }
        i += 1;
    }
    out.push_str(&input[cursor..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_capture_strips_tokens_cookies_headers_and_pii() {
        let raw = "\
GET https://example.com/api?token=supersecret123&ok=1\n\
Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.abc123def456\n\
Cookie: session=abc; csrftoken=xyz\n\
X-API-Key: sk-proj1234567890abcdef\n\
{\"access_token\": \"ghp_1234567890abcdefghij1234567890\", \"email\": \"alice@example.com\", \"ssn\": \"123-45-6789\"}\n\
-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEA\n-----END RSA PRIVATE KEY-----";
        let sanitized = sanitize_capture(raw);
        assert!(!sanitized.text.contains("supersecret123"));
        assert!(!sanitized.text.contains("eyJhbGciOiJIUzI1NiJ9"));
        assert!(!sanitized.text.contains("csrftoken=xyz"));
        assert!(!sanitized.text.contains("sk-proj1234567890abcdef"));
        assert!(
            !sanitized
                .text
                .contains("ghp_1234567890abcdefghij1234567890")
        );
        assert!(!sanitized.text.contains("alice@example.com"));
        assert!(!sanitized.text.contains("123-45-6789"));
        assert!(!sanitized.text.contains("MIIEowIBAAKCAQEA"));
        assert!(sanitized.redactions.contains(&"auth_header".to_owned()));
        assert!(sanitized.redactions.contains(&"cookie".to_owned()));
        assert!(sanitized.redactions.contains(&"api_key".to_owned()));
        assert!(sanitized.redactions.contains(&"query_secret".to_owned()));
        assert!(sanitized.redactions.contains(&"pii_email".to_owned()));
        assert!(sanitized.redactions.contains(&"pii_ssn".to_owned()));
        assert!(sanitized.redactions.contains(&"private_key".to_owned()));
    }

    #[test]
    fn validate_capture_egress_rejects_private_and_ungranted_subresources() {
        let policy = OriginPolicy::public_web();
        let grant =
            BrowserGrant::empty().allow_origin(Origin::parse("https://example.com").unwrap());
        assert!(
            validate_capture_egress("GET https://example.com/app.js 200", &policy, &grant).is_ok()
        );
        assert!(
            validate_capture_egress(
                "GET http://169.254.169.254/latest/meta-data",
                &policy,
                &grant
            )
            .is_err()
        );
        assert!(
            validate_capture_egress("GET http://127.0.0.1:8080/internal", &policy, &grant).is_err()
        );
        assert!(
            validate_capture_egress("GET https://evil.example/steal", &policy, &grant).is_err()
        );
    }
}

fn is_email_local(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'%' | b'+' | b'-')
}

fn is_email_domain(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-')
}

fn redact_ssns(input: &str, redactions: &mut BTreeSet<String>) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0;
    let mut i = 0;
    while i + 11 <= bytes.len() {
        let is_ssn = bytes[i..i + 3].iter().all(u8::is_ascii_digit)
            && bytes[i + 3] == b'-'
            && bytes[i + 4..i + 6].iter().all(u8::is_ascii_digit)
            && bytes[i + 6] == b'-'
            && bytes[i + 7..i + 11].iter().all(u8::is_ascii_digit);
        let left_ok = i == 0 || !bytes[i - 1].is_ascii_digit();
        let right_ok = i + 11 == bytes.len() || !bytes[i + 11].is_ascii_digit();
        if is_ssn && left_ok && right_ok {
            out.push_str(&input[cursor..i]);
            out.push_str("[REDACTED:pii_ssn]");
            redactions.insert("pii_ssn".to_owned());
            cursor = i + 11;
            i += 11;
            continue;
        }
        i += 1;
    }
    out.push_str(&input[cursor..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_capture_strips_tokens_cookies_headers_and_pii() {
        let raw = "\
GET https://example.com/api?token=supersecret123&ok=1\n\
Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.abc123def456\n\
Cookie: session=abc; csrftoken=xyz\n\
X-API-Key: sk-proj1234567890abcdef\n\
{\"access_token\": \"ghp_1234567890abcdefghij1234567890\", \"email\": \"alice@example.com\", \"ssn\": \"123-45-6789\"}\n\
-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEA\n-----END RSA PRIVATE KEY-----";
        let sanitized = sanitize_capture(raw);
        assert!(!sanitized.text.contains("supersecret123"));
        assert!(!sanitized.text.contains("eyJhbGciOiJIUzI1NiJ9"));
        assert!(!sanitized.text.contains("csrftoken=xyz"));
        assert!(!sanitized.text.contains("sk-proj1234567890abcdef"));
        assert!(
            !sanitized
                .text
                .contains("ghp_1234567890abcdefghij1234567890")
        );
        assert!(!sanitized.text.contains("alice@example.com"));
        assert!(!sanitized.text.contains("123-45-6789"));
        assert!(!sanitized.text.contains("MIIEowIBAAKCAQEA"));
        assert!(sanitized.redactions.contains(&"auth_header".to_owned()));
        assert!(sanitized.redactions.contains(&"cookie".to_owned()));
        assert!(sanitized.redactions.contains(&"api_key".to_owned()));
        assert!(sanitized.redactions.contains(&"query_secret".to_owned()));
        assert!(sanitized.redactions.contains(&"pii_email".to_owned()));
        assert!(sanitized.redactions.contains(&"pii_ssn".to_owned()));
        assert!(sanitized.redactions.contains(&"private_key".to_owned()));
    }

    #[test]
    fn validate_capture_egress_rejects_private_and_ungranted_subresources() {
        let policy = OriginPolicy::public_web();
        let grant =
            BrowserGrant::empty().allow_origin(Origin::parse("https://example.com").unwrap());
        assert!(
            validate_capture_egress("GET https://example.com/app.js 200", &policy, &grant).is_ok()
        );
        assert!(
            validate_capture_egress(
                "GET http://169.254.169.254/latest/meta-data",
                &policy,
                &grant
            )
            .is_err()
        );
        assert!(
            validate_capture_egress("GET http://127.0.0.1:8080/internal", &policy, &grant).is_err()
        );
        assert!(
            validate_capture_egress("GET https://evil.example/steal", &policy, &grant).is_err()
        );
    }
}
