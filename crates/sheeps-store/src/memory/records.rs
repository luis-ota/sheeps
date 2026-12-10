//! Typed records, versions, events, and lifecycle writes.
//!
//! Every mutation below commits the record, its immutable version, its event,
//! and the projection-dirty marker in one `BEGIN IMMEDIATE` transaction.

use rusqlite::{Connection, OptionalExtension};
use sheeps_core::DomainError;
use sheeps_core::hash::ContentHash;
use sheeps_core::ids::{EventId, MemoryId, RunId};
use sheeps_core::memory::{
    Confidence, CreateMemoryOutcome, MemoryAction, MemoryActor, MemoryEvent, MemoryKind,
    MemoryLink, MemoryOrigin, MemoryRecord, MemoryRelation, MemoryRevision, MemoryScope,
    MemoryStatus, MemoryWriteContext, NewMemory, Trust, Verification,
};
use sheeps_core::time::Timestamp;
use ulid::Ulid;

use crate::StoreError;
use crate::reader::ReaderStore;
use crate::validation::{json_text, parse_json};
use crate::writer::Store;

pub(crate) const RECORD_COLUMNS: &str = "
    id, workspace_id, channel_id, sheep_id, scope_kind, kind, subject, body, tags,
    status, trust, confidence, verification, source_kind, source_id, run_id, episode_id,
    observed_at_ms, last_verified_at_ms, stale_after_ms, expires_at_ms, supersedes_id,
    content_hash, version, pinned, locked, created_at_ms, updated_at_ms";

pub(crate) const RECORD_COLUMNS_R: &str = "
    r.id, r.workspace_id, r.channel_id, r.sheep_id, r.scope_kind, r.kind, r.subject,
    r.body, r.tags, r.status, r.trust, r.confidence, r.verification, r.source_kind,
    r.source_id, r.run_id, r.episode_id, r.observed_at_ms, r.last_verified_at_ms,
    r.stale_after_ms, r.expires_at_ms, r.supersedes_id, r.content_hash, r.version,
    r.pinned, r.locked, r.created_at_ms, r.updated_at_ms";

pub(crate) struct RawMemoryRow {
    id: String,
    workspace_id: String,
    channel_id: Option<String>,
    sheep_id: Option<String>,
    scope_kind: String,
    kind: String,
    subject: String,
    body: String,
    tags: String,
    status: String,
    trust: String,
    confidence: i64,
    verification: String,
    source_kind: String,
    source_id: Option<String>,
    run_id: Option<String>,
    episode_id: Option<String>,
    observed_at_ms: i64,
    last_verified_at_ms: Option<i64>,
    stale_after_ms: Option<i64>,
    expires_at_ms: Option<i64>,
    supersedes_id: Option<String>,
    content_hash: String,
    version: i64,
    pinned: i64,
    locked: i64,
    created_at_ms: i64,
    updated_at_ms: i64,
}

