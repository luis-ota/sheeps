//! Episode persistence: one durable learning boundary per run.

use rusqlite::{Connection, OptionalExtension};
use sheeps_core::hash::ContentHash;
use sheeps_core::ids::RunId;
use sheeps_core::memory::{
    ChannelId, CreateEpisodeOutcome, Episode, EpisodeFilter, EpisodeId, EpisodeOutcome,
    EpisodeSeal, NewEpisode, SheepId, WorkspaceId,
};
use sheeps_core::time::Timestamp;

use crate::StoreError;
use crate::memory::records::{domain_to_store, timestamp, timestamp_to_ms};
use crate::reader::ReaderStore;
use crate::validation::{json_text, parse_json};
use crate::writer::Store;

const EPISODE_COLUMNS: &str = "
    id, run_id, attempt, workspace_id, channel_id, sheep_id, goal, plan_hash, outcome,
    policy_version, model, provider, cost_json, transcript_ref, transcript_hash,
    artifacts_json, checks_json, failures_json, lessons_json, open_threads_json,
    started_at_ms, ended_at_ms, sealed_at_ms, retention_class";

struct RawEpisodeRow {
    id: String,
    run_id: String,
    attempt: i64,
    workspace_id: String,
    channel_id: Option<String>,
    sheep_id: String,
    goal: String,
    plan_hash: Option<String>,
    outcome: String,
    policy_version: String,
    model: Option<String>,
    provider: Option<String>,
    cost_json: String,
    transcript_ref: Option<String>,
    transcript_hash: Option<String>,
    artifacts_json: String,
    checks_json: String,
    failures_json: String,
    lessons_json: String,
    open_threads_json: String,
    started_at_ms: i64,
    ended_at_ms: i64,
    sealed_at_ms: Option<i64>,
    retention_class: String,
}

