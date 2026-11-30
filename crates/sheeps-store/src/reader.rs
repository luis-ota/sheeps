//! Short read-only readers. They never create a database or apply migrations.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension};
use sheeps_core::ids::{BotId, RunId};

use crate::StoreError;
use crate::account_model::{
    AccountPoolRecord, AccountRecord, PoolInspection, PoolWaitStateRecord, RoutingEventRecord,
    WaitTicketRecord,
};
use crate::connection::{open_reader_connection, prepare_reader_path};
use crate::health::{self, HealthReport};
use crate::model::{
    ApprovalRecord, ArtifactRecord, BotRecord, RunAttemptRecord, RunFilter, RunRecord,
    SettingRecord, StoredEvent, TimelinePage,
};
use crate::repositories::{
    get_approval, get_artifact, get_attempt, get_bot, get_run, get_setting, list_all_bots,
    list_artifacts, list_bots, list_pool_accounts, list_runs, load_account, load_pool,
    map_wait_ticket, timeline,
};

fn row_u64(row: &rusqlite::Row<'_>, index: usize) -> rusqlite::Result<u64> {
    row.get::<_, i64>(index).map(|value| value as u64)
}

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

    /// Every bot, oldest first, without taking the writer lock.
    pub fn list_all_bots(&self, include_archived: bool) -> Result<Vec<BotRecord>, StoreError> {
        list_all_bots(&self.connection, include_archived)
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

    pub fn account(&self, account_id: &str) -> Result<AccountRecord, StoreError> {
        load_account(&self.connection, account_id)
    }

    pub fn list_accounts(
        &self,
        engine: Option<&str>,
        provider: Option<&str>,
        include_removed: bool,
    ) -> Result<Vec<AccountRecord>, StoreError> {
        let mut sql = String::from(
            "SELECT a.account_id FROM account_identity a
             JOIN pool_membership m ON m.account_id = a.account_id WHERE 1 = 1",
        );
        let mut params: Vec<rusqlite::types::Value> = Vec::new();
        if let Some(engine) = engine {
            sql.push_str(" AND a.engine = ?");
            params.push(rusqlite::types::Value::Text(engine.to_owned()));
        }
        if let Some(provider) = provider {
            sql.push_str(" AND a.provider = ?");
            params.push(rusqlite::types::Value::Text(provider.to_owned()));
        }
        if !include_removed {
            sql.push_str(" AND a.state <> 'removed'");
        }
        sql.push_str(" ORDER BY a.engine, a.provider, m.priority, a.account_id");
        let mut statement = self.connection.prepare(&sql)?;
        let ids = statement
            .query_map(rusqlite::params_from_iter(params), |row| {
                row.get::<_, String>(0)
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        ids.iter()
            .map(|account_id| load_account(&self.connection, account_id))
            .collect()
    }

    pub fn pool(&self, pool_id: &str) -> Result<AccountPoolRecord, StoreError> {
        load_pool(&self.connection, pool_id)
    }

    pub fn list_pools(&self) -> Result<Vec<AccountPoolRecord>, StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT pool_id, engine, provider, policy_version, selection_cycle, generation,
                created_at_ms, updated_at_ms FROM account_pool ORDER BY engine, provider",
        )?;
        statement
            .query_map([], |row| {
                Ok(AccountPoolRecord {
                    pool_id: row.get(0)?,
                    engine: row.get(1)?,
                    provider: row.get(2)?,
                    policy_version: row.get(3)?,
                    selection_cycle: row_u64(row, 4)?,
                    generation: row_u64(row, 5)?,
                    created_at_ms: row.get(6)?,
                    updated_at_ms: row.get(7)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(StoreError::from_sqlite)
    }

    pub fn inspect_pool(&self, pool_id: &str) -> Result<PoolInspection, StoreError> {
        let pool = load_pool(&self.connection, pool_id)?;
        let accounts = list_pool_accounts(&self.connection, pool_id)?;
        let wait_state = self
            .connection
            .query_row(
                "SELECT pool_id, eligibility_class, generation, next_check_at_ms, updated_at_ms
                 FROM pool_wait_state WHERE pool_id = ?1",
                [pool_id],
                |row| {
                    Ok(PoolWaitStateRecord {
                        pool_id: row.get(0)?,
                        eligibility_class: row.get(1)?,
                        generation: row_u64(row, 2)?,
                        next_check_at_ms: row.get(3)?,
                        updated_at_ms: row.get(4)?,
                    })
                },
            )
            .optional()?;
        let mut statement = self.connection.prepare(
            "SELECT ticket_id, run_id, step_id, pool_id, reason, state,
                candidate_accounts_json, request_json, wake_at_ms, queue_priority,
                queued_at_ms, updated_at_ms, generation, probe_count, admitted_route_id,
                auto_continue_once
             FROM wait_ticket WHERE pool_id = ?1 AND state IN ('waiting', 'paused')
             ORDER BY queue_priority DESC, queued_at_ms, ticket_id",
        )?;
        let waiting_tickets = statement
            .query_map([pool_id], map_wait_ticket)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(PoolInspection {
            pool,
            accounts,
            wait_state,
            waiting_tickets,
        })
    }

    pub fn wait_ticket(&self, ticket_id: &str) -> Result<WaitTicketRecord, StoreError> {
        self.connection
            .query_row(
                "SELECT ticket_id, run_id, step_id, pool_id, reason, state,
                    candidate_accounts_json, request_json, wake_at_ms, queue_priority,
                    queued_at_ms, updated_at_ms, generation, probe_count, admitted_route_id,
                    auto_continue_once
                 FROM wait_ticket WHERE ticket_id = ?1",
                [ticket_id],
                map_wait_ticket,
            )
            .optional()
            .map_err(StoreError::from_sqlite)?
            .ok_or(StoreError::NotFound("wait ticket"))
    }

    pub fn routing_audit(
        &self,
        account_id: Option<&str>,
        pool_id: Option<&str>,
        limit: u32,
    ) -> Result<Vec<RoutingEventRecord>, StoreError> {
        if limit == 0 || limit > 500 {
            return Err(StoreError::InvalidValue(
                "limit must be between 1 and 500".to_owned(),
            ));
        }
        let mut sql = String::from(
            "SELECT seq, routing_event_id, account_id, pool_id, run_id, ticket_id, kind,
                payload_json, occurred_at_ms FROM routing_event WHERE 1 = 1",
        );
        let mut params: Vec<rusqlite::types::Value> = Vec::new();
        if let Some(account_id) = account_id {
            sql.push_str(" AND account_id = ?");
            params.push(rusqlite::types::Value::Text(account_id.to_owned()));
        }
        if let Some(pool_id) = pool_id {
            sql.push_str(" AND pool_id = ?");
            params.push(rusqlite::types::Value::Text(pool_id.to_owned()));
        }
        sql.push_str(" ORDER BY seq DESC LIMIT ?");
        params.push(rusqlite::types::Value::Integer(i64::from(limit)));
        let mut statement = self.connection.prepare(&sql)?;
        statement
            .query_map(rusqlite::params_from_iter(params), |row| {
                Ok(RoutingEventRecord {
                    seq: row.get(0)?,
                    routing_event_id: row.get(1)?,
                    account_id: row.get(2)?,
                    pool_id: row.get(3)?,
                    run_id: row.get(4)?,
                    ticket_id: row.get(5)?,
                    kind: row.get(6)?,
                    payload: crate::validation::parse_json(
                        &row.get::<_, String>(7)?,
                        "routing payload",
                    )
                    .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
                    occurred_at_ms: row.get(8)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(StoreError::from_sqlite)
    }
}

/// Opens, materializes the result and closes the connection before returning.
pub fn with_reader<T>(
    path: impl Into<PathBuf>,
    read: impl FnOnce(&ReaderStore) -> Result<T, StoreError>,
) -> Result<T, StoreError> {
    let reader = ReaderStore::open(path)?;
    read(&reader)
}

/// Probe for `doctor`: does not acquire the coordinator lock.
pub fn probe(path: impl Into<PathBuf>) -> Result<HealthReport, StoreError> {
    ReaderStore::open(path)?.health()
}
