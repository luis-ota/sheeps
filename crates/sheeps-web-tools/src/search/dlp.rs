//! Search egress normalization and DLP screening.

use std::sync::OnceLock;

use regex::Regex;
use unicode_normalization::UnicodeNormalization;

use crate::error::{ToolError, ToolResult};

/// Categories detected by DLP. Matched values are never retained.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DlpReport {
    /// Blocking categories.
    pub categories: Vec<&'static str>,
    /// Whether the text must be denied.
    pub blocked: bool,
}

impl DlpReport {
    /// Whether screening found a secret.
    pub fn has_secret(&self) -> bool {
        self.categories.iter().any(|category| {
            matches!(
                *category,
                "secret" | "jwt" | "bearer" | "pem" | "secret_uri" | "entropy"
            )
        })
    }

    /// Whether screening found personal data.
    pub fn has_pii(&self) -> bool {
        self.categories.iter().any(|category| {
            matches!(
                *category,
                "email" | "phone" | "cpf_cnpj" | "card" | "internal_host" | "workspace_path"
            )
        })
    }
}

/// Whether a character is a Unicode format character (`Cf`), including
/// zero-width joiners/spaces and bidi overrides. These are invisible vehicles
/// for splitting a credential so that a raw-byte regex misses it.
pub fn is_format_char(character: char) -> bool {
    matches!(character,
        '\u{00ad}'
        | '\u{0600}'..='\u{0605}'
        | '\u{061c}'
        | '\u{06dd}'
        | '\u{070f}'
        | '\u{08e2}'
        | '\u{180e}'
        | '\u{200b}'..='\u{200f}'
        | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{2064}'
        | '\u{2066}'..='\u{206f}'
        | '\u{feff}'
        | '\u{fff9}'..='\u{fffb}'
        | '\u{110bd}'
        | '\u{110cd}'
        | '\u{13430}'..='\u{1343f}'
        | '\u{1bca0}'..='\u{1bca3}'
        | '\u{1d173}'..='\u{1d17a}'
        | '\u{e0001}'
        | '\u{e0020}'..='\u{e007f}'
    )
}

/// Strip invisible format characters, then NFC-normalize. Every egress field
/// is screened against this form, never against raw model bytes.
pub fn normalize_egress(raw: &str) -> String {
    raw.chars()
        .filter(|character| !is_format_char(*character))
        .nfc()
        .collect()
}

/// NFC-normalize and collapse whitespace without changing the query's meaning.
pub fn normalize_query(raw: &str) -> ToolResult<String> {
    let normalized = normalize_egress(raw);
    let normalized = normalized.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.is_empty() {
        return Err(ToolError::InvalidRequest("query"));
    }
    if normalized.chars().count() > 512 {
        return Err(ToolError::InvalidRequest("query_length"));
    }
    Ok(normalized)
}

/// Normalize an optional objective under its own cap.
pub fn normalize_objective(raw: Option<&str>) -> ToolResult<Option<String>> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let normalized = normalize_egress(raw);
    let normalized = normalized.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.is_empty() || normalized.chars().count() > 512 {
        return Err(ToolError::InvalidRequest("objective"));
    }
    Ok(Some(normalized))
}

/// Screen text before it leaves the search cell. The input is re-normalized
/// first: a `sk-\u{200b}token` must be seen as the credential it is.
pub fn screen(text: &str) -> DlpReport {
    // Re-screening after normalization is the security boundary. No category
    // ever retains the matched value.
    let normalized = normalize_egress(text);
    let mut categories = Vec::new();
    let lower = normalized.to_ascii_lowercase();

    if lower.contains("exa_api_key") || lower.contains("secret://") {
        categories.push("secret_uri");
    }
    if secret_patterns()
        .iter()
        .any(|pattern| pattern.is_match(&normalized))
    {
        categories.push("secret");
    }
    if jwt().is_match(&normalized) {
        categories.push("jwt");
    }
    if bearer().is_match(&normalized) {
        categories.push("bearer");
    }
    if pem().is_match(&normalized) {
        categories.push("pem");
    }
    if email().is_match(&normalized) {
        categories.push("email");
    }
    if phone().is_match(&normalized) {
        categories.push("phone");
    }
    if cpf_cnpj().is_match(&normalized) {
        categories.push("cpf_cnpj");
    }
    if has_card(&normalized) {
        categories.push("card");
    }
    if internal_host().is_match(&lower) {
        categories.push("internal_host");
    }
    if workspace_path().is_match(&normalized) {
        categories.push("workspace_path");
    }
    if has_high_entropy_token(&normalized) {
        categories.push("entropy");
    }

    categories.sort_unstable();
    categories.dedup();
    DlpReport {
        blocked: !categories.is_empty(),
        categories,
    }
}

