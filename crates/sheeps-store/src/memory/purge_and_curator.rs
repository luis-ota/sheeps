//! Durable `purge_queue` lifecycle (forget/cancel/purge), deterministic
//! curator (dedupe and `stale_after` -> `archived`), and F3 cross-workspace
//! memory sharing.

use std::collections::BTreeMap;

use rusqlite::OptionalExtension;
use sheeps_core::ids::MemoryId;
use sheeps_core::memory::{
    MemoryAction, MemoryActor, MemoryOrigin, MemoryRecord, MemoryScope, MemoryStatus,
    MemoryWriteContext, NewMemory, SheepId, WorkspaceId,
};
use sheeps_core::time::Timestamp;

use super::records::{
    RECORD_COLUMNS, append_event, decode_record, domain_to_store, load_record, mark_dirty,
    read_raw, timestamp, timestamp_to_ms, update_record,
};
use crate::StoreError;
use crate::validation::validate_text;
use crate::writer::Store;

/// Durable `purge_queue` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PurgeQueueEntry {
    pub record_id: MemoryId,
    pub requested_by: String,
    pub approved_by: Option<String>,
    pub reason: String,
    pub execute_after: Timestamp,
    pub created_at: Timestamp,
    pub cancelled_at: Option<Timestamp>,
    pub purged_at: Option<Timestamp>,
}

/// Summary of a deterministic curator pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CuratorReport {
    pub archived_stale: usize,
    pub deduped: usize,
}

fn map_purge_entry(row: &rusqlite::Row<'_>) -> Result<PurgeQueueEntry, StoreError> {
    let record_id = MemoryId::parse(&row.get::<_, String>(0)?).map_err(|_| StoreError::Corrupt)?;
    Ok(PurgeQueueEntry {
        record_id,
        requested_by: row.get(1)?,
        approved_by: row.get(2)?,
        reason: row.get(3)?,
        execute_after: timestamp(row.get(4)?)?,
        created_at: timestamp(row.get(5)?)?,
        cancelled_at: row.get::<_, Option<i64>>(6)?.map(timestamp).transpose()?,
        purged_at: row.get::<_, Option<i64>>(7)?.map(timestamp).transpose()?,
    })
}

fn load_purge_entry(
    connection: &rusqlite::Connection,
    id: MemoryId,
) -> Result<Option<PurgeQueueEntry>, StoreError> {
    let row = connection
        .query_row(
            "SELECT record_id, requested_by, approved_by, reason, execute_after_ms,
                 created_at_ms, cancelled_at_ms, purged_at_ms
             FROM purge_queue WHERE record_id = ?1",
            [id.to_string()],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, Option<i64>>(6)?,
                    row.get::<_, Option<i64>>(7)?,
                ))
            },
        )
        .optional()
        .map_err(StoreError::from_sqlite)?;
    let Some((
        record_id,
        requested_by,
        approved_by,
        reason,
        execute_after_ms,
        created_at_ms,
        cancelled_at_ms,
        purged_at_ms,
    )) = row
    else {
        return Ok(None);
    };
    Ok(Some(PurgeQueueEntry {
        record_id: MemoryId::parse(&record_id).map_err(|_| StoreError::Corrupt)?,
        requested_by,
        approved_by,
        reason,
        execute_after: timestamp(execute_after_ms)?,
        created_at: timestamp(created_at_ms)?,
        cancelled_at: cancelled_at_ms.map(timestamp).transpose()?,
        purged_at: purged_at_ms.map(timestamp).transpose()?,
    }))
}

