//! Internal repositories. No SQLite type crosses the public API.

mod accounts;
#[cfg(test)]
mod accounts_tests;
mod approvals;
mod artifacts;
mod attempts;
mod bots;
mod browser_state;
mod capataz;
mod chat_artifacts;
mod chat_delivery;
mod chat_gates;
mod chat_queue;
mod chat_reconcile;
mod chat_sessions;
mod chat_support;
mod chat_timeline;
mod chat_turn;
#[cfg(test)]
mod corrupt_rows_tests;
mod events;
mod leases;
mod plugins;
mod runs;
mod schedules;
mod secrets;
mod settings;

pub(crate) use accounts::*;
pub(crate) use approvals::*;
pub(crate) use artifacts::*;
pub(crate) use bots::*;
pub(crate) use events::*;
pub(crate) use runs::*;
pub(crate) use settings::*;

use rusqlite::OptionalExtension;
use sheeps_core::ids::{BotId, RunId};
use sheeps_core::model::RunState;

use crate::StoreError;
use crate::model::EventKind;
use crate::validation::{parse_json, validate_text, validate_ulid};

pub(crate) fn parse_bot_id(raw: &str) -> Result<BotId, StoreError> {
    BotId::parse(raw).map_err(|_| StoreError::Corrupt)
}

pub(crate) fn parse_run_id(raw: &str) -> Result<RunId, StoreError> {
    RunId::parse(raw).map_err(|_| StoreError::Corrupt)
}

pub(crate) fn parse_ulid(raw: &str) -> Result<ulid::Ulid, StoreError> {
    validate_ulid(raw, "persisted id")?;
    ulid::Ulid::from_string(raw).map_err(|_| StoreError::Corrupt)
}

pub(crate) fn parse_run_state(raw: &str) -> Result<RunState, StoreError> {
    match raw {
        "queued" => Ok(RunState::Queued),
        "provisioning" => Ok(RunState::Provisioning),
        "starting" => Ok(RunState::Starting),
        "running" => Ok(RunState::Running),
        "waiting_approval" => Ok(RunState::WaitingApproval),
        "blocked_human" => Ok(RunState::BlockedHuman),
        "needs_review" => Ok(RunState::NeedsReview),
        "succeeded" => Ok(RunState::Succeeded),
        "failed" => Ok(RunState::Failed),
        "cancelled" => Ok(RunState::Cancelled),
        "unknown" => Ok(RunState::Unknown),
        _ => Err(StoreError::Corrupt),
    }
}

pub(crate) fn parse_event_kind(raw: &str) -> Result<EventKind, StoreError> {
    match raw {
        "run_state_changed" => Ok(EventKind::RunStateChanged),
        "approval_requested" => Ok(EventKind::ApprovalRequested),
        "note" => Ok(EventKind::Note),
        _ => Err(StoreError::Corrupt),
    }
}

pub(crate) fn page_limit(limit: u32) -> Result<i64, StoreError> {
    if !(1..=500).contains(&limit) {
        return Err(StoreError::InvalidValue(
            "limit must be between 1 and 500".to_owned(),
        ));
    }
    Ok(i64::from(limit))
}

pub(crate) fn require_row<T>(value: Option<T>, resource: &'static str) -> Result<T, StoreError> {
    value.ok_or(StoreError::NotFound(resource))
}

pub(crate) fn optional_json(
    raw: Option<String>,
    field: &str,
) -> Result<Option<serde_json::Value>, StoreError> {
    raw.map(|raw| parse_json(&raw, field)).transpose()
}

pub(crate) fn validate_optional_text(
    value: Option<&str>,
    field: &str,
    max_len: usize,
) -> Result<(), StoreError> {
    if let Some(value) = value {
        validate_text(value, field, max_len)?;
    }
    Ok(())
}

pub(crate) fn find_optional<T>(
    connection: &rusqlite::Connection,
    sql: &str,
    params: &[&dyn rusqlite::ToSql],
    map: impl FnOnce(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
) -> Result<Option<T>, StoreError> {
    connection
        .query_row(sql, params, map)
        .optional()
        .map_err(StoreError::from_sqlite)
}
