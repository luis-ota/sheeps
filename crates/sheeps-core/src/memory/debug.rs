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

#[cfg(test)]
mod tests {
    use ulid::Ulid;

    use crate::ids::MemoryId;
    use crate::memory::{
        Confidence, MemoryKind, MemoryOrigin, MemoryRecord, MemoryRevision, MemoryScope,
        MemoryStatus, NewMemory, Trust, Verification, WorkspaceId,
    };
    use crate::time::Timestamp;

    fn sample_new_memory() -> NewMemory {
        NewMemory {
            id: MemoryId::from_ulid(Ulid::from_parts(1, 1)),
            scope: MemoryScope::Workspace {
                workspace: WorkspaceId::new("ws-1").expect("valid workspace id"),
            },
            kind: MemoryKind::Fact,
            subject: "visible subject".to_owned(),
            body: "top-secret-memory-body".to_owned(),
            tags: vec!["ops".to_owned()],
            status: MemoryStatus::Active,
            trust: Trust::Trusted,
            confidence: Confidence::new(90).expect("valid confidence"),
            verification: Verification::Verified,
            origin: MemoryOrigin::Curator,
            run_id: None,
            episode_id: None,
            observed_at: Timestamp::from_millis(100),
            stale_after: None,
            expires_at: None,
            supersedes_id: None,
            pinned: false,
            locked: false,
            now: Timestamp::from_millis(100),
        }
    }

    #[test]
    fn new_memory_and_record_redact_body_in_debug() {
        let new_memory = sample_new_memory();
        let new_debug = format!("{new_memory:?}");
        assert!(new_debug.contains("body: \"[REDACTED]\""));
        assert!(!new_debug.contains("top-secret-memory-body"));

        let record = MemoryRecord::create(new_memory).expect("valid memory record");
        let record_debug = format!("{record:?}");
        assert!(record_debug.contains("body: \"[REDACTED]\""));
        assert!(!record_debug.contains("top-secret-memory-body"));
    }

    #[test]
    fn memory_revision_redacts_present_body_in_debug() {
        let with_body = MemoryRevision {
            subject: Some("updated subject".to_owned()),
            body: Some("secret-revision-body".to_owned()),
            tags: None,
            confidence: None,
        };
        let with_body_debug = format!("{with_body:?}");
        assert!(with_body_debug.contains("body: Some(\"[REDACTED]\")"));
        assert!(!with_body_debug.contains("secret-revision-body"));

        let without_body = MemoryRevision {
            subject: Some("updated subject".to_owned()),
            body: None,
            tags: None,
            confidence: None,
        };
        let without_body_debug = format!("{without_body:?}");
        assert!(without_body_debug.contains("body: None"));
    }
}