impl Store {
    /// Tombstones a memory record and enqueues it in `purge_queue` for delayed purge.
    pub fn enqueue_memory_forget(
        &mut self,
        id: MemoryId,
        context: MemoryWriteContext,
        reason: &str,
        execute_after: Timestamp,
        now: Timestamp,
    ) -> Result<PurgeQueueEntry, StoreError> {
        context.validate().map_err(domain_to_store)?;
        if !context.actor.is_human() {
            return Err(StoreError::InvalidValue(
                "forget requires a human actor".to_owned(),
            ));
        }
        validate_text(reason, "reason", 4096)?;
        let requested_by = context.actor.id().unwrap_or_else(|| "human".to_owned());
        validate_text(&requested_by, "requested_by", 200)?;

        let now_ms = timestamp_to_ms(now)?;
        let exec_ms = timestamp_to_ms(execute_after)?;
        if exec_ms < now_ms {
            return Err(StoreError::InvalidValue(
                "execute_after must not precede now".to_owned(),
            ));
        }

        let tx = self.transaction()?;
        let mut record = load_record(&tx, id)?.ok_or(StoreError::NotFound("memory"))?;
        if record.forget(now).map_err(domain_to_store)? {
            update_record(&tx, &record)?;
            append_event(
                &tx,
                &record,
                MemoryAction::Forgotten,
                &context.actor,
                Some(&record.content_hash),
                Some(&record.content_hash),
                Some(reason),
                context.run_id,
                None,
                &context.policy_version,
                now,
            )?;
            mark_dirty(&tx, &record.scope, now)?;
        }
        tx.execute(
            "INSERT INTO purge_queue(
                 record_id, requested_by, approved_by, reason, execute_after_ms,
                 created_at_ms, cancelled_at_ms, purged_at_ms
             ) VALUES (?1, ?2, NULL, ?3, ?4, ?5, NULL, NULL)
             ON CONFLICT(record_id) DO UPDATE SET
                 requested_by = excluded.requested_by,
                 approved_by = NULL,
                 reason = excluded.reason,
                 execute_after_ms = excluded.execute_after_ms,
                 created_at_ms = excluded.created_at_ms,
                 cancelled_at_ms = NULL
             WHERE purge_queue.purged_at_ms IS NULL",
            rusqlite::params![id.to_string(), requested_by, reason, exec_ms, now_ms],
        )?;
        let entry = load_purge_entry(&tx, id)?.ok_or(StoreError::NotFound("purge_queue"))?;
        tx.commit()?;
        Ok(entry)
    }

    /// Cancels a queued forget before purge, restoring the record from `tombstoned`
    /// to `archived` (and re-indexing it in FTS).
    pub fn cancel_memory_forget(
        &mut self,
        id: MemoryId,
        context: MemoryWriteContext,
        reason: &str,
        now: Timestamp,
    ) -> Result<MemoryRecord, StoreError> {
        context.validate().map_err(domain_to_store)?;
        if !context.actor.is_human() {
            return Err(StoreError::InvalidValue(
                "cancel forget requires a human actor".to_owned(),
            ));
        }
        validate_text(reason, "reason", 4096)?;
        let now_ms = timestamp_to_ms(now)?;

        let tx = self.transaction()?;
        let entry = load_purge_entry(&tx, id)?.ok_or(StoreError::NotFound("purge_queue"))?;
        if entry.purged_at.is_some() {
            return Err(StoreError::Conflict(
                "memory record has already been purged".to_owned(),
            ));
        }
        if entry.cancelled_at.is_some() {
            return Err(StoreError::Conflict(
                "forget has already been cancelled".to_owned(),
            ));
        }
        let mut record = load_record(&tx, id)?.ok_or(StoreError::NotFound("memory"))?;
        let before = record.content_hash;
        record
            .transition(MemoryStatus::Archived, now)
            .map_err(domain_to_store)?;
        update_record(&tx, &record)?;
        tx.execute(
            "UPDATE purge_queue SET cancelled_at_ms = ?2 WHERE record_id = ?1",
            rusqlite::params![id.to_string(), now_ms],
        )?;
        append_event(
            &tx,
            &record,
            MemoryAction::StatusChanged,
            &context.actor,
            Some(&before),
            Some(&record.content_hash),
            Some(reason),
            context.run_id,
            None,
            &context.policy_version,
            now,
        )?;
        mark_dirty(&tx, &record.scope, now)?;
        tx.commit()?;
        Ok(record)
    }

    /// Purges all `purge_queue` entries whose `execute_after_ms <= now` and have
    /// not been cancelled or already purged.
    pub fn execute_due_purges(
        &mut self,
        context: MemoryWriteContext,
        now: Timestamp,
    ) -> Result<Vec<MemoryId>, StoreError> {
        context.validate().map_err(domain_to_store)?;
        if !context.actor.is_human() {
            return Err(StoreError::InvalidValue(
                "purge requires a human actor".to_owned(),
            ));
        }
        let now_ms = timestamp_to_ms(now)?;
        let approved_by = context.actor.id().unwrap_or_else(|| "human".to_owned());

        let tx = self.transaction()?;
        let mut due_ids: Vec<String> = Vec::new();
        {
            let mut stmt = tx.prepare(
                "SELECT record_id FROM purge_queue
                 WHERE cancelled_at_ms IS NULL AND purged_at_ms IS NULL AND execute_after_ms <= ?1
                 ORDER BY execute_after_ms ASC, record_id ASC",
            )?;
            let mut rows = stmt.query([now_ms])?;
            while let Some(row) = rows.next()? {
                due_ids.push(row.get(0)?);
            }
        }

        let mut purged = Vec::with_capacity(due_ids.len());
        for raw_id in due_ids {
            let id = MemoryId::parse(&raw_id).map_err(|_| StoreError::Corrupt)?;
            let mut record = load_record(&tx, id)?.ok_or(StoreError::NotFound("memory"))?;
            let before = record.content_hash;
            record.purge(now).map_err(domain_to_store)?;
            update_record(&tx, &record)?;
            tx.execute(
                "DELETE FROM memory_record_version WHERE record_id = ?1",
                [record.id.to_string()],
            )?;
            tx.execute(
                "UPDATE purge_queue
                 SET purged_at_ms = ?2, approved_by = COALESCE(approved_by, ?3)
                 WHERE record_id = ?1",
                rusqlite::params![record.id.to_string(), now_ms, approved_by],
            )?;
            append_event(
                &tx,
                &record,
                MemoryAction::Purged,
                &context.actor,
                Some(&before),
                Some(&record.content_hash),
                Some("scheduled purge executed"),
                context.run_id,
                None,
                &context.policy_version,
                now,
            )?;
            mark_dirty(&tx, &record.scope, now)?;
            purged.push(id);
        }

        tx.commit()?;
        Ok(purged)
    }

    /// Lists `purge_queue` entries.
    pub fn list_purge_queue(
        &self,
        include_completed: bool,
    ) -> Result<Vec<PurgeQueueEntry>, StoreError> {
        let sql = if include_completed {
            "SELECT record_id, requested_by, approved_by, reason, execute_after_ms,
                 created_at_ms, cancelled_at_ms, purged_at_ms
             FROM purge_queue ORDER BY execute_after_ms ASC, record_id ASC"
        } else {
            "SELECT record_id, requested_by, approved_by, reason, execute_after_ms,
                 created_at_ms, cancelled_at_ms, purged_at_ms
             FROM purge_queue
             WHERE cancelled_at_ms IS NULL AND purged_at_ms IS NULL
             ORDER BY execute_after_ms ASC, record_id ASC"
        };
        let mut stmt = self.connection().prepare(sql)?;
        let mut rows = stmt.query([])?;
        let mut entries = Vec::new();
        while let Some(row) = rows.next()? {
            entries.push(map_purge_entry(row)?);
        }
        Ok(entries)
    }

    /// Runs the deterministic memory curator for `workspace_id`:
    /// 1. Transitions non-pinned, non-locked records past `stale_after` to `archived`.
    /// 2. Deduplicates active/candidate/stale records sharing `(scope, content_hash)`,
    ///    keeping the deterministic winner and archiving duplicates.
    pub fn run_memory_curator(
        &mut self,
        workspace_id: &WorkspaceId,
        policy_version: &str,
        now: Timestamp,
    ) -> Result<CuratorReport, StoreError> {
        validate_text(policy_version, "policy_version", 128)?;
        let now_ms = timestamp_to_ms(now)?;
        let actor = MemoryActor::Curator;
        let tx = self.transaction()?;
        let mut report = CuratorReport::default();

        // 1. Archive records past stale_after_ms.
        let stale_sql = format!(
            "SELECT {RECORD_COLUMNS} FROM memory_record
             WHERE workspace_id = ?1
               AND pinned = 0 AND locked = 0
               AND ((status IN ('active', 'stale') AND stale_after_ms IS NOT NULL AND stale_after_ms <= ?2)
                    OR (status = 'stale' AND stale_after_ms IS NULL))
             ORDER BY id ASC"
        );
        let mut stale_records = Vec::new();
        {
            let mut stmt = tx.prepare(&stale_sql)?;
            let rows =
                stmt.query_map(rusqlite::params![workspace_id.as_str(), now_ms], read_raw)?;
            for row in rows {
                stale_records.push(decode_record(row?)?);
            }
        }
        for mut record in stale_records {
            let before = record.content_hash;
            if record.status == MemoryStatus::Active {
                record
                    .transition(MemoryStatus::Stale, now)
                    .map_err(domain_to_store)?;
            }
            if record.status == MemoryStatus::Stale {
                record
                    .transition(MemoryStatus::Archived, now)
                    .map_err(domain_to_store)?;
            }
            update_record(&tx, &record)?;
            append_event(
                &tx,
                &record,
                MemoryAction::StatusChanged,
                &actor,
                Some(&before),
                Some(&record.content_hash),
                Some("curator: stale_after archived"),
                None,
                None,
                policy_version,
                now,
            )?;
            mark_dirty(&tx, &record.scope, now)?;
            report.archived_stale += 1;
        }

        // 2. Deterministic dedupe by (scope_kind, channel_id, sheep_id, content_hash).
        let active_sql = format!(
            "SELECT {RECORD_COLUMNS} FROM memory_record
             WHERE workspace_id = ?1
               AND status IN ('candidate', 'active', 'stale')
             ORDER BY
               confidence DESC,
               CASE verification WHEN 'verified' THEN 0 WHEN 'unverified' THEN 1 ELSE 2 END,
               pinned DESC,
               created_at_ms ASC,
               id ASC"
        );
        let mut groups: BTreeMap<(String, String), Vec<MemoryRecord>> = BTreeMap::new();
        {
            let mut stmt = tx.prepare(&active_sql)?;
            let rows = stmt.query_map([workspace_id.as_str()], read_raw)?;
            for row in rows {
                let record = decode_record(row?)?;
                let scope_key = record.scope.key();
                let hash_key = record.content_hash.to_string();
                groups
                    .entry((scope_key, hash_key))
                    .or_default()
                    .push(record);
            }
        }

        for (_key, mut records) in groups {
            if records.len() <= 1 {
                continue;
            }
            let _winner = records.remove(0);
            for mut dup in records {
                if dup.locked {
                    continue;
                }
                let before = dup.content_hash;
                if dup.status == MemoryStatus::Candidate {
                    dup.transition(MemoryStatus::Active, now)
                        .map_err(domain_to_store)?;
                }
                if dup.status == MemoryStatus::Active {
                    dup.transition(MemoryStatus::Stale, now)
                        .map_err(domain_to_store)?;
                }
                if dup.status == MemoryStatus::Stale {
                    dup.transition(MemoryStatus::Archived, now)
                        .map_err(domain_to_store)?;
                }
                update_record(&tx, &dup)?;
                append_event(
                    &tx,
                    &dup,
                    MemoryAction::StatusChanged,
                    &actor,
                    Some(&before),
                    Some(&dup.content_hash),
                    Some("curator: deterministic dedupe"),
                    None,
                    None,
                    policy_version,
                    now,
                )?;
                mark_dirty(&tx, &dup.scope, now)?;
                report.deduped += 1;
            }
        }

        tx.commit()?;
        Ok(report)
    }

    /// Shares a memory record across workspaces under an active F3 `sheep_shares` grant.
    pub fn share_memory_cross_workspace(
        &mut self,
        source_record_id: MemoryId,
        target_workspace_id: &WorkspaceId,
        sheep_id: &str,
        context: MemoryWriteContext,
        now: Timestamp,
    ) -> Result<MemoryRecord, StoreError> {
        context.validate().map_err(domain_to_store)?;
        validate_text(sheep_id, "sheep_id", 128)?;
        let now_ms = timestamp_to_ms(now)?;

        let source = self
            .get_memory(source_record_id)?
            .ok_or(StoreError::NotFound("memory"))?;
        if matches!(
            source.status,
            MemoryStatus::Tombstoned | MemoryStatus::Purged
        ) {
            return Err(StoreError::Conflict(
                "cannot share tombstoned or purged memory".to_owned(),
            ));
        }

        let has_share: i64 = self.connection().query_row(
            "SELECT count(*) FROM sheep_shares
             WHERE source_workspace_id = ?1
               AND target_workspace_id = ?2
               AND sheep_id = ?3
               AND state = 'active'
               AND (expires_at_ms IS NULL OR expires_at_ms > ?4)",
            rusqlite::params![
                source.scope.workspace().as_str(),
                target_workspace_id.as_str(),
                sheep_id,
                now_ms
            ],
            |row| row.get(0),
        )?;
        if has_share == 0 {
            return Err(StoreError::Conflict(
                "no active F3 sheep_share authorizes this cross-workspace share".to_owned(),
            ));
        }

        let new_memory = NewMemory {
            id: MemoryId::from_ulid(ulid::Ulid::new()),
            scope: MemoryScope::Workspace {
                workspace: target_workspace_id.clone(),
            },
            kind: source.kind,
            subject: source.subject,
            body: source.body,
            tags: source.tags,
            status: MemoryStatus::Active,
            trust: source.trust,
            confidence: source.confidence,
            verification: source.verification,
            origin: MemoryOrigin::Sheep(SheepId::new(sheep_id).map_err(domain_to_store)?),
            run_id: context.run_id,
            episode_id: source.episode_id,
            observed_at: now,
            stale_after: source.stale_after,
            expires_at: source.expires_at,
            supersedes_id: None,
            pinned: false,
            locked: false,
            now,
        };
        let outcome = self.create_memory(new_memory, context)?;
        Ok(outcome.record)
    }
}
