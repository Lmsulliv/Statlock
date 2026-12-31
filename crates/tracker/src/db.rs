//! Database connection and small query helpers.

use std::path::Path;
use std::time::Duration;

use chrono::{DateTime, Utc};
use rusqlite::types::Value;
use rusqlite::{Connection, Row, params_from_iter};

use crate::time::parse_instant;

/// How long a second writer waits for the first.
pub const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// The most memory one connection keeps database pages in, in KiB. A population scan
/// revisits the same pages, and with SQLite's default of 2 MB it reads them again and
/// again. More than 16 MB measured no faster. Pages are allocated as they are used, so a
/// small query still costs little.
const PAGE_CACHE_KIB: i64 = 16 * 1024;

/// Open a SQLite connection with sane defaults.
///
/// Foreign keys are OFF by default in SQLite and must be enabled per connection.
/// WAL (write-ahead logging) lets readers and one writer work at the same time, and
/// the 5 s busy timeout makes a second writer wait instead of failing at once with
/// "database is locked". The timeout comes first so the WAL switch itself waits too.
pub fn connect(path: impl AsRef<Path>) -> rusqlite::Result<Connection> {
    let conn = Connection::open(path)?;
    conn.busy_timeout(BUSY_TIMEOUT)?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "foreign_keys", true)?;
    // A negative size means KiB instead of pages.
    conn.pragma_update(None, "cache_size", -PAGE_CACHE_KIB)?;
    // Queries are assembled from scope clauses, so there are more distinct
    // statements than the default cache of 16 holds.
    conn.set_prepared_statement_cache_capacity(64);
    Ok(conn)
}

/// Every row of a query, mapped. For SQL assembled at run time, whose parameters
/// are collected in a `Vec<Value>`.
pub fn query_all<T>(
    conn: &Connection,
    sql: &str,
    params: &[Value],
    map: impl FnMut(&Row<'_>) -> rusqlite::Result<T>,
) -> rusqlite::Result<Vec<T>> {
    let mut statement = conn.prepare_cached(sql)?;
    statement.query_map(params_from_iter(params), map)?.collect()
}

/// `?,?,?` for an `IN (...)` list of `n` values.
pub fn placeholders(n: usize) -> String {
    vec!["?"; n].join(",")
}

/// A TEXT timestamp column as an instant.
pub fn get_instant(row: &Row<'_>, column: &str) -> rusqlite::Result<DateTime<Utc>> {
    let text: String = row.get(column)?;
    parse_instant(&text)
        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e)))
}
