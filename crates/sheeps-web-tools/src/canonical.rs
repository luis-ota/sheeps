//! Length-prefixed canonical encoding for binding digests.
//!
//! Digests are built from explicit named fields instead of a serializer, so
//! encoding cannot fail and no digest can collapse onto a shared fallback
//! constant. Every part is prefixed with its byte length, which makes the
//! encoding injective: distinct field sequences never produce the same bytes.

use sheeps_core::hash::ContentHash;

/// Domain-separated, length-prefixed byte string builder.
#[derive(Debug, Default)]
pub(crate) struct Canonical {
    bytes: Vec<u8>,
}

impl Canonical {
    /// Start a digest under an explicit, versioned domain label.
    pub(crate) fn new(domain: &str) -> Self {
        let mut canonical = Self::default();
        canonical.text("domain", domain);
        canonical
    }

    /// Append one named text field.
    pub(crate) fn text(&mut self, name: &str, value: &str) -> &mut Self {
        push_part(&mut self.bytes, name.as_bytes());
        push_part(&mut self.bytes, value.as_bytes());
        self
    }

    /// Append an ordered list as a count followed by indexed fields.
    pub(crate) fn list(&mut self, name: &str, items: Vec<String>) -> &mut Self {
        self.text(name, &items.len().to_string());
        for (index, item) in items.iter().enumerate() {
            self.text(&format!("{name}[{index}]"), item);
        }
        self
    }

    /// SHA-256 over the accumulated bytes.
    pub(crate) fn finish(&self) -> ContentHash {
        ContentHash::compute_bytes(&self.bytes)
    }
}

fn push_part(out: &mut Vec<u8>, part: &[u8]) {
    out.extend_from_slice(&(part.len() as u64).to_be_bytes());
    out.extend_from_slice(part);
}