fn read_raw(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawEpisodeRow> {
    Ok(RawEpisodeRow {
        id: row.get(0)?,
        run_id: row.get(1)?,
        attempt: row.get(2)?,
        workspace_id: row.get(3)?,
        channel_id: row.get(4)?,
        sheep_id: row.get(5)?,
        goal: row.get(6)?,
        plan_hash: row.get(7)?,
        outcome: row.get(8)?,
        policy_version: row.get(9)?,
        model: row.get(10)?,
        provider: row.get(11)?,
        cost_json: row.get(12)?,
        transcript_ref: row.get(13)?,
        transcript_hash: row.get(14)?,
        artifacts_json: row.get(15)?,
        checks_json: row.get(16)?,
        failures_json: row.get(17)?,
        lessons_json: row.get(18)?,
        open_threads_json: row.get(19)?,
        started_at_ms: row.get(20)?,
        ended_at_ms: row.get(21)?,
        sealed_at_ms: row.get(22)?,
        retention_class: row.get(23)?,
    })
}

fn decode(raw: RawEpisodeRow) -> Result<Episode, StoreError> {
    let episode = Episode {
        id: EpisodeId::parse(&raw.id).map_err(domain_to_store)?,
        run_id: RunId::parse(&raw.run_id).map_err(|_| StoreError::Corrupt)?,
        attempt: u32::try_from(raw.attempt).map_err(|_| StoreError::Corrupt)?,
        workspace: WorkspaceId::new(raw.workspace_id).map_err(domain_to_store)?,
        channel: raw
            .channel_id
            .map(ChannelId::new)
            .transpose()
            .map_err(domain_to_store)?,
        sheep: SheepId::new(raw.sheep_id).map_err(domain_to_store)?,
        goal: raw.goal,
        plan_hash: raw
            .plan_hash
            .map(|hash| ContentHash::from_hex(&hash).map_err(domain_to_store))
            .transpose()?,
        outcome: EpisodeOutcome::parse(&raw.outcome).map_err(domain_to_store)?,
        policy_version: raw.policy_version,
        model: raw.model,
        provider: raw.provider,
        cost: parse_json(&raw.cost_json, "episode cost")?,
        transcript_ref: raw.transcript_ref,
        transcript_hash: raw
            .transcript_hash
            .map(|hash| ContentHash::from_hex(&hash).map_err(domain_to_store))
            .transpose()?,
        artifacts: parse_json(&raw.artifacts_json, "episode artifacts")?,
        checks: parse_json(&raw.checks_json, "episode checks")?,
        failures: parse_json(&raw.failures_json, "episode failures")?,
        lessons: parse_json(&raw.lessons_json, "episode lessons")?,
        open_threads: parse_json(&raw.open_threads_json, "episode open threads")?,
        started_at: timestamp(raw.started_at_ms)?,
        ended_at: timestamp(raw.ended_at_ms)?,
        sealed_at: raw.sealed_at_ms.map(timestamp).transpose()?,
        retention_class: raw.retention_class,
    };
    episode.validate().map_err(domain_to_store)?;
    Ok(episode)
}

fn load_episode(connection: &Connection, id: EpisodeId) -> Result<Option<Episode>, StoreError> {
    let sql = format!("SELECT {EPISODE_COLUMNS} FROM episode WHERE id = ?1");
    connection
        .query_row(&sql, [id.to_string()], read_raw)
        .optional()
        .map_err(StoreError::from_sqlite)?
        .map(decode)
        .transpose()
}

fn load_episode_by_run(
    connection: &Connection,
    run_id: RunId,
) -> Result<Option<Episode>, StoreError> {
    let sql = format!("SELECT {EPISODE_COLUMNS} FROM episode WHERE run_id = ?1");
    connection
        .query_row(&sql, [run_id.to_string()], read_raw)
        .optional()
        .map_err(StoreError::from_sqlite)?
        .map(decode)
        .transpose()
}

fn insert_episode(connection: &Connection, episode: &Episode) -> Result<(), StoreError> {
    connection.execute(
        "INSERT INTO episode(
            id, run_id, attempt, workspace_id, channel_id, sheep_id, goal, plan_hash, outcome,
            policy_version, model, provider, cost_json, transcript_ref, transcript_hash,
            artifacts_json, checks_json, failures_json, lessons_json, open_threads_json,
            started_at_ms, ended_at_ms, sealed_at_ms, retention_class
         ) VALUES (
            :id, :run_id, :attempt, :workspace, :channel, :sheep, :goal, :plan_hash, :outcome,
            :policy_version, :model, :provider, :cost, :transcript_ref, :transcript_hash,
            :artifacts, :checks, :failures, :lessons, :open_threads,
            :started_at, :ended_at, :sealed_at, :retention_class
         )",
        rusqlite::named_params! {
            ":id": episode.id.to_string(),
            ":run_id": episode.run_id.to_string(),
            ":attempt": episode.attempt,
            ":workspace": episode.workspace.as_str(),
            ":channel": episode.channel.as_ref().map(|id| id.as_str()),
            ":sheep": episode.sheep.as_str(),
            ":goal": episode.goal,
            ":plan_hash": episode.plan_hash.as_ref().map(ContentHash::to_string),
            ":outcome": episode.outcome.as_str(),
            ":policy_version": episode.policy_version,
            ":model": episode.model,
            ":provider": episode.provider,
            ":cost": json_text(&episode.cost)?,
            ":transcript_ref": episode.transcript_ref,
            ":transcript_hash": episode.transcript_hash.as_ref().map(ContentHash::to_string),
            ":artifacts": json_text(&episode.artifacts)?,
            ":checks": json_text(&episode.checks)?,
            ":failures": json_text(&episode.failures)?,
            ":lessons": json_text(&episode.lessons)?,
            ":open_threads": json_text(&episode.open_threads)?,
            ":started_at": timestamp_to_ms(episode.started_at)?,
            ":ended_at": timestamp_to_ms(episode.ended_at)?,
            ":sealed_at": episode.sealed_at.map(timestamp_to_ms).transpose()?,
            ":retention_class": episode.retention_class,
        },
    )?;
    Ok(())
}

