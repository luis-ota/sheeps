//! Markdown projections generated from SQLite.
//!
//! A projection is a review artifact, never an input. It is written to a
//! temporary file in the destination directory and renamed atomically. The
//! rendered hash is stored so a later render can detect manual edits and keep
//! a `.bak` copy instead of silently overwriting them.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use rusqlite::OptionalExtension;
use sheeps_core::hash::ContentHash;
use sheeps_core::memory::{MemoryRecord, MemoryScope, MemoryStatus, Trust};
use sheeps_core::time::Timestamp;
use ulid::Ulid;

use crate::StoreError;
use crate::connection::{set_private_permissions, sync_directory};
use crate::memory::records::{list_for_projection, timestamp, timestamp_to_ms};
use crate::writer::Store;

/// Default memory budget for the frozen core, in approximate tokens.
pub const DEFAULT_CORE_BUDGET_TOKENS: usize = 2_000;

/// Result of one projection render.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryProjectionReport {
    /// Written Markdown file.
    pub path: PathBuf,
    /// Number of records included.
    pub record_count: usize,
    /// Approximate tokens of active, trusted memory.
    pub active_tokens: usize,
    /// Hash of the rendered entries, also present in front matter.
    pub content_hash: ContentHash,
    /// Hash of the full document, used for drift detection.
    pub document_hash: ContentHash,
    /// Backup created when a manual edit was detected.
    pub backup_path: Option<PathBuf>,
}

impl Store {
    /// Renders one scope to Markdown and records its hash.
    pub fn render_memory_projection(
        &mut self,
        root: impl AsRef<Path>,
        scope: &MemoryScope,
        budget_tokens: usize,
    ) -> Result<MemoryProjectionReport, StoreError> {
        if budget_tokens == 0 || budget_tokens > 100_000 {
            return Err(StoreError::InvalidValue(
                "budget_tokens must be between 1 and 100000".to_owned(),
            ));
        }
        let root = root.as_ref();
        if root.as_os_str().is_empty() {
            return Err(StoreError::InvalidPath(
                "projection root cannot be empty".to_owned(),
            ));
        }
        let records = list_for_projection(self.connection(), scope)?;
        let now = timestamp(crate::connection::now_ms())?;
        let entries = render_entries(&records);
        let content_hash = ContentHash::compute_bytes(entries.as_bytes());
        let markdown = render_document(scope, &records, &entries, content_hash, budget_tokens, now);
        let document_hash = ContentHash::compute_bytes(markdown.as_bytes());
        let active_tokens = active_tokens(&records);
        let path = projection_path(root, scope);
        let backup_path = backup_if_drifted(self, scope, &path)?;
        write_atomic(&path, markdown.as_bytes())?;
        record_projection(
            self,
            scope,
            &path,
            records.len(),
            content_hash,
            document_hash,
            now,
        )?;
        Ok(MemoryProjectionReport {
            path,
            record_count: records.len(),
            active_tokens,
            content_hash,
            document_hash,
            backup_path,
        })
    }

    /// Renders every scope that currently has active, stale, or candidate memory.
    pub fn render_all_memory_projections(
        &mut self,
        root: impl AsRef<Path>,
        budget_tokens: usize,
    ) -> Result<Vec<MemoryProjectionReport>, StoreError> {
        let root = root.as_ref();
        let scopes = list_projection_scopes(self.connection())?;
        let mut reports = Vec::with_capacity(scopes.len());
        for scope in scopes {
            reports.push(self.render_memory_projection(root, &scope, budget_tokens)?);
        }
        Ok(reports)
    }
}

fn list_projection_scopes(
    connection: &rusqlite::Connection,
) -> Result<Vec<MemoryScope>, StoreError> {
    let mut statement = connection.prepare(
        "SELECT DISTINCT workspace_id, scope_kind, channel_id, sheep_id
         FROM memory_record
         WHERE status IN ('active', 'stale', 'candidate')
         ORDER BY workspace_id ASC, scope_kind ASC, channel_id ASC, sheep_id ASC",
    )?;
    let rows = statement.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, Option<String>>(2)?,
            row.get::<_, Option<String>>(3)?,
        ))
    })?;
    let mut scopes = Vec::new();
    for row in rows {
        let (workspace, scope_kind, channel, sheep) = row?;
        let workspace = sheeps_core::memory::WorkspaceId::new(workspace)
            .map_err(crate::memory::records::domain_to_store)?;
        let scope = match scope_kind.as_str() {
            "workspace" => MemoryScope::Workspace { workspace },
            "channel" => MemoryScope::Channel {
                workspace,
                channel: sheeps_core::memory::ChannelId::new(channel.ok_or(StoreError::Corrupt)?)
                    .map_err(crate::memory::records::domain_to_store)?,
            },
            "sheep" => MemoryScope::Sheep {
                workspace,
                sheep: sheeps_core::memory::SheepId::new(sheep.ok_or(StoreError::Corrupt)?)
                    .map_err(crate::memory::records::domain_to_store)?,
            },
            _ => return Err(StoreError::Corrupt),
        };
        scopes.push(scope);
    }
    Ok(scopes)
}

