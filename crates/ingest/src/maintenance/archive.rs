//! One-time clean-ups that bring an old database to the deduplicated, compressed
//! archive layout. Run from the command line, never on a schedule.
//!
//! Both work in batches, one transaction each, so SQLite's single write lock is never
//! held for long, and both do nothing on a second run.

use rusqlite::Connection;
use rusqlite::types::Value;
use tracker::db::{placeholders, query_all};
use tracker::http::BASE_URL;
use tracker::rawstore;

use crate::Result;
use crate::drain::STORED_ONLY;

pub const BATCH_SIZE: usize = 500;
/// Smaller, because each body is over 1 MB and is compressed inside the transaction. One
/// that outlasts the 5 s busy timeout makes writes on the website fail.
pub const COMPRESS_BATCH_SIZE: usize = 50;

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

/// Compress every `matches.raw_json` still stored as TEXT. A compressed body is a BLOB,
/// so converted rows drop out of the next batch. Returns the rows compressed.
pub fn compress_legacy_raw_json(conn: &Connection, batch_size: usize) -> Result<usize> {
    let mut total = 0;
    loop {
        // Ids only: a body is over 1 MB, so a whole batch of them would not fit in memory.
        let ids: Vec<i64> = query_all(
            conn,
            "SELECT match_id FROM matches WHERE typeof(raw_json) = 'text' LIMIT ?",
            &[Value::from(batch_size as i64)],
            |row| row.get(0),
        )?;
        if ids.is_empty() {
            break;
        }
        let tx = conn.unchecked_transaction()?;
        for id in &ids {
            let body: String =
                tx.query_row("SELECT raw_json FROM matches WHERE match_id = ?", [id], |row| row.get(0))?;
            tx.execute("UPDATE matches SET raw_json = ? WHERE match_id = ?", (rawstore::dump(&body), id))?;
        }
        tx.commit()?;
        total += ids.len();
    }
    if total > 0 {
        tracing::info!("compress-raw-json: compressed {total} legacy raw_json row(s)");
    }
    Ok(total)
}
