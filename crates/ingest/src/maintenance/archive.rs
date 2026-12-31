//! One-time clean-ups that bring an old database to the deduplicated, compressed
//! archive layout. Run from the command line, never on a schedule.
//!
//! Each works in small commits, so SQLite's single write lock is never held for long.
//! They can be stopped at any time: the next run does what is left, or nothing.

use rusqlite::types::Value;
use rusqlite::{Connection, OptionalExtension};
use tracker::db::{placeholders, query_all};
use tracker::http::BASE_URL;
use tracker::rawstore;

use crate::Result;
use crate::drain::STORED_ONLY;

pub const BATCH_SIZE: usize = 500;

/// Delete archived match-metadata bodies that `matches.raw_json` also holds. A body
/// whose match was never stored, or was stored without one, is kept: it is the only
/// copy, and `reprocess-archive` recovers from it. Returns the rows removed.
pub fn prune_metadata_archive(conn: &Connection, batch_size: usize) -> Result<usize> {
    let mut total = 0;
    loop {
        let ids = duplicate_metadata_ids(conn, batch_size)?;
        if ids.is_empty() {
            break;
        }
        let sql = format!("DELETE FROM raw_api_responses WHERE id IN ({})", placeholders(ids.len()));
        total += conn.execute(&sql, rusqlite::params_from_iter(&ids))?;
    }
    if total > 0 {
        tracing::info!("prune-archive: removed {total} duplicate metadata body(ies)");
    }
    Ok(total)
}

fn duplicate_metadata_ids(conn: &Connection, limit: usize) -> rusqlite::Result<Vec<i64>> {
    query_all(
        conn,
        "SELECT r.id FROM raw_api_responses r
          WHERE r.status_code = 200 AND r.url LIKE '%/v1/matches/%/metadata%'
            AND EXISTS (SELECT 1 FROM matches m
                         WHERE replace(r.url, ?, '') = ? || m.match_id || '/metadata'
                           AND m.raw_json IS NOT NULL AND length(m.raw_json) > 0)
          LIMIT ?",
        &[
            Value::from(STORED_ONLY.to_string()),
            Value::from(format!("{BASE_URL}/v1/matches/")),
            Value::from(limit as i64),
        ],
        |row| row.get(0),
    )
}

/// Compress every `matches.raw_json` still stored as TEXT. Returns the rows compressed.
pub fn compress_legacy_raw_json(conn: &Connection) -> Result<usize> {
    let total = compress_text_column(conn, "matches", "match_id", "raw_json")?;
    if total > 0 {
        tracing::info!("compress-raw-json: compressed {total} legacy raw_json row(s)");
    }
    Ok(total)
}

/// Compress every archived response still stored as TEXT. Returns the rows compressed.
pub fn compress_response_archive(conn: &Connection) -> Result<usize> {
    let total = compress_text_column(conn, "raw_api_responses", "id", "body")?;
    if total > 0 {
        tracing::info!("compress-archive: compressed {total} archived response(s)");
    }
    Ok(total)
}

/// Compress the bodies of one table. A compressed body is a BLOB, so a finished row is not
/// found again.
///
/// Compressing takes far longer than writing, so it happens outside any transaction, and
/// each row is its own commit. The website's writes only ever wait for one row.
fn compress_text_column(conn: &Connection, table: &str, key: &str, column: &str) -> Result<usize> {
    // Ids only: the bodies would not fit in memory together.
    let ids: Vec<i64> =
        query_all(conn, &format!("SELECT {key} FROM {table} WHERE typeof({column}) = 'text'"), &[], |row| row.get(0))?;
    let mut read = conn.prepare(&format!("SELECT {column} FROM {table} WHERE {key} = ?"))?;
    // The type is checked again because another run may have got here first.
    let mut write =
        conn.prepare(&format!("UPDATE {table} SET {column} = ?1 WHERE {key} = ?2 AND typeof({column}) = 'text'"))?;
    let mut total = 0;
    for id in ids {
        let body = read.query_row([id], |row| Ok(rawstore::load(row.get_ref(0)?))).optional()?.transpose()?;
        if let Some(body) = body.flatten() {
            total += write.execute((rawstore::dump(&body), id))?;
        }
    }
    Ok(total)
}
