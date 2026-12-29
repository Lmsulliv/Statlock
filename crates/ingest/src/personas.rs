//! Steam personas: display names and avatars for account ids.
//!
//! Optional: without a STEAM_API_KEY nothing is fetched and the app shows bare ids.
//! Steam's quota has nothing to do with deadlock-api's, so this traffic has its own
//! token bucket and never spends the deadlock-api budget.

use std::collections::HashMap;

use chrono::{DateTime, TimeDelta, Utc};
use rusqlite::Connection;
use rusqlite::types::Value;
use serde::Deserialize;
use tracker::config::Config;
use tracker::db::query_all;
use tracker::http::{Client, HttpGet, archive_response};
use tracker::paths::steam_stamp_path;
use tracker::ratelimit::TokenBucket;
use tracker::time::to_iso;

use crate::Result;
use crate::accounts::to_steamid64;

const SUMMARIES_URL: &str = "https://api.steampowered.com/ISteamUser/GetPlayerSummaries/v0002/";
/// A persona is fetched again once it is this old.
pub const REFRESH_AGE_S: i64 = 14 * 24 * 3600;
pub const MAX_PER_CYCLE: usize = 500;
/// Steam's documented limit for one call.
pub const BATCH_SIZE: usize = 100;
const STEAM_REQUESTS_PER_SECOND: f64 = 1.0;

#[derive(Deserialize, Default)]
#[serde(default)]
struct Summaries {
    response: Players,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Players {
    players: Vec<Player>,
}

#[derive(Deserialize)]
struct Player {
    steamid: String,
    personaname: Option<String>,
    avatarfull: Option<String>,
}

/// `refresh_personas` with the real Steam client, or nothing at all without a key.
pub fn refresh_personas_if_configured(conn: &Connection, config: &Config, now: DateTime<Utc>) -> Result<usize> {
    let Some(api_key) = &config.steam_api_key else {
        tracing::debug!("personas: STEAM_API_KEY not set; skipping");
        return Ok(0);
    };
    let bucket = TokenBucket::new(STEAM_REQUESTS_PER_SECOND, Some(steam_stamp_path(config)));
    refresh_personas(conn, &Client::new(bucket, None), api_key, now)
}

/// Look up the accounts without a fresh persona. Returns how many got a real name.
///
/// Personas are a nicety, so a failed call leaves its accounts due for the next run
/// instead of stopping maintenance.
pub fn refresh_personas(conn: &Connection, client: &dyn HttpGet, api_key: &str, now: DateTime<Utc>) -> Result<usize> {
    let due = due_account_ids(conn, &to_iso(now - TimeDelta::seconds(REFRESH_AGE_S)))?;
    if due.is_empty() {
        return Ok(0);
    }
    let fetched_at = to_iso(now);
    let mut resolved = 0;
    for batch in due.chunks(BATCH_SIZE) {
        let ids = batch.iter().map(|&id| to_steamid64(id).to_string()).collect::<Vec<_>>().join(",");
        let response = match client.get(&format!("{SUMMARIES_URL}?key={api_key}&steamids={ids}")) {
            Ok(response) => response,
            Err(e) => {
                tracing::warn!("personas: network error, stopping cycle ({e})");
                break;
            }
        };
        // The archived URL never holds the key.
        let safe_url = format!("{SUMMARIES_URL}?key=***&steamids={ids}");
        archive_response(conn, &safe_url, response.status, &response.body, &fetched_at)?;
        if response.status != 200 {
            tracing::warn!(
                "personas: GetPlayerSummaries HTTP {}; {} account(s) stay due",
                response.status,
                batch.len()
            );
            continue;
        }
        match serde_json::from_str::<Summaries>(&response.body) {
            Ok(summaries) => resolved += store_personas(conn, batch, summaries.response.players, &fetched_at)?,
            Err(e) => tracing::warn!("personas: unusable 200 body ({e}); {} account(s) stay due", batch.len()),
        }
    }
    tracing::info!("personas: resolved {resolved} of {} due account(s)", due.len());
    Ok(resolved)
}

/// Accounts seen in matches whose persona is missing or older than `cutoff`, missing
/// ones first. An id of 0 or below is an anonymized player, whom Steam doesn't know.
fn due_account_ids(conn: &Connection, cutoff: &str) -> rusqlite::Result<Vec<i64>> {
    query_all(
        conn,
        "SELECT account_id FROM (
           SELECT DISTINCT mp.account_id AS account_id, sp.fetched_at AS fetched_at
             FROM match_players mp
             LEFT JOIN steam_personas sp ON sp.account_id = mp.account_id
            WHERE mp.account_id > 0
              AND (sp.account_id IS NULL OR sp.fetched_at < ?)
         )
         ORDER BY (fetched_at IS NOT NULL), fetched_at
         LIMIT ?",
        &[Value::from(cutoff.to_string()), Value::from(MAX_PER_CYCLE as i64)],
        |row| row.get(0),
    )
}

/// Write one row per account asked for. An account Steam left out (a private or deleted
/// profile) gets NULLs, so that it is not asked for again every night.
fn store_personas(conn: &Connection, batch: &[i64], players: Vec<Player>, fetched_at: &str) -> rusqlite::Result<usize> {
    let by_steamid: HashMap<&str, &Player> = players.iter().map(|p| (p.steamid.as_str(), p)).collect();
    let mut resolved = 0;
    let tx = conn.unchecked_transaction()?;
    for &account_id in batch {
        let player = by_steamid.get(to_steamid64(account_id).to_string().as_str());
        resolved += usize::from(player.is_some());
        tx.execute(
            "INSERT INTO steam_personas(account_id, persona_name, avatar_url, fetched_at)
             VALUES (?, ?, ?, ?)
             ON CONFLICT(account_id) DO UPDATE SET
               persona_name = excluded.persona_name,
               avatar_url   = excluded.avatar_url,
               fetched_at   = excluded.fetched_at",
            (
                account_id,
                player.and_then(|p| p.personaname.as_deref()),
                player.and_then(|p| p.avatarfull.as_deref()),
                fetched_at,
            ),
        )?;
    }
    tx.commit()?;
    Ok(resolved)
}
