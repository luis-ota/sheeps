use rusqlite::Connection;

use super::{find_optional, parse_ulid, require_row};
use crate::StoreError;
use crate::connection::recover_expired_leases;
use crate::model::{LeaseRecord, NewLease, ReleaseLease};
use crate::validation::validate_text;
use crate::writer::Store;

fn map_lease(row: &rusqlite::Row<'_>) -> rusqlite::Result<LeaseRecord> {
    Ok(LeaseRecord {
        lease_id: parse_ulid(&row.get::<_, String>(0)?)
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
        resource_type: row.get(1)?,
        resource_key: row.get(2)?,
        owner: row.get(3)?,
        fencing_token: row.get::<_, i64>(4)? as u64,
        acquired_at_ms: row.get(5)?,
        expires_at_ms: row.get(6)?,
        released_at_ms: row.get(7)?,
    })
}

pub(crate) fn get_active_lease(
    connection: &Connection,
    resource_type: &str,
    resource_key: &str,
    now_ms: i64,
) -> Result<Option<LeaseRecord>, StoreError> {
    find_optional(
        connection,
        "SELECT lease_id, resource_type, resource_key, owner, fencing_token,
             acquired_at_ms, expires_at_ms, released_at_ms
         FROM leases WHERE resource_type = ?1 AND resource_key = ?2
           AND released_at_ms IS NULL AND expires_at_ms > ?3",
        rusqlite::params![resource_type, resource_key, now_ms],
        map_lease,
    )
}

fn insert_lease(
    transaction: &rusqlite::Transaction<'_>,
    lease: &NewLease,
) -> Result<LeaseRecord, StoreError> {
    crate::validation::validate_timestamp(lease.acquired_at_ms, "acquired_at_ms")?;
    crate::validation::validate_timestamp(lease.expires_at_ms, "expires_at_ms")?;
    if lease.expires_at_ms <= lease.acquired_at_ms {
        return Err(StoreError::InvalidValue(
            "lease must expire in the future".to_owned(),
        ));
    }
    if lease.fencing_token == 0 || lease.fencing_token > i64::MAX as u64 {
        return Err(StoreError::InvalidValue(
            "fencing_token fora do intervalo".to_owned(),
        ));
    }
    validate_text(&lease.resource_type, "resource_type", 128)?;
    validate_text(&lease.resource_key, "resource_key", 512)?;
    validate_text(&lease.owner, "owner", 256)?;
    recover_expired_leases(transaction, lease.acquired_at_ms)?;
    if get_active_lease(
        transaction,
        &lease.resource_type,
        &lease.resource_key,
        lease.acquired_at_ms,
    )?
    .is_some()
    {
        return Err(StoreError::Conflict(
            "resource already has an active lease".to_owned(),
        ));
    }
    let max_token: i64 = transaction.query_row(
        "SELECT COALESCE(MAX(fencing_token), 0) FROM leases
         WHERE resource_type = ?1 AND resource_key = ?2",
        [&lease.resource_type, &lease.resource_key],
        |row| row.get(0),
    )?;
    if lease.fencing_token <= max_token as u64 {
        return Err(StoreError::InvariantViolation(
            "fencing_token must increase".to_owned(),
        ));
    }
    transaction.execute(
        "INSERT INTO leases(lease_id, resource_type, resource_key, owner, fencing_token,
             acquired_at_ms, expires_at_ms, released_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL)",
        rusqlite::params![
            lease.lease_id.to_string(),
            lease.resource_type,
            lease.resource_key,
            lease.owner,
            lease.fencing_token as i64,
            lease.acquired_at_ms,
            lease.expires_at_ms
        ],
    )?;
    let record = find_optional(
        transaction,
        "SELECT lease_id, resource_type, resource_key, owner, fencing_token,
             acquired_at_ms, expires_at_ms, released_at_ms FROM leases WHERE lease_id = ?1",
        &[&lease.lease_id.to_string()],
        map_lease,
    )?;
    require_row(record, "lease")
}

impl Store {
    pub fn acquire_lease(&mut self, lease: NewLease) -> Result<LeaseRecord, StoreError> {
        let transaction = self.transaction()?;
        let record = insert_lease(&transaction, &lease)?;
        transaction.commit()?;
        Ok(record)
    }

    pub fn release_lease(&mut self, command: ReleaseLease) -> Result<LeaseRecord, StoreError> {
        crate::validation::validate_timestamp(command.released_at_ms, "released_at_ms")?;
        validate_text(&command.owner, "owner", 256)?;
        let transaction = self.transaction()?;
        let current = find_optional(
            &transaction,
            "SELECT lease_id, resource_type, resource_key, owner, fencing_token,
                 acquired_at_ms, expires_at_ms, released_at_ms FROM leases WHERE lease_id = ?1",
            &[&command.lease_id.to_string()],
            map_lease,
        )?;
        let current = require_row(current, "lease")?;
        if current.owner != command.owner {
            return Err(StoreError::Conflict(
                "owner cannot release the lease".to_owned(),
            ));
        }
        if current.released_at_ms.is_some() {
            return Err(StoreError::Conflict("lease already released".to_owned()));
        }
        if command.released_at_ms < current.acquired_at_ms {
            return Err(StoreError::InvalidValue(
                "release earlier than acquisition".to_owned(),
            ));
        }
        transaction.execute(
            "UPDATE leases SET released_at_ms = ?2 WHERE lease_id = ?1",
            rusqlite::params![command.lease_id.to_string(), command.released_at_ms],
        )?;
        let record = find_optional(
            &transaction,
            "SELECT lease_id, resource_type, resource_key, owner, fencing_token,
                 acquired_at_ms, expires_at_ms, released_at_ms FROM leases WHERE lease_id = ?1",
            &[&command.lease_id.to_string()],
            map_lease,
        )?;
        let record = require_row(record, "lease")?;
        transaction.commit()?;
        Ok(record)
    }

    pub fn get_active_lease(
        &self,
        resource_type: &str,
        resource_key: &str,
        now_ms: i64,
    ) -> Result<Option<LeaseRecord>, StoreError> {
        get_active_lease(self.connection(), resource_type, resource_key, now_ms)
    }
}
