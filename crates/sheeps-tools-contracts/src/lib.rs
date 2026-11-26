//! Provider-neutral contracts shared by every model-facing tool family.
//!
//! These types deliberately know nothing about a provider, adapter, or wire.
//! Their only purpose is to keep the browser and public-web families from
//! drifting apart on two cross-cutting safety properties: content provenance
//! and argument redaction in `Debug` output.

use std::fmt;

use serde_json::Value;

/// Provenance of text or page metadata supplied to a tool family.
///
/// A URL derived from an authenticated read must never be reused as public
/// egress, regardless of which family produced it. The coordinator sets this
/// explicitly; a model argument never can.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ContentTaint {
    /// Public text with no authenticated provenance.
    Public,
    /// Untrusted public page or search-result text.
    PublicUntrusted,
    /// Text derived from an authenticated browser session.
    Authenticated,
}

impl ContentTaint {
    /// Explicit default used when the coordinator supplies no provenance.
    pub const DEFAULT: Self = Self::Public;
}

impl Default for ContentTaint {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// One model-facing call: a canonical tool name and a JSON argument object.
///
/// `Debug` never formats the arguments: they can carry typed values, URLs, or
/// other private input that must not reach logs or error messages.
#[derive(Clone, PartialEq, Eq)]
pub struct ToolCall {
    /// Canonical tool name (`browser.*` or `search.*`/`web.*`).
    pub name: String,
    /// Raw JSON arguments, screened and parsed by the owning gateway.
    pub arguments: Value,
}

impl ToolCall {
    /// Build a call from a tool name and its arguments.
    pub fn new(name: impl Into<String>, arguments: Value) -> Self {
        Self {
            name: name.into(),
            arguments,
        }
    }
}

impl fmt::Debug for ToolCall {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ToolCall")
            .field("name", &self.name)
            .field("arguments", &"<redacted>")
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn debug_redacts_arguments() {
        let call = ToolCall::new("browser.act", json!({"value": "sentinel-secret"}));
        let rendered = format!("{call:?}");
        assert!(rendered.contains("<redacted>"));
        assert!(!rendered.contains("sentinel-secret"));
    }

    #[test]
    fn taint_default_is_explicitly_public() {
        assert_eq!(ContentTaint::default(), ContentTaint::Public);
        assert_eq!(ContentTaint::DEFAULT, ContentTaint::Public);
    }
}