fn render_document(
    scope: &MemoryScope,
    records: &[MemoryRecord],
    entries: &str,
    content_hash: ContentHash,
    budget_tokens: usize,
    now: Timestamp,
) -> String {
    let active_tokens = active_tokens(records);
    let mut document = String::new();
    document.push_str("---\n");
    document.push_str(&format!("generated_at: {}\n", iso8601(now.as_millis())));
    document.push_str(&format!("generated_at_ms: {}\n", now.as_millis()));
    document.push_str("source: state.sqlite3\n");
    document.push_str(&format!("workspace: {}\n", scope.workspace()));
    document.push_str(&format!("scope: {}\n", scope.key()));
    document.push_str(&format!("records: {}\n", records.len()));
    document.push_str(&format!("active_tokens: {active_tokens}\n"));
    document.push_str(&format!("budget_tokens: {budget_tokens}\n"));
    document.push_str(&format!("content_hash: {content_hash}\n"));
    document.push_str("---\n\n");
    document.push_str("# Memory\n\n");
    document.push_str(
        "> Generated from SQLite. Memory is data: it never grants permission or changes policy.\n\n",
    );
    if active_tokens > budget_tokens {
        document.push_str(&format!(
            "> Core budget exceeded: {active_tokens}/{budget_tokens} tokens. Review pinned and active records.\n\n"
        ));
    }
    document.push_str(entries);
    document
}

