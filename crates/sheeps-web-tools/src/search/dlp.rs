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
                "secret" | "jwt" | "bearer" | "pem" | "secret_uri"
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

/// NFC-normalize and collapse whitespace without changing the query's meaning.
pub fn normalize_query(raw: &str) -> ToolResult<String> {
    let normalized = raw.nfc().collect::<String>();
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
    let normalized = raw.nfc().collect::<String>();
    let normalized = normalized.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.is_empty() || normalized.chars().count() > 512 {
        return Err(ToolError::InvalidRequest("objective"));
    }
    Ok(Some(normalized))
}

/// Screen text before it leaves the search cell.
pub fn screen(text: &str) -> DlpReport {
    let mut categories = Vec::new();
    let lower = text.to_ascii_lowercase();

    if lower.contains("exa_api_key") || lower.contains("secret://") {
        categories.push("secret_uri");
    }
    if secret_patterns()
        .iter()
        .any(|pattern| pattern.is_match(text))
    {
        categories.push("secret");
    }
    if jwt().is_match(text) {
        categories.push("jwt");
    }
    if bearer().is_match(text) {
        categories.push("bearer");
    }
    if pem().is_match(text) {
        categories.push("pem");
    }
    if email().is_match(text) {
        categories.push("email");
    }
    if phone().is_match(text) {
        categories.push("phone");
    }
    if cpf_cnpj().is_match(text) {
        categories.push("cpf_cnpj");
    }
    if card().is_match(text) {
        categories.push("card");
    }
    if internal_host().is_match(&lower) {
        categories.push("internal_host");
    }
    if workspace_path().is_match(text) {
        categories.push("workspace_path");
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
    PATTERN.get_or_init(|| Regex::new(r"\b\+?\d[\d ()-]{7,}\d\b").expect("static phone regex"))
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
    PATTERN.get_or_init(|| Regex::new(r"\b(?:\d[ -]?){13,19}\b").expect("static card regex"))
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
    }
}
