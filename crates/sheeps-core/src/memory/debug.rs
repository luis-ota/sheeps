//! Redacted debug output for memory payloads.

use std::fmt;

use super::{MemoryRecord, MemoryRevision, NewMemory};

impl fmt::Debug for MemoryRecord {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MemoryRecord")
            .field("id", &self.id)
            .field("scope", &self.scope)
            .field("kind", &self.kind)
            .field("subject", &self.subject)
            .field("body", &"[REDACTED]")
            .field("status", &self.status)
            .field("trust", &self.trust)
            .field("confidence", &self.confidence)
            .field("verification", &self.verification)
            .field("origin", &self.origin)
            .field("version", &self.version)
            .field("content_hash", &self.content_hash)
            .field("created_at", &self.created_at)
            .field("updated_at", &self.updated_at)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for NewMemory {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NewMemory")
            .field("id", &self.id)
            .field("scope", &self.scope)
            .field("kind", &self.kind)
            .field("subject", &self.subject)
            .field("body", &"[REDACTED]")
            .field("status", &self.status)
            .field("confidence", &self.confidence)
            .field("origin", &self.origin)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for MemoryRevision {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MemoryRevision")
            .field("subject", &self.subject)
            .field("body", &self.body.as_ref().map(|_| "[REDACTED]"))
            .field("tags", &self.tags)
            .field("confidence", &self.confidence)
            .finish()
    }
}
