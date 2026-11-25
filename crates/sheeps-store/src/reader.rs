//! Leitores read-only curtos. Nunca criam banco nem aplicam migrations.

use std::path::{Path, PathBuf};

use rusqlite::Connection;
use sheeps_core::ids::{BotId, RunId};

use crate::StoreError;
use crate::connection::{open_reader_connection, prepare_reader_path};
use crate::health::{self, HealthReport};
use crate::model::{
    ApprovalRecord, ArtifactRecord, BotRecord, RunAttemptRecord, RunFilter, RunRecord,
    SettingRecord, StoredEvent, TimelinePage,
};
use crate::repositories::{
    get_approval, get_artifact, get_attempt, get_bot, get_run, get_setting, list_artifacts,
    list_bots, list_runs, timeline,
};

pub struct ReaderStore {
    path: PathBuf,
    connection: Connection,
}

impl std::fmt::Debug for ReaderStore {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ReaderStore")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl ReaderStore {
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, StoreError> {
        let path = prepare_reader_path(&path.into())?;
        let connection = open_reader_connection(&path)?;
        Ok(Self { path, connection })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn connection(&self) -> &Connection {
        &self.connection
    }

    pub fn health(&self) -> Result<HealthReport, StoreError> {
        health::health(&self.connection)
    }

    pub fn get_bot(&self, bot_id: BotId) -> Result<BotRecord, StoreError> {
        get_bot(&self.connection, bot_id)
    }

    pub fn list_bots(&self, limit: u32, offset: u32) -> Result<Vec<BotRecord>, StoreError> {
        list_bots(&self.connection, limit, offset)
    }

    pub fn get_run(&self, run_id: RunId) -> Result<RunRecord, StoreError> {
        get_run(&self.connection, run_id)
    }

    pub fn list_runs(&self, filter: RunFilter) -> Result<Vec<RunRecord>, StoreError> {
        list_runs(&self.connection, &filter)
    }

    pub fn get_attempt(&self, attempt_id: ulid::Ulid) -> Result<RunAttemptRecord, StoreError> {
        get_attempt(&self.connection, attempt_id)
    }

    pub fn timeline(
        &self,
        run_id: RunId,
        page: &TimelinePage,
    ) -> Result<Vec<StoredEvent>, StoreError> {
        timeline(&self.connection, run_id, page)
    }

    pub fn get_approval(&self, approval_id: ulid::Ulid) -> Result<ApprovalRecord, StoreError> {
        get_approval(&self.connection, approval_id)
    }

    pub fn get_artifact(&self, artifact_id: ulid::Ulid) -> Result<ArtifactRecord, StoreError> {
        get_artifact(&self.connection, artifact_id)
    }

    pub fn list_artifacts(
        &self,
        run_id: RunId,
        limit: u32,
    ) -> Result<Vec<ArtifactRecord>, StoreError> {
        list_artifacts(&self.connection, run_id, limit)
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<SettingRecord>, StoreError> {
        get_setting(&self.connection, key)
    }
}

/// Abre, materializa o resultado e fecha a conexão antes de retornar.
pub fn with_reader<T>(
    path: impl Into<PathBuf>,
    read: impl FnOnce(&ReaderStore) -> Result<T, StoreError>,
) -> Result<T, StoreError> {
    let reader = ReaderStore::open(path)?;
    read(&reader)
}

/// Sonda para `doctor`: não adquire o lock do coordenador.
pub fn probe(path: impl Into<PathBuf>) -> Result<HealthReport, StoreError> {
    ReaderStore::open(path)?.health()
}