pub(crate) fn read_raw(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawMemoryRow> {
    Ok(RawMemoryRow {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        channel_id: row.get(2)?,
        sheep_id: row.get(3)?,
        scope_kind: row.get(4)?,
        kind: row.get(5)?,
        subject: row.get(6)?,
        body: row.get(7)?,
        tags: row.get(8)?,
        status: row.get(9)?,
        trust: row.get(10)?,
        confidence: row.get(11)?,
        verification: row.get(12)?,
        source_kind: row.get(13)?,
        source_id: row.get(14)?,
        run_id: row.get(15)?,
        episode_id: row.get(16)?,
        observed_at_ms: row.get(17)?,
        last_verified_at_ms: row.get(18)?,
        stale_after_ms: row.get(19)?,
        expires_at_ms: row.get(20)?,
        supersedes_id: row.get(21)?,
        content_hash: row.get(22)?,
        version: row.get(23)?,
        pinned: row.get(24)?,
        locked: row.get(25)?,
        created_at_ms: row.get(26)?,
        updated_at_ms: row.get(27)?,
    })
}

pub(crate) fn decode_record(raw: RawMemoryRow) -> Result<MemoryRecord, StoreError> {
    let workspace =
        sheeps_core::memory::WorkspaceId::new(raw.workspace_id).map_err(domain_to_store)?;
    let scope = match raw.scope_kind.as_str() {
        "workspace" => MemoryScope::Workspace { workspace },
        "channel" => MemoryScope::Channel {
            workspace,
            channel: sheeps_core::memory::ChannelId::new(
                raw.channel_id.ok_or(StoreError::Corrupt)?,
            )
            .map_err(domain_to_store)?,
        },
        "sheep" => MemoryScope::Sheep {
            workspace,
            sheep: sheeps_core::memory::SheepId::new(raw.sheep_id.ok_or(StoreError::Corrupt)?)
                .map_err(domain_to_store)?,
        },
        _ => return Err(StoreError::Corrupt),
    };
    let tags = parse_json::<Vec<String>>(&raw.tags, "memory tags")?;
    let pinned = match raw.pinned {
        0 => false,
        1 => true,
        _ => return Err(StoreError::Corrupt),
    };
    let locked = match raw.locked {
        0 => false,
        1 => true,
        _ => return Err(StoreError::Corrupt),
    };
    let record = MemoryRecord {
        id: MemoryId::parse(&raw.id).map_err(|_| StoreError::Corrupt)?,
        scope,
        kind: MemoryKind::parse(&raw.kind).map_err(domain_to_store)?,
        subject: raw.subject,
        body: raw.body,
        tags,
        status: MemoryStatus::parse(&raw.status).map_err(domain_to_store)?,
        trust: Trust::parse(&raw.trust).map_err(domain_to_store)?,
        confidence: Confidence::new(u8::try_from(raw.confidence).map_err(|_| StoreError::Corrupt)?)
            .map_err(domain_to_store)?,
        verification: Verification::parse(&raw.verification).map_err(domain_to_store)?,
        origin: MemoryOrigin::from_parts(&raw.source_kind, raw.source_id.as_deref())
            .map_err(domain_to_store)?,
        run_id: raw
            .run_id
            .map(|raw| RunId::parse(&raw).map_err(|_| StoreError::Corrupt))
            .transpose()?,
        episode_id: raw
            .episode_id
            .map(|raw| sheeps_core::memory::EpisodeId::parse(&raw).map_err(domain_to_store))
            .transpose()?,
        observed_at: timestamp(raw.observed_at_ms)?,
        last_verified_at: raw.last_verified_at_ms.map(timestamp).transpose()?,
        stale_after: raw.stale_after_ms.map(timestamp).transpose()?,
        expires_at: raw.expires_at_ms.map(timestamp).transpose()?,
        supersedes_id: raw
            .supersedes_id
            .map(|raw| MemoryId::parse(&raw).map_err(|_| StoreError::Corrupt))
            .transpose()?,
        content_hash: ContentHash::from_hex(&raw.content_hash).map_err(domain_to_store)?,
        version: u32::try_from(raw.version).map_err(|_| StoreError::Corrupt)?,
        pinned,
        locked,
        created_at: timestamp(raw.created_at_ms)?,
        updated_at: timestamp(raw.updated_at_ms)?,
    };
    record.validate().map_err(domain_to_store)?;
    Ok(record)
}

pub(crate) fn timestamp(ms: i64) -> Result<Timestamp, StoreError> {
    Ok(Timestamp::from_millis(
        u64::try_from(ms).map_err(|_| StoreError::Corrupt)?,
    ))
}

pub(crate) fn domain_to_store(error: DomainError) -> StoreError {
    StoreError::InvalidValue(error.to_string())
}

pub(crate) fn load_record(
    connection: &Connection,
    id: MemoryId,
) -> Result<Option<MemoryRecord>, StoreError> {
    let sql = format!("SELECT {RECORD_COLUMNS} FROM memory_record WHERE id = ?1");
    connection
        .query_row(&sql, [id.to_string()], read_raw)
        .optional()
        .map_err(StoreError::from_sqlite)?
        .map(decode_record)
        .transpose()
}

fn find_by_hash(
    connection: &Connection,
    scope: &MemoryScope,
    hash: &ContentHash,
) -> Result<Option<MemoryRecord>, StoreError> {
    let sql = format!(
        "SELECT {RECORD_COLUMNS} FROM memory_record
         WHERE workspace_id = ?1 AND content_hash = ?2
           AND status NOT IN ('tombstoned', 'purged')
         LIMIT 1"
    );
    let hash = hash.to_string();
    let raw = connection
        .query_row(&sql, [scope.workspace().as_str(), hash.as_str()], read_raw)
        .optional()
        .map_err(StoreError::from_sqlite)?;
    raw.map(decode_record).transpose()
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn append_event(
    connection: &Connection,
    record: &MemoryRecord,
    action: MemoryAction,
    actor: &MemoryActor,
    before: Option<&ContentHash>,
    after: Option<&ContentHash>,
    reason: Option<&str>,
    run_id: Option<RunId>,
    approval_id: Option<&str>,
    policy_version: &str,
    now: Timestamp,
) -> Result<(), StoreError> {
    let event = MemoryEvent {
        event_id: EventId::from(Ulid::new()),
        record_id: record.id,
        action,
        actor: actor.clone(),
        before_hash: before.copied(),
        after_hash: after.copied(),
        reason: reason.map(str::to_owned),
        run_id,
        approval_id: approval_id.map(str::to_owned),
        policy_version: policy_version.to_owned(),
        created_at: now,
    };
    event.validate().map_err(domain_to_store)?;
    connection.execute(
        "INSERT INTO memory_event(
            event_id, record_id, action, actor_kind, actor_id, before_hash, after_hash,
            reason, run_id, approval_id, policy_version, created_at_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        rusqlite::params![
            event.event_id.to_string(),
            event.record_id.to_string(),
            event.action.as_str(),
            event.actor.kind(),
            event.actor.id(),
            event.before_hash.as_ref().map(ContentHash::to_string),
            event.after_hash.as_ref().map(ContentHash::to_string),
            event.reason,
            event.run_id.map(|run_id| run_id.to_string()),
            event.approval_id,
            event.policy_version,
            timestamp_to_ms(event.created_at)?,
        ],
    )?;
    Ok(())
}

pub(crate) fn mark_dirty(
    connection: &Connection,
    scope: &MemoryScope,
    now: Timestamp,
) -> Result<(), StoreError> {
    connection.execute(
        "INSERT INTO memory_projection_dirty(workspace_id, scope_key, marked_at_ms)
         VALUES (?1, ?2, ?3)
         ON CONFLICT(workspace_id, scope_key)
         DO UPDATE SET marked_at_ms = excluded.marked_at_ms",
        rusqlite::params![
            scope.workspace().as_str(),
            scope.key(),
            timestamp_to_ms(now)?
        ],
    )?;
    Ok(())
}

pub(crate) fn timestamp_to_ms(timestamp: Timestamp) -> Result<i64, StoreError> {
    i64::try_from(timestamp.as_millis())
        .map_err(|_| StoreError::InvalidValue("timestamp".to_owned()))
}

fn insert_record(connection: &Connection, record: &MemoryRecord) -> Result<(), StoreError> {
    let tags = json_text(&record.tags)?;
    connection.execute(
        "INSERT INTO memory_record(
            id, workspace_id, channel_id, sheep_id, scope_kind, kind, subject, body, tags,
            status, trust, confidence, verification, source_kind, source_id, run_id, episode_id,
            observed_at_ms, last_verified_at_ms, stale_after_ms, expires_at_ms, supersedes_id,
            content_hash, version, pinned, locked, created_at_ms, updated_at_ms
         ) VALUES (
            :id, :workspace, :channel, :sheep, :scope_kind, :kind, :subject, :body, :tags,
            :status, :trust, :confidence, :verification, :source_kind, :source_id, :run_id,
            :episode_id, :observed_at, :last_verified_at, :stale_after, :expires_at,
            :supersedes_id, :content_hash, :version, :pinned, :locked, :created_at, :updated_at
         )",
        rusqlite::named_params! {
            ":id": record.id.to_string(),
            ":workspace": record.scope.workspace().as_str(),
            ":channel": record.scope.channel().map(|id| id.as_str()),
            ":sheep": record.scope.sheep().map(|id| id.as_str()),
            ":scope_kind": record.scope.kind().as_str(),
            ":kind": record.kind.as_str(),
            ":subject": record.subject,
            ":body": record.body,
            ":tags": tags,
            ":status": record.status.as_str(),
            ":trust": record.trust.as_str(),
            ":confidence": record.confidence.as_u8(),
            ":verification": record.verification.as_str(),
            ":source_kind": record.origin.kind(),
            ":source_id": record.origin.id(),
            ":run_id": record.run_id.map(|id| id.to_string()),
            ":episode_id": record.episode_id.map(|id| id.to_string()),
            ":observed_at": timestamp_to_ms(record.observed_at)?,
            ":last_verified_at": optional_ms(record.last_verified_at)?,
            ":stale_after": optional_ms(record.stale_after)?,
            ":expires_at": optional_ms(record.expires_at)?,
            ":supersedes_id": record.supersedes_id.map(|id| id.to_string()),
            ":content_hash": record.content_hash.to_string(),
            ":version": record.version,
            ":pinned": if record.pinned { 1_i64 } else { 0_i64 },
            ":locked": if record.locked { 1_i64 } else { 0_i64 },
            ":created_at": timestamp_to_ms(record.created_at)?,
            ":updated_at": timestamp_to_ms(record.updated_at)?,
        },
    )?;
    Ok(())
}

pub(crate) fn update_record(
    connection: &Connection,
    record: &MemoryRecord,
) -> Result<(), StoreError> {
    let tags = json_text(&record.tags)?;
    connection.execute(
        "UPDATE memory_record SET
            subject = :subject, body = :body, tags = :tags, status = :status,
            trust = :trust, confidence = :confidence, verification = :verification,
            last_verified_at_ms = :last_verified_at, stale_after_ms = :stale_after,
            expires_at_ms = :expires_at, content_hash = :content_hash,
            version = :version, pinned = :pinned, locked = :locked,
            updated_at_ms = :updated_at
         WHERE id = :id",
        rusqlite::named_params! {
            ":id": record.id.to_string(),
            ":subject": record.subject,
            ":body": record.body,
            ":tags": tags,
            ":status": record.status.as_str(),
            ":trust": record.trust.as_str(),
            ":confidence": record.confidence.as_u8(),
            ":verification": record.verification.as_str(),
            ":last_verified_at": optional_ms(record.last_verified_at)?,
            ":stale_after": optional_ms(record.stale_after)?,
            ":expires_at": optional_ms(record.expires_at)?,
            ":content_hash": record.content_hash.to_string(),
            ":version": record.version,
            ":pinned": if record.pinned { 1_i64 } else { 0_i64 },
            ":locked": if record.locked { 1_i64 } else { 0_i64 },
            ":updated_at": timestamp_to_ms(record.updated_at)?,
        },
    )?;
    Ok(())
}

fn optional_ms(value: Option<Timestamp>) -> Result<Option<i64>, StoreError> {
    value.map(timestamp_to_ms).transpose()
}

fn insert_version(
    connection: &Connection,
    record: &MemoryRecord,
    actor: &MemoryActor,
) -> Result<(), StoreError> {
    let created_by = actor.id().unwrap_or_else(|| actor.kind().to_owned());
    connection.execute(
        "INSERT INTO memory_record_version(
            record_id, version, subject, body, tags, content_hash, created_at_ms, created_by
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        rusqlite::params![
            record.id.to_string(),
            record.version,
            record.subject,
            record.body,
            json_text(&record.tags)?,
            record.content_hash.to_string(),
            timestamp_to_ms(record.updated_at)?,
            created_by,
        ],
    )?;
    Ok(())
}

impl Store {
    /// Creates a record idempotently by content hash inside one transaction.
    pub fn create_memory(
        &mut self,
        request: NewMemory,
        context: MemoryWriteContext,
    ) -> Result<CreateMemoryOutcome, StoreError> {
        context.validate().map_err(domain_to_store)?;
        let record = MemoryRecord::create(request).map_err(domain_to_store)?;
        record.validate().map_err(domain_to_store)?;
        let transaction = self.transaction()?;

        if let Some(existing) = find_by_hash(&transaction, &record.scope, &record.content_hash)? {
            transaction.commit()?;
            return Ok(CreateMemoryOutcome {
                record: existing,
                created: false,
            });
        }

        if let Some(previous_id) = record.supersedes_id {
            let mut previous =
                load_record(&transaction, previous_id)?.ok_or(StoreError::NotFound("memory"))?;
            if previous.scope != record.scope {
                return Err(StoreError::InvalidValue(
                    "supersede requires the same scope".to_owned(),
                ));
            }
            if previous.status == MemoryStatus::Purged {
                return Err(StoreError::InvalidValue(
                    "cannot supersede a purged record".to_owned(),
                ));
            }
            let before = previous.content_hash;
            if previous
                .transition(MemoryStatus::Stale, record.created_at)
                .map_err(domain_to_store)?
            {
                update_record(&transaction, &previous)?;
                append_event(
                    &transaction,
                    &previous,
                    MemoryAction::Superseded,
                    &context.actor,
                    Some(&before),
                    Some(&previous.content_hash),
                    Some("superseded by a newer record"),
                    context.run_id,
                    None,
                    &context.policy_version,
                    record.created_at,
                )?;
            }
        }

        insert_record(&transaction, &record)?;
        insert_version(&transaction, &record, &context.actor)?;
        append_event(
            &transaction,
            &record,
            MemoryAction::Created,
            &context.actor,
            None,
            Some(&record.content_hash),
            None,
            context.run_id.or(record.run_id),
            None,
            &context.policy_version,
            record.created_at,
        )?;
        mark_dirty(&transaction, &record.scope, record.created_at)?;
        transaction.commit()?;
        Ok(CreateMemoryOutcome {
            record,
            created: true,
        })
    }

    /// Applies a content revision and appends a new immutable version.
    pub fn revise_memory(
        &mut self,
        id: MemoryId,
        revision: MemoryRevision,
        context: MemoryWriteContext,
        reason: Option<&str>,
        now: Timestamp,
    ) -> Result<MemoryRecord, StoreError> {
        context.validate().map_err(domain_to_store)?;
        let transaction = self.transaction()?;
        let mut record = load_record(&transaction, id)?.ok_or(StoreError::NotFound("memory"))?;
        let before = record.content_hash;
        if !record
            .apply_revision(revision, now)
            .map_err(domain_to_store)?
        {
            transaction.commit()?;
            return Ok(record);
        }
        update_record(&transaction, &record)?;
        insert_version(&transaction, &record, &context.actor)?;
        append_event(
            &transaction,
            &record,
            MemoryAction::Revised,
            &context.actor,
            Some(&before),
            Some(&record.content_hash),
            reason,
            context.run_id,
            None,
            &context.policy_version,
            now,
        )?;
        mark_dirty(&transaction, &record.scope, now)?;
        transaction.commit()?;
        Ok(record)
    }

    /// Records a human verification decision.
    pub fn verify_memory(
        &mut self,
        id: MemoryId,
        verification: Verification,
        context: MemoryWriteContext,
        now: Timestamp,
    ) -> Result<MemoryRecord, StoreError> {
        context.validate().map_err(domain_to_store)?;
        if !context.actor.is_human() {
            return Err(StoreError::InvalidValue(
                "verification requires a human actor".to_owned(),
            ));
        }
        let transaction = self.transaction()?;
        let mut record = load_record(&transaction, id)?.ok_or(StoreError::NotFound("memory"))?;
        if !record
            .verify(&context.actor, verification, now)
            .map_err(domain_to_store)?
        {
            transaction.commit()?;
            return Ok(record);
        }
        update_record(&transaction, &record)?;
        append_event(
            &transaction,
            &record,
            MemoryAction::Verified,
            &context.actor,
            Some(&record.content_hash),
            Some(&record.content_hash),
            None,
            context.run_id,
            None,
            &context.policy_version,
            now,
        )?;
        mark_dirty(&transaction, &record.scope, now)?;
        transaction.commit()?;
        Ok(record)
    }

    /// Moves a record through an allowed lifecycle transition.
    pub fn set_memory_status(
        &mut self,
        id: MemoryId,
        status: MemoryStatus,
        context: MemoryWriteContext,
        reason: Option<&str>,
        now: Timestamp,
    ) -> Result<MemoryRecord, StoreError> {
        context.validate().map_err(domain_to_store)?;
        let transaction = self.transaction()?;
        let mut record = load_record(&transaction, id)?.ok_or(StoreError::NotFound("memory"))?;
        if status == MemoryStatus::Purged {
            return Err(StoreError::InvalidValue(
                "use purge_memory to remove a body".to_owned(),
            ));
        }
        if status == MemoryStatus::Tombstoned && record.locked {
            return Err(StoreError::InvalidValue(
                "locked memory must be unlocked before forget".to_owned(),
            ));
        }
        if !record.transition(status, now).map_err(domain_to_store)? {
            transaction.commit()?;
            return Ok(record);
        }
        update_record(&transaction, &record)?;
        append_event(
            &transaction,
            &record,
            MemoryAction::StatusChanged,
            &context.actor,
            Some(&record.content_hash),
            Some(&record.content_hash),
            reason,
            context.run_id,
            None,
            &context.policy_version,
            now,
        )?;
        mark_dirty(&transaction, &record.scope, now)?;
        transaction.commit()?;
        Ok(record)
    }

    /// Tombstones a record for quarantine. The body is retained until purge.
    pub fn forget_memory(
        &mut self,
        id: MemoryId,
        context: MemoryWriteContext,
        reason: Option<&str>,
        now: Timestamp,
    ) -> Result<MemoryRecord, StoreError> {
        context.validate().map_err(domain_to_store)?;
        if !context.actor.is_human() {
            return Err(StoreError::InvalidValue(
                "forget requires a human actor".to_owned(),
            ));
        }
        let transaction = self.transaction()?;
        let mut record = load_record(&transaction, id)?.ok_or(StoreError::NotFound("memory"))?;
        if !record.forget(now).map_err(domain_to_store)? {
            transaction.commit()?;
            return Ok(record);
        }
        update_record(&transaction, &record)?;
        append_event(
            &transaction,
            &record,
            MemoryAction::Forgotten,
            &context.actor,
            Some(&record.content_hash),
            Some(&record.content_hash),
            reason,
            context.run_id,
            None,
            &context.policy_version,
            now,
        )?;
        mark_dirty(&transaction, &record.scope, now)?;
        transaction.commit()?;
        Ok(record)
    }

    /// Removes the body of a tombstoned record while preserving audit metadata.
    pub fn purge_memory(
        &mut self,
        id: MemoryId,
        context: MemoryWriteContext,
        reason: Option<&str>,
        now: Timestamp,
    ) -> Result<MemoryRecord, StoreError> {
        context.validate().map_err(domain_to_store)?;
        if !context.actor.is_human() {
            return Err(StoreError::InvalidValue(
                "purge requires a human actor".to_owned(),
            ));
        }
        let transaction = self.transaction()?;
        let mut record = load_record(&transaction, id)?.ok_or(StoreError::NotFound("memory"))?;
        let before = record.content_hash;
        record.purge(now).map_err(domain_to_store)?;
        update_record(&transaction, &record)?;
        transaction.execute(
            "DELETE FROM memory_record_version WHERE record_id = ?1",
            [record.id.to_string()],
        )?;
        append_event(
            &transaction,
            &record,
            MemoryAction::Purged,
            &context.actor,
            Some(&before),
            Some(&record.content_hash),
            reason,
            context.run_id,
            None,
            &context.policy_version,
            now,
        )?;
        mark_dirty(&transaction, &record.scope, now)?;
        transaction.commit()?;
        Ok(record)
    }

    /// Adds an append-only relation between two records in the same workspace.
    pub fn link_memory(
        &mut self,
        from_id: MemoryId,
        to_id: MemoryId,
        relation: MemoryRelation,
        context: MemoryWriteContext,
        now: Timestamp,
    ) -> Result<MemoryLink, StoreError> {
        context.validate().map_err(domain_to_store)?;
        let transaction = self.transaction()?;
        let from = load_record(&transaction, from_id)?.ok_or(StoreError::NotFound("memory"))?;
        let to = load_record(&transaction, to_id)?.ok_or(StoreError::NotFound("memory"))?;
        if from.scope.workspace() != to.scope.workspace() {
            return Err(StoreError::InvalidValue(
                "memory links cannot cross workspaces".to_owned(),
            ));
        }
        transaction.execute(
            "INSERT OR IGNORE INTO memory_link(from_id, to_id, relation, created_at_ms)
             VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![
                from_id.to_string(),
                to_id.to_string(),
                relation.as_str(),
                timestamp_to_ms(now)?,
            ],
        )?;
        append_event(
            &transaction,
            &from,
            MemoryAction::Linked,
            &context.actor,
            Some(&from.content_hash),
            Some(&from.content_hash),
            Some(relation.as_str()),
            context.run_id,
            None,
            &context.policy_version,
            now,
        )?;
        transaction.commit()?;
        Ok(MemoryLink {
            from_id,
            to_id,
            relation,
            created_at: now,
        })
    }

    /// Loads one record.
    pub fn get_memory(&self, id: MemoryId) -> Result<Option<MemoryRecord>, StoreError> {
        load_record(self.connection(), id)
    }

    /// Loads the append-only event history for one record.
    pub fn memory_events(&self, id: MemoryId) -> Result<Vec<MemoryEvent>, StoreError> {
        memory_events(self.connection(), id)
    }
}

impl ReaderStore {
    /// Loads one record through a read-only connection.
    pub fn get_memory(&self, id: MemoryId) -> Result<Option<MemoryRecord>, StoreError> {
        load_record(self.connection(), id)
    }

    /// Loads the append-only event history through a read-only connection.
    pub fn memory_events(&self, id: MemoryId) -> Result<Vec<MemoryEvent>, StoreError> {
        memory_events(self.connection(), id)
    }
}

fn memory_events(connection: &Connection, id: MemoryId) -> Result<Vec<MemoryEvent>, StoreError> {
    let mut statement = connection.prepare(
        "SELECT event_id, record_id, action, actor_kind, actor_id, before_hash, after_hash,
                reason, run_id, approval_id, policy_version, created_at_ms
         FROM memory_event WHERE record_id = ?1
         ORDER BY created_at_ms ASC, event_id ASC",
    )?;
    let rows = statement.query_map([id.to_string()], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, Option<String>>(4)?,
            row.get::<_, Option<String>>(5)?,
            row.get::<_, Option<String>>(6)?,
            row.get::<_, Option<String>>(7)?,
            row.get::<_, Option<String>>(8)?,
            row.get::<_, Option<String>>(9)?,
            row.get::<_, String>(10)?,
            row.get::<_, i64>(11)?,
        ))
    })?;
    let mut events = Vec::new();
    for row in rows {
        let (
            event_id,
            record_id,
            action,
            actor_kind,
            actor_id,
            before_hash,
            after_hash,
            reason,
            run_id,
            approval_id,
            policy_version,
            created_at_ms,
        ) = row?;
        let event = MemoryEvent {
            event_id: EventId::from(Ulid::from_string(&event_id).map_err(|_| StoreError::Corrupt)?),
            record_id: MemoryId::parse(&record_id).map_err(|_| StoreError::Corrupt)?,
            action: MemoryAction::parse(&action).map_err(domain_to_store)?,
            actor: MemoryActor::from_parts(&actor_kind, actor_id.as_deref())
                .map_err(domain_to_store)?,
            before_hash: before_hash
                .map(|hash| ContentHash::from_hex(&hash).map_err(domain_to_store))
                .transpose()?,
            after_hash: after_hash
                .map(|hash| ContentHash::from_hex(&hash).map_err(domain_to_store))
                .transpose()?,
            reason,
            run_id: run_id
                .map(|raw| RunId::parse(&raw).map_err(|_| StoreError::Corrupt))
                .transpose()?,
            approval_id,
            policy_version,
            created_at: timestamp(created_at_ms)?,
        };
        event.validate().map_err(domain_to_store)?;
        events.push(event);
    }
    Ok(events)
}

/// Reads the projection source set for one exact scope.
pub(crate) fn list_for_projection(
    connection: &Connection,
    scope: &MemoryScope,
) -> Result<Vec<MemoryRecord>, StoreError> {
    let sql = format!(
        "SELECT {RECORD_COLUMNS} FROM memory_record
         WHERE workspace_id = ?1 AND scope_kind = ?2
           AND (?3 IS NULL OR channel_id = ?3)
           AND (?4 IS NULL OR sheep_id = ?4)
           AND status IN ('active', 'stale', 'candidate')
         ORDER BY
           CASE status WHEN 'active' THEN 0 WHEN 'stale' THEN 1 ELSE 2 END,
           pinned DESC, confidence DESC, updated_at_ms DESC, id ASC"
    );
    let mut statement = connection.prepare(&sql)?;
    let rows = statement.query_map(
        rusqlite::params![
            scope.workspace().as_str(),
            scope.kind().as_str(),
            scope.channel().map(|id| id.as_str()),
            scope.sheep().map(|id| id.as_str()),
        ],
        read_raw,
    )?;
    let mut records = Vec::new();
    for row in rows {
        records.push(decode_record(row?)?);
    }
    Ok(records)
}
