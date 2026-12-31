//! The Overview's recent matches, one match in detail, the worker's state, and eras.

use std::collections::BTreeMap;

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use tracker::rawstore;

use crate::Result;

type Rows<T> = rusqlite::Result<T>;

// ── Recent matches ───────────────────────────────────────────────────────────

/// A recent match as stored. Anything a discovery summary may lack is optional.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentRow {
    pub match_id: i64,
    pub hero_id: Option<i64>,
    pub won: Option<bool>,
    pub kills: Option<i64>,
    pub deaths: Option<i64>,
    pub assists: Option<i64>,
    pub net_worth: Option<i64>,
    pub start_time: String,
    pub game_mode: Option<String>,
    /// 'full' or 'summary'.
    pub source: String,
    /// The match's own fetch_queue status; None when it was never queued.
    pub queue_status: Option<String>,
}

/// The account's newest matches in every mode, unanalyzed ones included.
pub fn last_matches(conn: &Connection, account_id: i64, limit: i64) -> Rows<Vec<RecentRow>> {
    conn.prepare_cached(
        "SELECT mp.match_id, mp.hero_id, mp.won, mp.kills, mp.deaths, mp.assists,
                mp.net_worth, mp.start_time, mp.game_mode, mp.source, q.status
           FROM v_account_matches mp
           LEFT JOIN fetch_queue q ON q.match_id = mp.match_id
          WHERE mp.account_id = ?
          ORDER BY mp.start_time DESC, mp.match_id DESC
          LIMIT ?",
    )?
    .query_map([account_id, limit], |row| {
        Ok(RecentRow {
            match_id: row.get(0)?,
            hero_id: row.get(1)?,
            won: row.get(2)?,
            kills: row.get(3)?,
            deaths: row.get(4)?,
            assists: row.get(5)?,
            net_worth: row.get(6)?,
            start_time: row.get(7)?,
            game_mode: row.get(8)?,
            source: row.get(9)?,
            queue_status: row.get(10)?,
        })
    })?
    .collect()
}

// ── One match ────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MatchCore {
    pub match_id: i64,
    pub start_time: String,
    pub duration_s: i64,
    pub game_mode: Option<String>,
    pub winning_team: i64,
    pub average_badge_team0: Option<i64>,
    pub average_badge_team1: Option<i64>,
}

