//! Workspace-scoped L1/L2/L3 search cache.

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sheeps_core::time::Timestamp;

use crate::error::{ToolError, ToolResult};
use crate::protocol::{DeepOutput, SearchResult};

/// Process-local LRU capacity.
pub const L1_CAPACITY: usize = 500;
/// L1 freshness.
pub const L1_TTL: Duration = Duration::from_secs(15 * 60);
/// Stale ceiling for every non-deep search entry.
pub const STALE_TTL: Duration = Duration::from_secs(24 * 60 * 60);

/// Provider payload retained without query text, cost, or cache metadata.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CachedSearchPayload {
    /// Provider request id.
    pub request_id: Option<String>,
    /// Requested type.
    pub search_type: String,
    /// Provider search time.
    pub search_time_ms: Option<f64>,
    /// Results.
    pub results: Vec<SearchResult>,
    /// Notices shown to the model.
    pub notices: Vec<String>,
    /// Deep output; deep entries are never stored by the gateway.
    pub deep_output: Option<DeepOutput>,
    /// Whether highlights were truncated.
    pub truncated: bool,
}

/// One cached payload and its original retrieval time.
#[derive(Debug, Clone, PartialEq)]
pub struct CachedSearch {
    /// Stored payload.
    pub payload: CachedSearchPayload,
    /// Original retrieval time.
    pub retrieved_at: Timestamp,
}

/// Persistent L2/L3 cache port.
pub trait SearchCacheStore: Send {
    /// Read a fresh entry.
    fn get(
        &mut self,
        workspace_id: &str,
        key: &str,
        now: Timestamp,
    ) -> ToolResult<Option<CachedSearch>>;
    /// Read an entry within the explicit 24-hour stale ceiling.
    fn get_stale(
        &mut self,
        workspace_id: &str,
        key: &str,
        now: Timestamp,
    ) -> ToolResult<Option<CachedSearch>>;
    /// Store a fresh entry.
    fn put(
        &mut self,
        workspace_id: &str,
        key: &str,
        search_type: &str,
        entry: CachedSearch,
        now: Timestamp,
    ) -> ToolResult<()>;
    /// Purge every entry in one workspace.
    fn purge_workspace(&mut self, workspace_id: &str) -> ToolResult<u64>;
}

#[derive(Debug, Clone)]
struct L1Entry {
    workspace_id: String,
    retrieved_at: Timestamp,
    payload: CachedSearchPayload,
}

/// Bounded process-local LRU. Workspace is part of every key.
#[derive(Debug, Default)]
pub struct L1SearchCache {
    order: VecDeque<String>,
    entries: HashMap<String, L1Entry>,
}

impl L1SearchCache {
    /// Create an empty cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// Read a fresh L1 entry and mark it most recently used.
    pub fn get(&mut self, workspace_id: &str, key: &str, now: Timestamp) -> Option<CachedSearch> {
        let full_key = format!("{workspace_id}\u{0}{key}");
        let entry = self.entries.get(&full_key)?;
        if age_secs(now, entry.retrieved_at) > L1_TTL.as_secs() {
            self.remove(&full_key);
            return None;
        }
        if entry.workspace_id != workspace_id {
            return None;
        }
        let cached = CachedSearch {
            payload: entry.payload.clone(),
            retrieved_at: entry.retrieved_at,
        };
        if let Some(position) = self.order.iter().position(|item| item == &full_key) {
            self.order.remove(position);
        }
        self.order.push_back(full_key);
        Some(cached)
    }

    /// Store an entry and evict the least recently used item above capacity.
    pub fn put(&mut self, workspace_id: &str, key: &str, entry: CachedSearch, now: Timestamp) {
        let full_key = format!("{workspace_id}\u{0}{key}");
        self.remove(&full_key);
        self.entries.insert(
            full_key.clone(),
            L1Entry {
                workspace_id: workspace_id.to_owned(),
                retrieved_at: now,
                payload: entry.payload,
            },
        );
        self.order.push_back(full_key);
        while self.order.len() > L1_CAPACITY {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
            }
        }
    }

    /// Purge one workspace from L1.
    pub fn purge_workspace(&mut self, workspace_id: &str) -> u64 {
        let keys = self
            .entries
            .iter()
            .filter(|(_, entry)| entry.workspace_id == workspace_id)
            .map(|(key, _)| key.clone())
            .collect::<Vec<_>>();
        let count = keys.len() as u64;
        for key in keys {
            self.remove(&key);
        }
        count
    }

    fn remove(&mut self, key: &str) {
        self.entries.remove(key);
        if let Some(position) = self.order.iter().position(|item| item == key) {
            self.order.remove(position);
        }
    }
}