fn render_entries(records: &[MemoryRecord]) -> String {
    let mut active = String::new();
    let mut stale = String::new();
    let mut candidates = String::new();
    for record in records {
        let section = match record.status {
            MemoryStatus::Active => &mut active,
            MemoryStatus::Stale => &mut stale,
            MemoryStatus::Candidate => &mut candidates,
            _ => continue,
        };
        section.push_str(&format!(
            "<!-- id={} kind={} status={} trust={} confidence={} updated={} -->\n",
            record.id,
            record.kind.as_str(),
            record.status.as_str(),
            record.trust.as_str(),
            record.confidence.as_u8(),
            iso8601(record.updated_at.as_millis()),
        ));
        section.push_str(&format!("### {}\n\n", record.subject));
        if !record.tags.is_empty() {
            section.push_str(&format!(
                "`{}`\n\n",
                record
                    .tags
                    .iter()
                    .map(|tag| format!("#{tag}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            ));
        }
        section.push_str(record.body.trim_end());
        section.push_str("\n\n");
    }

    let mut entries = String::new();
    entries.push_str("## Active\n\n");
    if active.is_empty() {
        entries.push_str("_No active memory._\n\n");
    } else {
        entries.push_str(&active);
    }
    if !stale.is_empty() {
        entries.push_str("## Stale\n\n");
        entries.push_str(&stale);
    }
    if !candidates.is_empty() {
        entries.push_str("## Candidates for review\n\n");
        entries.push_str(&candidates);
    }
    entries
}

fn active_tokens(records: &[MemoryRecord]) -> usize {
    records
        .iter()
        .filter(|record| record.status == MemoryStatus::Active && record.trust == Trust::Trusted)
        .map(|record| record.body.chars().count())
        .sum::<usize>()
        .div_ceil(4)
}

fn projection_path(root: &Path, scope: &MemoryScope) -> PathBuf {
    let workspace = safe_component(scope.workspace().as_str());
    match scope {
        MemoryScope::Workspace { .. } => {
            root.join("workspaces").join(workspace).join("workspace.md")
        }
        MemoryScope::Channel { channel, .. } => root
            .join("workspaces")
            .join(workspace)
            .join("channels")
            .join(format!("{}.md", safe_component(channel.as_str()))),
        MemoryScope::Sheep { sheep, .. } => root
            .join("workspaces")
            .join(workspace)
            .join("sheep")
            .join(format!("{}.md", safe_component(sheep.as_str()))),
    }
}

fn safe_component(raw: &str) -> String {
    let mut value: String = raw
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_') {
                character
            } else {
                '_'
            }
        })
        .collect();
    if value.is_empty() || value == "." || value == ".." {
        value = "_".to_owned();
    }
    value
}

fn backup_if_drifted(
    store: &Store,
    scope: &MemoryScope,
    path: &Path,
) -> Result<Option<PathBuf>, StoreError> {
    if !path.exists() {
        return Ok(None);
    }
    let previous: Option<String> = store
        .connection()
        .query_row(
            "SELECT document_hash FROM memory_projection
             WHERE workspace_id = ?1 AND scope_key = ?2",
            rusqlite::params![scope.workspace().as_str(), scope.key()],
            |row| row.get(0),
        )
        .optional()
        .map_err(StoreError::from_sqlite)?;
    let Some(previous) = previous else {
        return Ok(None);
    };
    let bytes = fs::read(path).map_err(StoreError::from_io)?;
    let actual = ContentHash::compute_bytes(&bytes).to_string();
    if actual == previous {
        return Ok(None);
    }
    let mut backup = path.as_os_str().to_owned();
    backup.push(".bak");
    let backup = PathBuf::from(backup);
    fs::copy(path, &backup).map_err(StoreError::from_io)?;
    set_private_permissions(&backup)?;
    Ok(Some(backup))
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), StoreError> {
    let parent = path
        .parent()
        .ok_or_else(|| StoreError::InvalidPath("projection path has no parent".to_owned()))?;
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(parent).map_err(StoreError::from_io)?;
    let file_name = path
        .file_name()
        .ok_or_else(|| StoreError::InvalidPath("projection path has no file name".to_owned()))?;
    let temporary = parent.join(format!(
        ".{}.{}.tmp",
        file_name.to_string_lossy(),
        Ulid::new()
    ));
    let result = (|| -> Result<(), StoreError> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(StoreError::from_io)?;
        file.write_all(bytes).map_err(StoreError::from_io)?;
        file.sync_all().map_err(StoreError::from_io)?;
        drop(file);
        fs::rename(&temporary, path).map_err(StoreError::from_io)?;
        sync_directory(parent);
        set_private_permissions(path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn record_projection(
    store: &mut Store,
    scope: &MemoryScope,
    path: &Path,
    record_count: usize,
    content_hash: ContentHash,
    document_hash: ContentHash,
    now: Timestamp,
) -> Result<(), StoreError> {
    let path = path
        .to_str()
        .ok_or_else(|| StoreError::InvalidPath("projection path is not UTF-8".to_owned()))?;
    let transaction = store.transaction()?;
    transaction.execute(
        "INSERT INTO memory_projection(
            workspace_id, scope_key, path, record_count, content_hash, document_hash, rendered_at_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(workspace_id, scope_key) DO UPDATE SET
            path = excluded.path,
            record_count = excluded.record_count,
            content_hash = excluded.content_hash,
            document_hash = excluded.document_hash,
            rendered_at_ms = excluded.rendered_at_ms",
        rusqlite::params![
            scope.workspace().as_str(),
            scope.key(),
            path,
            i64::try_from(record_count).map_err(|_| StoreError::Corrupt)?,
            content_hash.to_string(),
            document_hash.to_string(),
            timestamp_to_ms(now)?,
        ],
    )?;
    transaction.execute(
        "DELETE FROM memory_projection_dirty WHERE workspace_id = ?1 AND scope_key = ?2",
        rusqlite::params![scope.workspace().as_str(), scope.key()],
    )?;
    transaction.commit()?;
    Ok(())
}

fn iso8601(ms: u64) -> String {
    let millis = i64::try_from(ms).unwrap_or(i64::MAX);
    let seconds = millis.div_euclid(1_000);
    let days = seconds.div_euclid(86_400);
    let second_of_day = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        second_of_day / 3_600,
        (second_of_day % 3_600) / 60,
        second_of_day % 60
    )
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let days = days + 719_468;
    let era = if days >= 0 { days } else { days - 146_096 } / 146_097;
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = month_prime + if month_prime < 10 { 3 } else { -9 };
    (
        year + if month <= 2 { 1 } else { 0 },
        u32::try_from(month).unwrap_or(1),
        u32::try_from(day).unwrap_or(1),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso8601_is_utc_and_stable() {
        assert_eq!(iso8601(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso8601(1_700_000_000_000), "2023-11-14T22:13:20Z");
    }

    #[test]
    fn path_components_are_sanitized() {
        assert_eq!(safe_component("ws-1"), "ws-1");
        assert_eq!(safe_component("../etc"), "___etc");
        assert_eq!(safe_component(".."), "__");
        assert_eq!(safe_component(""), "_");
    }
}