/// Screen query and objective together, returning the union of categories.
pub fn screen_query(query: &str, objective: Option<&str>) -> ToolResult<DlpReport> {
    let mut report = screen(query);
    if let Some(objective) = objective {
        let objective_report = screen(objective);
        report.categories.extend(objective_report.categories);
        report.categories.sort_unstable();
        report.categories.dedup();
        report.blocked = !report.categories.is_empty();
    }
    if report.has_secret() {
        return Err(ToolError::SecretInQuery);
    }
    if report.has_pii() {
        return Err(ToolError::PiiInQuery);
    }
    Ok(report)
}

/// Screen a single egress field outside the query text (domain, prompt, or
/// schema value). Blocking categories map to credential/PII egress errors so
/// no screened value is ever sent to the provider.
pub fn screen_egress(text: &str) -> ToolResult<()> {
    let report = screen(text);
    if report.has_secret() {
        return Err(ToolError::SecretInEgress);
    }
    if report.has_pii() {
        return Err(ToolError::PiiInEgress);
    }
    Ok(())
}

/// Recursively screen every string value and key in a JSON value. Used for
/// deep-search `output_schema`, whose nested properties are attacker-supplied.
pub fn screen_json(value: &serde_json::Value) -> ToolResult<()> {
    match value {
        serde_json::Value::String(text) => screen_egress(text),
        serde_json::Value::Array(values) => {
            for item in values {
                screen_json(item)?;
            }
            Ok(())
        }
        serde_json::Value::Object(object) => {
            for (key, item) in object {
                screen_egress(key)?;
                screen_json(item)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn secret_patterns() -> &'static Vec<Regex> {
    static PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        [
            r"\bsk-[A-Za-z0-9_-]{8,}",
            r"\bghp_[A-Za-z0-9]{20,}",
            r"\bAKIA[0-9A-Z]{16}\b",
            r"\b(?:sk|rk|pk)_(?:live|test)_[A-Za-z0-9]{16,}\b",
            r"\bxox[baprs]-[A-Za-z0-9-]{10,}\b",
            r"\bxapp-1-[A-Za-z0-9-]{20,}\b",
            r"https://hooks\.slack\.com/services/[A-Za-z0-9/_-]{10,}",
        ]
        .into_iter()
        .map(|raw| Regex::new(raw).expect("static DLP regex"))
        .collect()
    })
}

fn jwt() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(r"\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\b")
            .expect("static JWT regex")
    })
}

fn bearer() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(r"(?i)\bbearer\s+[A-Za-z0-9._~+/-]{8,}=*").expect("static bearer regex")
    })
}

fn pem() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(r"-----BEGIN [A-Z ]*PRIVATE KEY-----").expect("static PEM regex")
    })
}

fn email() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(r"(?i)\b[A-Z0-9._%+-]+@[A-Z0-9.-]+\.[A-Z]{2,}\b").expect("static email regex")
    })
}

fn phone() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    // At least ten digits, with optional country prefix and single separators.
    // Short dates and version numbers must not be reported as personal data.
    PATTERN.get_or_init(|| {
        Regex::new(r"\b(?:\+\d{1,3}[ .-]?)?\d(?:[ .-]?\d){9,14}\b").expect("static phone regex")
    })
}

fn cpf_cnpj() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(
            r"\b(?:\d{3}\.\d{3}\.\d{3}-\d{2}|\d{11}|\d{2}\.\d{3}\.\d{3}/\d{4}-\d{2}|\d{14})\b",
        )
        .expect("static CPF/CNPJ regex")
    })
}

fn card() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN
        .get_or_init(|| Regex::new(r"\b[0-9](?:[ -]?[0-9]){12,18}\b").expect("static card regex"))
}

/// Luhn check keeps long non-card identifiers out of the PII category.
fn has_card(text: &str) -> bool {
    card()
        .find_iter(text)
        .any(|candidate| luhn_valid(&candidate.as_str().replace([' ', '-'], "")))
}

fn luhn_valid(digits: &str) -> bool {
    if !(13..=19).contains(&digits.len()) || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    let mut sum = 0_u32;
    for (index, byte) in digits.bytes().rev().enumerate() {
        let mut digit = u32::from(byte - b'0');
        if index % 2 == 1 {
            digit *= 2;
            if digit > 9 {
                digit -= 9;
            }
        }
        sum += digit;
    }
    sum % 10 == 0
}