/// SQLite-backed L2 cache with an explicit L3 stale window.
pub struct SqliteSearchCacheStore {
    connection: Connection,
    durable: bool,
}

impl SqliteSearchCacheStore {
    /// Open or create a cache database.
    pub fn open(path: impl AsRef<Path>) -> ToolResult<Self> {
        let path = crate::sqlite_path::private_file(path.as_ref()).map_err(|_| ToolError::Cache)?;
        let connection = Connection::open(path).map_err(|_| ToolError::Cache)?;
        Self::from_connection(connection, true)
    }

    /// Create an in-memory cache, primarily for tests.
    #[cfg(test)]
    pub fn in_memory() -> ToolResult<Self> {
        let connection = Connection::open_in_memory().map_err(|_| ToolError::Cache)?;
        Self::from_connection(connection, false)
    }

    pub(crate) fn is_durable(&self) -> bool {
        self.durable
    }

    fn from_connection(connection: Connection, durable: bool) -> ToolResult<Self> {
        connection
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS search_cache (
                    workspace_id TEXT NOT NULL,
                    cache_key TEXT NOT NULL,
                    search_type TEXT NOT NULL,
                    payload TEXT NOT NULL,
                    retrieved_at INTEGER NOT NULL,
                    expires_at INTEGER NOT NULL,
                    PRIMARY KEY (workspace_id, cache_key)
                );
                CREATE INDEX IF NOT EXISTS search_cache_workspace
                    ON search_cache(workspace_id);",
            )
            .map_err(|_| ToolError::Cache)?;
        Ok(Self {
            connection,
            durable,
        })
    }

    fn read(
        &self,
        workspace_id: &str,
        key: &str,
        now: Timestamp,
        stale: bool,
    ) -> ToolResult<Option<CachedSearch>> {
        let row = self
            .connection
            .query_row(
                "SELECT payload, retrieved_at, expires_at FROM search_cache
                 WHERE workspace_id = ?1 AND cache_key = ?2",
                params![workspace_id, key],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?,
                    ))
                },
            )
            .optional()
            .map_err(|_| ToolError::Cache)?;
        let Some((payload, retrieved_at, expires_at)) = row else {
            return Ok(None);
        };
        let now = i64::try_from(now.as_millis()).map_err(|_| ToolError::Cache)?;
        if now > expires_at && !stale {
            return Ok(None);
        }
        let stale_limit = retrieved_at.saturating_add(STALE_TTL.as_millis() as i64);
        if now > stale_limit {
            return Ok(None);
        }
        let payload = serde_json::from_str(&payload).map_err(|_| ToolError::Cache)?;
        let retrieved_at = u64::try_from(retrieved_at).map_err(|_| ToolError::Cache)?;
        Ok(Some(CachedSearch {
            payload,
            retrieved_at: Timestamp::from_millis(retrieved_at),
        }))
    }
}

impl SearchCacheStore for SqliteSearchCacheStore {
    fn get(
        &mut self,
        workspace_id: &str,
        key: &str,
        now: Timestamp,
    ) -> ToolResult<Option<CachedSearch>> {
        self.read(workspace_id, key, now, false)
    }

    fn get_stale(
        &mut self,
        workspace_id: &str,
        key: &str,
        now: Timestamp,
    ) -> ToolResult<Option<CachedSearch>> {
        self.read(workspace_id, key, now, true)
    }

