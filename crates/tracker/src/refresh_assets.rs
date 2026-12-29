//! Refresh the hero, item and ability tables from the assets API: two requests, each
//! archived before it is parsed (hard rule 2). Give it `Client::for_deadlock_api`, so it
//! shares the worker's rate limit (hard rule 3).

use chrono::{DateTime, Utc};
use rusqlite::Connection;
use serde_json::Value;

use crate::http::{BASE_URL, HttpGet, NetworkError, archive_response};
use crate::reference::{load_abilities, load_heroes, load_items};
use crate::time::to_iso;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("database: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("network: {0}")]
    Network(#[from] NetworkError),
    #[error("{what} request failed: HTTP {status}")]
    Status { what: &'static str, status: u16 },
    #[error("{what} response is not a JSON list: {source}")]
    Json { what: &'static str, source: serde_json::Error },
}

/// What was loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Summary {
    pub heroes: usize,
    pub shop_items: usize,
    pub abilities: usize,
    /// Everything in the items response, weapons and other skipped entries included.
    pub item_entries: usize,
}

/// Fetch and load the assets into a migrated database. The heroes stay loaded when the
/// items request fails.
pub fn refresh_assets(conn: &Connection, client: &dyn HttpGet, now: DateTime<Utc>) -> Result<Summary, Error> {
    let fetched_at = to_iso(now);
    let heroes = fetch(conn, client, "heroes", &fetched_at)?;
    load_heroes(conn, &heroes, &fetched_at)?;

    let items = fetch(conn, client, "items", &fetched_at)?;
    load_items(conn, &items, &fetched_at)?;
    load_abilities(conn, &items, &fetched_at)?; // the same response, no extra request

    let of_type = |kind: &str| items.iter().filter(|entry| entry["type"] == kind).count();
    Ok(Summary {
        heroes: heroes.len(),
        shop_items: of_type("upgrade"),
        abilities: of_type("ability"),
        item_entries: items.len(),
    })
}

fn fetch(conn: &Connection, client: &dyn HttpGet, what: &'static str, fetched_at: &str) -> Result<Vec<Value>, Error> {
    let url = format!("{BASE_URL}/v1/assets/{what}");
    let response = client.get(&url)?;
    archive_response(conn, &url, response.status, &response.body, fetched_at)?;
    if response.status != 200 {
        return Err(Error::Status { what, status: response.status });
    }
    serde_json::from_str(&response.body).map_err(|source| Error::Json { what, source })
}