/// Flag high-entropy alphanumeric tokens while leaving ordinary prose alone.
fn has_high_entropy_token(text: &str) -> bool {
    text.split(|character: char| {
        !(character.is_ascii_alphanumeric() || matches!(character, '_' | '-' | '+'))
    })
    .filter(|token| (24..=256).contains(&token.len()))
    .any(|token| {
        let has_digit = token.bytes().any(|byte| byte.is_ascii_digit());
        let has_alpha = token.bytes().any(|byte| byte.is_ascii_alphabetic());
        has_digit && has_alpha && shannon_entropy(&token.to_ascii_lowercase()) > 4.3
    })
}

fn shannon_entropy(value: &str) -> f64 {
    let mut counts = [0_u32; 36];
    let mut total = 0_u32;
    for byte in value.bytes() {
        let index = if byte.is_ascii_digit() {
            26 + (byte - b'0') as usize
        } else if byte.is_ascii_lowercase() {
            (byte - b'a') as usize
        } else {
            continue;
        };
        counts[index] += 1;
        total += 1;
    }
    if total == 0 {
        return 0.0;
    }
    let mut entropy = 0.0;
    for count in counts {
        if count > 0 {
            let probability = count as f64 / total as f64;
            entropy -= probability * probability.log2();
        }
    }
    entropy
}

fn internal_host() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(r"(?:https?://)?(?:[a-z0-9-]+\.)*(?:internal|local|localhost)(?::\d+)?(?:/|$)|\b(?:10\.\d{1,3}\.\d{1,3}\.\d{1,3}|127\.\d{1,3}\.\d{1,3}\.\d{1,3}|169\.254\.\d{1,3}\.\d{1,3}|192\.168\.\d{1,3}\.\d{1,3})\b")
            .expect("static internal-host regex")
    })
}

fn workspace_path() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(r"(?:^|\s)(?:/home/|/Users/|/workspace/|/workspaces/|[A-Za-z]:\\)")
            .expect("static workspace-path regex")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalization_is_nfc_and_bounded() {
        assert_eq!(normalize_query("  e\u{301}   query  ").unwrap(), "é query");
        assert!(normalize_query("   ").is_err());
        assert!(normalize_query(&"x".repeat(513)).is_err());
    }

    #[test]
    fn secrets_and_pii_are_blocked_without_values_in_the_report() {
        for text in [
            "token ghp_abcdefghijklmnopqrstuvwxyz",
            "key sk-abcdefghijkl",
            "mail person@example.com",
            "secret://vault/value",
        ] {
            assert!(screen_query(text, None).is_err(), "{text}");
        }
        let report = screen("contact person@example.com");
        assert!(!format!("{report:?}").contains("person@example.com"));
    }

    #[test]
    fn ordinary_public_queries_pass() {
        assert!(
            !screen_query("recent RAG retrieval papers", None)
                .unwrap()
                .blocked
        );
        for text in [
            "release 2026-11-26 version 1.2.3",
            "identifier 123456789012345678901234567890",
            "docs about LLMeval and RAG scoring",
        ] {
            assert!(!screen(text).blocked, "{text}");
        }
    }

    #[test]
    fn format_characters_cannot_split_a_credential_or_email() {
        let secret = "sk-\u{200b}abcdefghijklmnop";
        let email = "person\u{200b}@example.com";
        assert!(normalize_egress(secret).starts_with("sk-abcdefghijkl"));
        assert!(screen_query(secret, None).is_err());
        assert!(screen_query(email, None).is_err());
        assert!(screen_egress("sk_\u{2060}live_abcdefghijklmnop").is_err());
    }

    #[test]
    fn provider_tokens_and_entropy_are_blocked() {
        for text in [
            "stripe sk_live_51H8xQ2eZvKYlo2C0abcdefgh",
            "stripe rk_test_1A2b3C4d5E6f7G8h",
            "slack xoxb-123456789012-1234567890123-abcdefghijklmnopqrst",
            "slack xapp-1-A0123456789-1234567890123-abcdefghijklmnopqrstuvwxyz",
            "webhook https://hooks.slack.com/services/T00000000/B00000000/XXXXXXXXXXXXXXXXXXXXXXXX",
            "opaque aB3xK9pQ7mN2vL5sR8tW4yZ1cF6hJ0d",
        ] {
            assert!(screen(text).has_secret(), "{text}");
        }
    }
}
