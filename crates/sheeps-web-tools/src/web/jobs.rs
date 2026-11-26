//! Gateway-owned opaque web job handles.

use std::collections::BTreeMap;
use std::fmt;

use sheeps_core::ids::{BotId, RunId};
use sheeps_core::time::Timestamp;

use crate::artifact::ArtifactReceipt;
use crate::error::{ToolError, ToolResult};

/// One crawl record. The raw Firecrawl id never leaves this module.
#[derive(Clone)]
pub struct CrawlJob {
    /// Opaque sheep-facing handle.
    pub handle: String,
    raw_id: String,
    workspace_id: String,
    bot_id: BotId,
    run_id: RunId,
    /// Requested page cap.
    pub pages_requested: u16,
    /// Creation time.
    pub created_at: Timestamp,
    /// Gateway expiry.
    pub expires_at: Timestamp,
    /// Last known status.
    pub status: String,
    /// Last known completed page count.
    pub pages_done: u16,
    /// Artifact stored after completion.
    pub artifact: Option<ArtifactReceipt>,
}

impl fmt::Debug for CrawlJob {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CrawlJob")
            .field("handle", &self.handle)
            .field("raw_id", &"<redacted>")
            .field("workspace_id", &self.workspace_id)
            .field("bot_id", &self.bot_id)
            .field("run_id", &self.run_id)
            .field("pages_requested", &self.pages_requested)
            .field("expires_at", &self.expires_at)
            .field("status", &self.status)
            .finish()
    }
}

impl CrawlJob {
    pub(crate) fn raw_id(&self) -> &str {
        &self.raw_id
    }

    fn owned_by(&self, workspace_id: &str, bot_id: BotId, run_id: RunId) -> bool {
        self.workspace_id == workspace_id && self.bot_id == bot_id && self.run_id == run_id
    }
}

/// In-memory registry mirroring Firecrawl Local's one-hour job lifetime.
#[derive(Debug, Default)]
pub struct JobRegistry {
    jobs: BTreeMap<String, CrawlJob>,
}

impl JobRegistry {
    /// Create a gateway handle and retain the private provider id.
    #[allow(clippy::too_many_arguments)]
    pub fn insert(
        &mut self,
        raw_id: String,
        workspace_id: String,
        bot_id: BotId,
        run_id: RunId,
        pages_requested: u16,
        created_at: Timestamp,
        expires_at: Timestamp,
        status: String,
    ) -> String {
        let handle = format!("wh_{}", ulid::Ulid::new());
        self.jobs.insert(
            handle.clone(),
            CrawlJob {
                handle: handle.clone(),
                raw_id,
                workspace_id,
                bot_id,
                run_id,
                pages_requested,
                created_at,
                expires_at,
                status,
                pages_done: 0,
                artifact: None,
            },
        );
        handle
    }

    /// Resolve only a live handle owned by this exact caller.
    pub fn get(
        &mut self,
        handle: &str,
        workspace_id: &str,
        bot_id: BotId,
        run_id: RunId,
        now: Timestamp,
    ) -> ToolResult<&mut CrawlJob> {
        if !handle.starts_with("wh_") || handle.len() > 64 {
            return Err(ToolError::WebUnknown);
        }
        let job = self.jobs.get(handle).ok_or(ToolError::WebUnknown)?;
        if !job.owned_by(workspace_id, bot_id, run_id) {
            return Err(ToolError::Scope);
        }
        if now > job.expires_at {
            self.jobs.remove(handle);
            return Err(ToolError::WebUnknown);
        }
        Ok(self.jobs.get_mut(handle).expect("checked job"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ulid::Ulid;

    #[test]
    fn handles_are_opaque_owned_and_expire_as_unknown() {
        let bot = BotId::from_ulid(Ulid::new());
        let run = RunId::from_ulid(Ulid::new());
        let other = BotId::from_ulid(Ulid::new());
        let now = Timestamp::from_millis(1_000);
        let mut registry = JobRegistry::default();
        let handle = registry.insert(
            "raw-provider-id".into(),
            "workspace".into(),
            bot,
            run,
            10,
            now,
            Timestamp::from_millis(10_000),
            "queued".into(),
        );
        assert!(!handle.contains("raw-provider-id"));
        assert_eq!(
            registry
                .get(&handle, "workspace", other, run, now)
                .unwrap_err()
                .code(),
            "E_SCOPE"
        );
        assert_eq!(
            registry
                .get(
                    &handle,
                    "workspace",
                    bot,
                    run,
                    Timestamp::from_millis(10_001)
                )
                .unwrap_err()
                .code(),
            "E_UNKNOWN"
        );
    }
}