    fn put(
        &mut self,
        workspace_id: &str,
        key: &str,
        search_type: &str,
        entry: CachedSearch,
        now: Timestamp,
    ) -> ToolResult<()> {
        let ttl = if search_type == "lite" {
            Duration::from_secs(24 * 60 * 60)
        } else {
            Duration::from_secs(60 * 60)
        };
        let retrieved_at = i64::try_from(now.as_millis()).map_err(|_| ToolError::Cache)?;
        let expires_at = retrieved_at.saturating_add(ttl.as_millis() as i64);
        let payload = serde_json::to_string(&entry.payload).map_err(|_| ToolError::Cache)?;
        self.connection
            .execute(
                "INSERT INTO search_cache
                    (workspace_id, cache_key, search_type, payload, retrieved_at, expires_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(workspace_id, cache_key) DO UPDATE SET
                    search_type = excluded.search_type,
                    payload = excluded.payload,
                    retrieved_at = excluded.retrieved_at,
                    expires_at = excluded.expires_at",
                params![
                    workspace_id,
                    key,
                    search_type,
                    payload,
                    retrieved_at,
                    expires_at
                ],
            )
            .map_err(|_| ToolError::Cache)?;
        self.connection
            .execute(
                "DELETE FROM search_cache WHERE retrieved_at < ?1",
                params![retrieved_at.saturating_sub(STALE_TTL.as_millis() as i64)],
            )
            .map_err(|_| ToolError::Cache)?;
        Ok(())
    }

    fn purge_workspace(&mut self, workspace_id: &str) -> ToolResult<u64> {
        let purged = self
            .connection
            .execute(
                "DELETE FROM search_cache WHERE workspace_id = ?1",
                params![workspace_id],
            )
            .map_err(|_| ToolError::Cache)?;
        Ok(purged as u64)
    }
}

/// Age in whole seconds, saturating for clock skew.
pub(crate) fn age_secs(now: Timestamp, then: Timestamp) -> u64 {
    now.duration_since(then).unwrap_or(0) / 1_000
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::SearchResult;

    fn payload() -> CachedSearchPayload {
        CachedSearchPayload {
            request_id: Some("request".into()),
            search_type: "auto".into(),
            search_time_ms: Some(1.0),
            results: vec![SearchResult {
                title: Some("title".into()),
                url: "https://example.com".into(),
                published_date: None,
                highlights: vec!["highlight".into()],
                source_domain: Some("example.com".into()),
            }],
            notices: vec![],
            deep_output: None,
            truncated: false,
        }
    }

    #[test]
    fn l1_is_workspace_scoped_and_bounded() {
        let now = Timestamp::from_millis(1_000_000);
        let mut cache = L1SearchCache::new();
        cache.put(
            "workspace-a",
            "key",
            CachedSearch {
                payload: payload(),
                retrieved_at: now,
            },
            now,
        );
        assert!(cache.get("workspace-b", "key", now).is_none());
        assert!(cache.get("workspace-a", "key", now).is_some());
        for index in 0..L1_CAPACITY {
            cache.put(
                "workspace-a",
                &format!("key-{index}"),
                CachedSearch {
                    payload: payload(),
                    retrieved_at: now,
                },
                now,
            );
        }
        assert!(cache.entries.len() <= L1_CAPACITY);
        assert_eq!(cache.purge_workspace("workspace-a"), L1_CAPACITY as u64);
    }

    #[test]
    fn sqlite_enforces_fresh_and_stale_windows_and_workspace_scope() {
        let now = Timestamp::from_millis(2_000_000);
        let mut cache = SqliteSearchCacheStore::in_memory().unwrap();
        cache
            .put(
                "workspace-a",
                "key",
                "auto",
                CachedSearch {
                    payload: payload(),
                    retrieved_at: now,
                },
                now,
            )
            .unwrap();
        assert!(cache.get("workspace-b", "key", now).unwrap().is_none());
        let fresh = Timestamp::from_millis(now.as_millis() + 2 * 60 * 60 * 1_000);
        assert!(cache.get("workspace-a", "key", fresh).unwrap().is_none());
        assert!(
            cache
                .get_stale("workspace-a", "key", fresh)
                .unwrap()
                .is_some()
        );
        let expired = Timestamp::from_millis(now.as_millis() + 25 * 60 * 60 * 1_000);
        assert!(
            cache
                .get_stale("workspace-a", "key", expired)
                .unwrap()
                .is_none()
        );
        assert_eq!(cache.purge_workspace("workspace-a").unwrap(), 1);
    }
}