/// The match row and its archived metadata text.
pub fn match_core(conn: &Connection, match_id: i64) -> Result<Option<(MatchCore, Option<String>)>> {
    let found = conn
        .query_row(
            "SELECT match_id, start_time, duration_s, game_mode, winning_team,
                    average_badge_team0, average_badge_team1, raw_json
               FROM matches WHERE match_id = ?",
            [match_id],
            |row| {
                let core = MatchCore {
                    match_id: row.get(0)?,
                    start_time: row.get(1)?,
                    duration_s: row.get(2)?,
                    game_mode: row.get(3)?,
                    winning_team: row.get(4)?,
                    average_badge_team0: row.get(5)?,
                    average_badge_team1: row.get(6)?,
                };
                Ok((core, rawstore::load(row.get_ref(7)?)))
            },
        )
        .optional()?;
    let Some((core, raw_json)) = found else { return Ok(None) };
    Ok(Some((core, raw_json?)))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PurchaseRow {
    pub item_id: i64,
    pub purchase_time_s: Option<i64>,
    pub sold_time_s: Option<i64>,
}

/// One player's purchases in the order they were made. By slot, because several
/// anonymized players of a match can share account id 0.
pub fn match_purchases(conn: &Connection, match_id: i64, player_slot: i64) -> Rows<Vec<PurchaseRow>> {
    conn.prepare_cached(
        "SELECT item_id, purchase_time_s, sold_time_s
           FROM match_item_purchases WHERE match_id = ? AND player_slot = ?
          ORDER BY purchase_time_s",
    )?
    .query_map([match_id, player_slot], |row| {
        Ok(PurchaseRow { item_id: row.get(0)?, purchase_time_s: row.get(1)?, sold_time_s: row.get(2)? })
    })?
    .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AbilityEventRow {
    pub ability_id: i64,
    pub point_number: i64,
    pub game_time_s: Option<i64>,
}

/// One player's ability points in the order they were spent.
pub fn match_ability_events(conn: &Connection, match_id: i64, player_slot: i64) -> Rows<Vec<AbilityEventRow>> {
    conn.prepare_cached(
        "SELECT ability_id, point_number, game_time_s
           FROM ability_events WHERE match_id = ? AND player_slot = ?
          ORDER BY point_number",
    )?
    .query_map([match_id, player_slot], |row| {
        Ok(AbilityEventRow { ability_id: row.get(0)?, point_number: row.get(1)?, game_time_s: row.get(2)? })
    })?
    .collect()
}

/// How often each slot killed each other slot: (killer, victim) -> kills. The killer is
/// None for a tower or creep.
pub fn match_kill_trades(conn: &Connection, match_id: i64) -> Rows<BTreeMap<(Option<i64>, i64), i64>> {
    conn.prepare_cached(
        "SELECT killer_slot, victim_slot, COUNT(*)
           FROM kill_events WHERE match_id = ?
          GROUP BY killer_slot, victim_slot",
    )?
    .query_map([match_id], |row| Ok(((row.get(0)?, row.get(1)?), row.get(2)?)))?
    .collect()
}

// ── The worker's state ───────────────────────────────────────────────────────

/// Queued matches per status.
pub fn queue_counts(conn: &Connection) -> Rows<BTreeMap<String, i64>> {
    conn.prepare_cached("SELECT status, COUNT(*) FROM fetch_queue GROUP BY status")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect()
}

pub fn last_discovery_at(conn: &Connection) -> Rows<Option<String>> {
    conn.query_row("SELECT MAX(last_synced_at) FROM sync_state", [], |row| row.get(0))
}

pub fn last_maintenance_at(conn: &Connection) -> Rows<Option<String>> {
    let value = conn.query_row("SELECT value FROM worker_meta WHERE key = 'last_maintenance_at'", [], |row| row.get(0));
    Ok(value.optional()?.flatten())
}

// ── Eras ─────────────────────────────────────────────────────────────────────

pub fn pending_candidate_count(conn: &Connection) -> Rows<i64> {
    conn.query_row("SELECT COUNT(*) FROM era_candidates WHERE status = 'pending'", [], |row| row.get(0))
}

/// A patch that may deserve an era of its own.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EraCandidate {
    pub candidate_id: i64,
    pub post_url: String,
    pub post_title: Option<String>,
    pub posted_at: String,
    pub change_lines: Option<i64>,
    pub score: Option<f64>,
    pub status: String,
}

const CANDIDATE_COLUMNS: &str = "candidate_id, post_url, post_title, posted_at, change_lines, score, status";

fn era_candidate(row: &rusqlite::Row<'_>) -> Rows<EraCandidate> {
    Ok(EraCandidate {
        candidate_id: row.get(0)?,
        post_url: row.get(1)?,
        post_title: row.get(2)?,
        posted_at: row.get(3)?,
        change_lines: row.get(4)?,
        score: row.get(5)?,
        status: row.get(6)?,
    })
}

/// Newest first.
pub fn list_pending_candidates(conn: &Connection) -> Rows<Vec<EraCandidate>> {
    conn.prepare_cached(&format!(
        "SELECT {CANDIDATE_COLUMNS} FROM era_candidates WHERE status = 'pending' ORDER BY posted_at DESC"
    ))?
    .query_map([], era_candidate)?
    .collect()
}

pub fn get_candidate(conn: &Connection, candidate_id: i64) -> Rows<Option<EraCandidate>> {
    conn.query_row(
        &format!("SELECT {CANDIDATE_COLUMNS} FROM era_candidates WHERE candidate_id = ?"),
        [candidate_id],
        era_candidate,
    )
    .optional()
}

/// Confirm or dismiss a candidate. False, with nothing written, when it doesn't exist or
/// has been decided already.
pub fn decide_candidate(conn: &Connection, candidate_id: i64, status: &str) -> Rows<bool> {
    let changed = conn.execute(
        "UPDATE era_candidates SET status = ? WHERE candidate_id = ? AND status = 'pending'",
        params![status, candidate_id],
    )?;
    Ok(changed > 0)
}

/// Add an era starting at `started_at`, unless one already does, and return its id.
pub fn add_era(conn: &Connection, label: &str, started_at: &str) -> Rows<Option<i64>> {
    conn.execute("INSERT OR IGNORE INTO patch_eras(label, started_at) VALUES (?, ?)", [label, started_at])?;
    conn.query_row("SELECT era_id FROM patch_eras WHERE started_at = ?", [started_at], |row| row.get(0)).optional()
}

/// Assign every match to the era its start time falls in. Returns how many moved. Only
/// those are written: a match row holds its whole raw body, so rewriting one is slow.
pub fn rebin_matches(conn: &Connection) -> Rows<usize> {
    const ERA_OF_MATCH: &str = "(SELECT e.era_id FROM patch_eras e
            WHERE e.started_at <= matches.start_time
            ORDER BY e.started_at DESC LIMIT 1)";
    conn.execute(&format!("UPDATE matches SET era_id = {ERA_OF_MATCH} WHERE era_id IS NOT {ERA_OF_MATCH}"), [])
}
