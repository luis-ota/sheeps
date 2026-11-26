use super::*;

impl Store {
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
        let mut statement = self.connection().prepare(&sql)?;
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
                    payload: parse_json(&row.get::<_, String>(7)?, "routing payload")
                        .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?,
                    occurred_at_ms: row.get(8)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(StoreError::from_sqlite)
    }
}