impl Store {
    /// Writes the episode header at a terminal run state, idempotently.
    pub fn create_episode(
        &mut self,
        request: NewEpisode,
    ) -> Result<CreateEpisodeOutcome, StoreError> {
        let episode = Episode::create(request).map_err(domain_to_store)?;
        episode.validate().map_err(domain_to_store)?;
        let transaction = self.transaction()?;
        if let Some(existing) = load_episode_by_run(&transaction, episode.run_id)? {
            transaction.commit()?;
            return Ok(CreateEpisodeOutcome {
                episode: existing,
                created: false,
            });
        }
        insert_episode(&transaction, &episode)?;
        transaction.commit()?;
        Ok(CreateEpisodeOutcome {
            episode,
            created: true,
        })
    }

    /// Attaches the debrief report and seals the episode. Idempotent.
    pub fn seal_episode(
        &mut self,
        id: EpisodeId,
        report: EpisodeSeal,
        now: Timestamp,
    ) -> Result<Episode, StoreError> {
        let transaction = self.transaction()?;
        let mut episode = load_episode(&transaction, id)?.ok_or(StoreError::NotFound("episode"))?;
        if !episode.seal(report, now).map_err(domain_to_store)? {
            transaction.commit()?;
            return Ok(episode);
        }
        transaction.execute(
            "UPDATE episode SET
                failures_json = ?2, lessons_json = ?3, open_threads_json = ?4, sealed_at_ms = ?5
             WHERE id = ?1",
            rusqlite::params![
                id.to_string(),
                json_text(&episode.failures)?,
                json_text(&episode.lessons)?,
                json_text(&episode.open_threads)?,
                timestamp_to_ms(now)?,
            ],
        )?;
        transaction.commit()?;
        Ok(episode)
    }

    /// Loads one episode.
    pub fn get_episode(&self, id: EpisodeId) -> Result<Option<Episode>, StoreError> {
        load_episode(self.connection(), id)
    }

    /// Loads the episode owned by one run.
    pub fn episode_for_run(&self, run_id: RunId) -> Result<Option<Episode>, StoreError> {
        load_episode_by_run(self.connection(), run_id)
    }

    /// Lists episodes for a workspace, newest first.
    pub fn list_episodes(&self, filter: EpisodeFilter) -> Result<Vec<Episode>, StoreError> {
        list_episodes(self.connection(), filter)
    }
}

impl ReaderStore {
    /// Loads one episode through a read-only connection.
    pub fn get_episode(&self, id: EpisodeId) -> Result<Option<Episode>, StoreError> {
        load_episode(self.connection(), id)
    }

    /// Loads the episode owned by one run.
    pub fn episode_for_run(&self, run_id: RunId) -> Result<Option<Episode>, StoreError> {
        load_episode_by_run(self.connection(), run_id)
    }

    /// Lists episodes for a workspace, newest first.
    pub fn list_episodes(&self, filter: EpisodeFilter) -> Result<Vec<Episode>, StoreError> {
        list_episodes(self.connection(), filter)
    }
}

fn list_episodes(
    connection: &Connection,
    filter: EpisodeFilter,
) -> Result<Vec<Episode>, StoreError> {
    filter.validate().map_err(domain_to_store)?;
    let sql = format!(
        "SELECT {EPISODE_COLUMNS} FROM episode
         WHERE workspace_id = ?1 AND (?2 IS NULL OR sheep_id = ?2)
         ORDER BY ended_at_ms DESC, id ASC
         LIMIT ?3"
    );
    let mut statement = connection.prepare(&sql)?;
    let rows = statement.query_map(
        rusqlite::params![
            filter.workspace.as_str(),
            filter.sheep.as_ref().map(|id| id.as_str()),
            i64::from(filter.limit),
        ],
        read_raw,
    )?;
    let mut episodes = Vec::new();
    for row in rows {
        episodes.push(decode(row?)?);
    }
    Ok(episodes)
}
