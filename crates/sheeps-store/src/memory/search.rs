//! Scope-first lexical retrieval over FTS5.
//!
//! Filters are applied in SQL before BM25 ranking. The path never calls an
//! LLM, never returns a generated summary as a fact, and never exposes
//! tombstoned or purged records.

use rusqlite::Connection;
use rusqlite::types::Value;
use sheeps_core::memory::{MemoryPage, MemoryQuery};
use sheeps_core::time::Timestamp;

use crate::StoreError;
use crate::memory::records::{RECORD_COLUMNS_R, decode_record, domain_to_store, read_raw};
use crate::reader::ReaderStore;
use crate::writer::Store;

impl Store {
    /// Searches memory within an authorized readable set.
    pub fn search_memory(&self, query: MemoryQuery) -> Result<MemoryPage, StoreError> {
        let query = query.validate().map_err(domain_to_store)?;
        search(self.connection(), query)
    }
}

impl ReaderStore {
    /// Searches memory through a read-only connection.
    pub fn search_memory(&self, query: MemoryQuery) -> Result<MemoryPage, StoreError> {
        let query = query.validate().map_err(domain_to_store)?;
        search(self.connection(), query)
    }
}

fn search(connection: &Connection, query: MemoryQuery) -> Result<MemoryPage, StoreError> {
    let text = query
        .text
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty());
    let fts = match text {
        Some(text) => match fts_query(text) {
            Some(fts) => Some(fts),
            None => {
                return Ok(MemoryPage {
                    hits: Vec::new(),
                    has_more: false,
                });
            }
        },
        None => None,
    };

    let mut values: Vec<Value> = Vec::new();
    let mut clauses: Vec<String> = Vec::new();

    if let Some(fts) = &fts {
        clauses.push("memory_fts MATCH ?".to_owned());
        values.push(Value::Text(fts.clone()));
    }

    clauses.push("r.workspace_id = ?".to_owned());
    values.push(Value::Text(query.scope.workspace.as_str().to_owned()));

    let mut scope_parts = Vec::new();
    if query.scope.include_workspace {
        scope_parts.push("r.scope_kind = 'workspace'".to_owned());
    }
    for channel in &query.scope.channels {
        scope_parts.push("(r.scope_kind = 'channel' AND r.channel_id = ?)".to_owned());
        values.push(Value::Text(channel.as_str().to_owned()));
    }
    if let Some(sheep) = &query.scope.sheep {
        scope_parts.push("(r.scope_kind = 'sheep' AND r.sheep_id = ?)".to_owned());
        values.push(Value::Text(sheep.as_str().to_owned()));
    }
    if scope_parts.is_empty() {
        return Ok(MemoryPage {
            hits: Vec::new(),
            has_more: false,
        });
    }
    clauses.push(format!("({})", scope_parts.join(" OR ")));

    let status_placeholders = placeholders(query.statuses.len());
    clauses.push(format!("r.status IN ({status_placeholders})"));
    for status in &query.statuses {
        values.push(Value::Text(status.as_str().to_owned()));
    }

    if !query.kinds.is_empty() {
        let kind_placeholders = placeholders(query.kinds.len());
        clauses.push(format!("r.kind IN ({kind_placeholders})"));
        for kind in &query.kinds {
            values.push(Value::Text(kind.as_str().to_owned()));
        }
    }

    match query.verification {
        Some(verification) => {
            clauses.push("r.verification = ?".to_owned());
            values.push(Value::Text(verification.as_str().to_owned()));
        }
        None => clauses.push("r.verification <> 'rejected'".to_owned()),
    }

    if let Some(since) = query.since {
        clauses.push("r.updated_at_ms >= ?".to_owned());
        values.push(Value::Integer(timestamp_ms(since)?));
    }
    if let Some(until) = query.until {
        clauses.push("r.updated_at_ms <= ?".to_owned());
        values.push(Value::Integer(timestamp_ms(until)?));
    }

    let lexical = fts.is_some();
    let from = if lexical {
        "memory_fts JOIN memory_record r ON r.rowid = memory_fts.rowid"
    } else {
        "memory_record r"
    };
    let snippet = if lexical {
        "snippet(memory_fts, -1, '[', ']', '…', 16), bm25(memory_fts)"
    } else {
        "'' AS snippet, NULL AS rank"
    };
    let order = if lexical {
        "bm25(memory_fts) ASC, r.pinned DESC, r.confidence DESC, r.updated_at_ms DESC, r.id ASC"
    } else {
        "r.pinned DESC, r.confidence DESC, r.updated_at_ms DESC, r.id ASC"
    };
    let limit = i64::from(query.limit) + 1;
    values.push(Value::Integer(limit));
    values.push(Value::Integer(i64::from(query.offset)));

    let sql = format!(
        "SELECT {RECORD_COLUMNS_R}, {snippet}
         FROM {from}
         WHERE {where_clause}
         ORDER BY {order}
         LIMIT ? OFFSET ?",
        where_clause = clauses.join(" AND "),
    );

    let mut statement = connection.prepare(&sql)?;
    let rows = statement.query_map(rusqlite::params_from_iter(values.iter()), |row| {
        Ok((
            read_raw(row)?,
            row.get::<_, String>(28)?,
            row.get::<_, Option<f64>>(29)?,
        ))
    })?;
    let mut hits = Vec::new();
    let mut has_more = false;
    for row in rows {
        let (raw, snippet, rank) = row?;
        if hits.len() >= query.limit as usize {
            has_more = true;
            break;
        }
        hits.push(sheeps_core::memory::MemoryHit {
            record: decode_record(raw)?,
            snippet,
            rank,
        });
    }
    Ok(MemoryPage { hits, has_more })
}

fn placeholders(count: usize) -> String {
    std::iter::repeat_n("?", count)
        .collect::<Vec<_>>()
        .join(", ")
}

fn timestamp_ms(timestamp: Timestamp) -> Result<i64, StoreError> {
    i64::try_from(timestamp.as_millis())
        .map_err(|_| StoreError::InvalidValue("timestamp".to_owned()))
}

/// Builds a deterministic AND query from safe tokens.
pub(crate) fn fts_query(text: &str) -> Option<String> {
    let tokens: Vec<String> = text
        .split_whitespace()
        .map(|token| {
            token
                .chars()
                .filter(|character| character.is_alphanumeric() || *character == '_')
                .collect::<String>()
                .to_lowercase()
        })
        .filter(|token| !token.is_empty())
        .take(16)
        .map(|token| format!("\"{token}\""))
        .collect();
    if tokens.is_empty() {
        None
    } else {
        Some(tokens.join(" AND "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fts_query_quotes_tokens_and_drops_punctuation() {
        assert_eq!(
            fts_query("deploy: edge!"),
            Some("\"deploy\" AND \"edge\"".to_owned())
        );
        assert_eq!(fts_query("  ***  "), None);
        assert_eq!(fts_query("naïve"), Some("\"naïve\"".to_owned()));
    }
}
