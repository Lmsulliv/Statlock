//! Discovery: which matches a tracked account has played.
//!
//! One match-history call per account. New matches are queued with INSERT OR IGNORE, so
//! running it again, or two tracked players sharing a match, queues nothing twice. The
//! high-water mark (`sync_state.last_match_id`) is the newest match already seen.

use std::collections::BTreeMap;

use chrono::{DateTime, TimeDelta, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;
use tracker::http::{BASE_URL, HttpGet, archive_response, rate_limit_wait_s};
use tracker::modes::reports;
use tracker::time::{Clock, to_iso};

use crate::Result;
use crate::maintenance::baselines::yield_to_discovery;
use crate::parse::{int, mode_text, start_time_iso};
use crate::ranks::upsert_ranks_from_history;

// How soon an account is checked again depends on when it last played, so the calls per
// cycle follow the number of active accounts and not the size of the registry
// (docs/ingestion-spec.md, "Activity-aware cadence").
const ACTIVE_WINDOW_S: i64 = 48 * 3600;
const IDLE_WINDOW_S: i64 = 14 * 24 * 3600;
pub const INTERVAL_ACTIVE_S: i64 = 30 * 60;
pub const INTERVAL_IDLE_S: i64 = 6 * 3600;
pub const INTERVAL_DORMANT_S: i64 = 24 * 3600;

/// The next try after a failed first import, whose owner is looking at an empty page.
pub const FIRST_IMPORT_RETRY_S: i64 = 5 * 60;

/// The least wait after a 429. Much shorter than the usual interval: the quota is a sliding
/// window, so room comes back bit by bit, and a refused call costs next to nothing.
pub const RATE_LIMITED_RETRY_S: i64 = 5 * 60;

/// How many matches of a first import are urgent. About an hour of draining, and what a
/// new user looks at first; the older rest waits as 'backfill' behind everyone's new games.
pub const PRIORITY_IMPORT_COUNT: usize = 50;
const FRESH_PRIORITY: i64 = 1;

/// Fetch one account's match history and queue what is new. Returns how many are new.
///
/// A visit that fails, whether without a response, with an error status or with an
/// unusable body, is not a sync: it only schedules the next try, and returns 0.
pub fn discover_account(conn: &Connection, client: &dyn HttpGet, account_id: i64, now: DateTime<Utc>) -> Result<i64> {
    let state = sync_state(conn, account_id)?;
    let url = format!("{BASE_URL}/v1/players/{account_id}/match-history");
    let fetched_at = to_iso(now);
    let response = match client.get(&url) {
        Ok(response) => response,
        Err(e) => {
            tracing::warn!("discovery: account {account_id} network error ({e})");
            return failed_visit(conn, account_id, &state, now);
        }
    };
    archive_response(conn, &url, response.status, &response.body, &fetched_at)?;
    if response.status != 200 {
        tracing::warn!("discovery: account {account_id} history HTTP {}", response.status);
        if response.status == 429 {
            let wait_s = rate_limit_wait_s(&response, 0.0).clamp(RATE_LIMITED_RETRY_S as f64, INTERVAL_ACTIVE_S as f64);
            // Twice the wait, so that this account is asked about before baselines go on.
            yield_to_discovery(conn, 2.0 * wait_s, now)?;
            return retry_in(conn, account_id, wait_s as i64, now);
        }
        return failed_visit(conn, account_id, &state, now);
    }

    let Some(history) = parse_history(&response.body, account_id) else {
        return failed_visit(conn, account_id, &state, now);
    };
    let match_ids: Vec<i64> = history.iter().filter_map(|game| int(game, "match_id")).collect();
    let new_ids = unqueued(conn, &match_ids, state.high_water)?;
    let max_seen = match_ids.iter().copied().max().unwrap_or(0).max(state.high_water);

    let tx = conn.unchecked_transaction()?;
    queue_matches(&tx, account_id, &new_ids, &match_ids, &state, &fetched_at)?;
    // Every game, not only the new ones: it is the same payload, and writing the old rows
    // again picks up anything the API has corrected.
    for game in &history {
        upsert_summary(&tx, account_id, game, &fetched_at)?;
    }
    let ranked = upsert_ranks_from_history(&tx, account_id, &history)?;
    let next_at = next_discovery_at(&tx, account_id, max_seen > state.high_water, now)?;
    tx.execute(
        "UPDATE sync_state SET last_match_id = ?, last_synced_at = ?, next_discovery_at = ? WHERE account_id = ?",
        (max_seen, &fetched_at, &next_at, account_id),
    )?;
    tx.commit()?;
    tracing::info!(
        "discovery: account {account_id} found {} new match(es), {ranked} rank row(s), high-water {max_seen}, next {next_at}",
        new_ids.len()
    );
    Ok(new_ids.len() as i64)
}

/// Schedule the next try. Left as "due now", a failing account would be fetched on every
/// pass of the loop.
fn failed_visit(conn: &Connection, account_id: i64, state: &SyncState, now: DateTime<Utc>) -> Result<i64> {
    let wait_s = if state.first_import { FIRST_IMPORT_RETRY_S } else { INTERVAL_ACTIVE_S };
    retry_in(conn, account_id, wait_s, now)
}

fn retry_in(conn: &Connection, account_id: i64, wait_s: i64, now: DateTime<Utc>) -> Result<i64> {
    conn.execute("UPDATE sync_state SET next_discovery_at = ? WHERE account_id = ?", (after(now, wait_s), account_id))?;
    Ok(0)
}

/// `discover_account` for every tracked account: account id -> new matches. It ignores
/// the schedule, as the manual "catch up now" run wants, but still updates it.
pub fn discover_all(conn: &Connection, client: &dyn HttpGet, clock: &dyn Clock) -> Result<BTreeMap<i64, i64>> {
    let accounts = account_ids(conn, "SELECT account_id FROM tracked_accounts", [])?;
    accounts.into_iter().map(|id| Ok((id, discover_account(conn, client, id, clock.now())?))).collect()
}

/// `discover_account` for the accounts whose next check is due or was asked for.
/// Never-synced accounts are left to the runner, which imports them at once.
pub fn discover_due(conn: &Connection, client: &dyn HttpGet, clock: &dyn Clock) -> Result<BTreeMap<i64, i64>> {
    let due = account_ids(
        conn,
        "SELECT account_id FROM sync_state
         WHERE last_synced_at IS NOT NULL
           AND (next_discovery_at IS NULL OR next_discovery_at <= ?
                OR account_id IN (SELECT account_id FROM discovery_requests))",
        [to_iso(clock.now())],
    )?;
    let mut found = BTreeMap::new();
    for account_id in due {
        found.insert(account_id, discover_account(conn, client, account_id, clock.now())?);
        // Answered even if the fetch failed: that already scheduled a retry, and keeping
        // the request would repeat it on every pass.
        conn.execute("DELETE FROM discovery_requests WHERE account_id = ?", [account_id])?;
    }
    Ok(found)
}

fn account_ids(conn: &Connection, sql: &str, params: impl rusqlite::Params) -> Result<Vec<i64>> {
    let ids = conn.prepare(sql)?.query_map(params, |row| row.get(0))?.collect::<rusqlite::Result<_>>()?;
    Ok(ids)
}

struct SyncState {
    high_water: i64,
    first_import: bool,
}

fn sync_state(conn: &Connection, account_id: i64) -> Result<SyncState> {
    let state = conn
        .query_row("SELECT last_match_id, last_synced_at FROM sync_state WHERE account_id = ?", [account_id], |row| {
            Ok(SyncState {
                high_water: row.get::<_, Option<i64>>(0)?.unwrap_or(0),
                first_import: row.get::<_, Option<String>>(1)?.is_none(),
            })
        })
        .optional()?;
    Ok(state.unwrap_or(SyncState { high_water: 0, first_import: true }))
}

/// The rows of a history body, or None for the empty, truncated or error-shaped body that
/// a 200 sometimes carries.
fn parse_history(body: &str, account_id: i64) -> Option<Vec<Value>> {
    match serde_json::from_str(body) {
        Ok(Value::Array(rows)) => Some(rows),
        Ok(_) => {
            tracing::warn!("discovery: account {account_id} history body was not a list");
            None
        }
        Err(e) => {
            tracing::warn!("discovery: account {account_id} malformed history body ({e})");
            None
        }
    }
}

/// The matches of a history to queue, newest first: all above the high-water mark, and
/// any below it that are neither queued nor stored. The API sometimes lists a match only
/// after newer ones, and the mark alone would skip it for good.
fn unqueued(conn: &Connection, match_ids: &[i64], high_water: i64) -> Result<Vec<i64>> {
    let mut known = conn.prepare_cached(
        "SELECT EXISTS (SELECT 1 FROM fetch_queue WHERE match_id = ?1)
             OR EXISTS (SELECT 1 FROM matches WHERE match_id = ?1)",
    )?;
    let mut ids = Vec::new();
    for id in match_ids {
        if *id > high_water || !known.query_row([id], |row| row.get::<_, bool>(0))? {
            ids.push(*id);
        }
    }
    ids.sort_unstable_by(|a, b| b.cmp(a));
    Ok(ids)
}

/// Queue `new_ids`. The older part of a first import, and old matches found late, are
/// backfill. OR IGNORE lets the first discoverer win: a match queued through another
/// account keeps its owner and priority.
fn queue_matches(
    conn: &Connection,
    account_id: i64,
    new_ids: &[i64],
    history_ids: &[i64],
    state: &SyncState,
    discovered_at: &str,
) -> Result<()> {
    let mut insert = conn.prepare_cached(
        "INSERT OR IGNORE INTO fetch_queue(match_id, discovered_at, status, priority, discovered_for_account)
         VALUES (?, ?, ?, ?, ?)",
    )?;
    let mut newest_first = history_ids.to_vec();
    newest_first.sort_unstable_by(|a, b| b.cmp(a));
    // The oldest match that is still urgent when it is not simply newer than the last visit.
    let oldest_urgent = newest_first.get(PRIORITY_IMPORT_COUNT - 1).copied().unwrap_or(i64::MIN);
    for match_id in new_ids {
        let since_last_visit = !state.first_import && *match_id > state.high_water;
        let (status, priority) =
            if since_last_visit || *match_id >= oldest_urgent { ("pending", FRESH_PRIORITY) } else { ("backfill", 0) };
        insert.execute((match_id, discovered_at, status, priority, account_id))?;
    }
    Ok(())
}

/// Store one history entry, so a new account has something to look at long before its
/// matches are fetched. Missing stats stay NULL. An entry without a match id or a usable
/// start time is skipped, since those are what the table is keyed and ordered by.
fn upsert_summary(conn: &Connection, account_id: i64, game: &Value, fetched_at: &str) -> Result<()> {
    let Some(match_id) = int(game, "match_id") else { return Ok(()) };
    let Some(start_time) = start_time_iso(game) else {
        tracing::warn!("discovery: account {account_id} match {match_id} bad start_time; skipping summary");
        return Ok(());
    };
    let game_mode = mode_text(game);
    let denies = int(game, "denies").filter(|_| reports(game_mode.as_deref(), "denies"));
    // match_result is the number of the winning team, not a won flag.
    let won = int(game, "player_team").zip(int(game, "match_result")).map(|(team, winner)| team == winner);
    conn.prepare_cached(
        "INSERT INTO account_match_summaries(
           account_id, match_id, hero_id, start_time, game_mode, won,
           kills, deaths, assists, net_worth, last_hits, denies, duration_s, fetched_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(account_id, match_id) DO UPDATE SET
           hero_id     = excluded.hero_id,
           start_time  = excluded.start_time,
           game_mode   = excluded.game_mode,
           won         = excluded.won,
           kills       = excluded.kills,
           deaths      = excluded.deaths,
           assists     = excluded.assists,
           net_worth   = excluded.net_worth,
           last_hits   = excluded.last_hits,
           denies      = excluded.denies,
           duration_s  = excluded.duration_s,
           fetched_at  = excluded.fetched_at",
    )?
    .execute(params![
        account_id,
        match_id,
        int(game, "hero_id"),
        start_time,
        game_mode,
        won,
        int(game, "player_kills"),
        int(game, "player_deaths"),
        int(game, "player_assists"),
        int(game, "net_worth"),
        int(game, "last_hits"),
        denies,
        int(game, "match_duration_s"),
        fetched_at,
    ])?;
    Ok(())
}

// ── Schedule ─────────────────────────────────────────────────────────────────

/// Seconds until the next check of an account with nothing new, by its last known match.
pub fn interval_for_last_match(last_match: Option<&str>, now: DateTime<Utc>) -> i64 {
    // Stored timestamps are all UTC in one format, so text order is time order.
    let played_within = |window_s| last_match.is_some_and(|at| at >= after(now, -window_s).as_str());
    if played_within(ACTIVE_WINDOW_S) {
        INTERVAL_ACTIVE_S
    } else if played_within(IDLE_WINDOW_S) {
        INTERVAL_IDLE_S
    } else {
        INTERVAL_DORMANT_S
    }
}

/// When to check this account again. Reads the summaries, so it runs after they are written.
fn next_discovery_at(conn: &Connection, account_id: i64, found_new: bool, now: DateTime<Utc>) -> Result<String> {
    if found_new {
        return Ok(after(now, INTERVAL_ACTIVE_S));
    }
    let last_match: Option<String> = conn.query_row(
        "SELECT MAX(start_time) FROM account_match_summaries WHERE account_id = ?",
        [account_id],
        |row| row.get(0),
    )?;
    Ok(after(now, interval_for_last_match(last_match.as_deref(), now)))
}

fn after(now: DateTime<Utc>, seconds: i64) -> String {
    to_iso(now + TimeDelta::seconds(seconds))
}
