//! `reprocess-archive`: rebuild derived tables from bodies already in the database.
//!
//! It makes no requests. This is also how a new derived table reaches old matches: add
//! it to `parse::Derived` and run this once. There are two sources:
//! 1. matches.raw_json, for every stored match;
//! 2. raw_api_responses, for bodies that were fetched but never became a match.
//!
//! Running it again changes nothing.

use std::collections::{BTreeMap, HashSet};

use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::Value;
use tracker::modes::{UNREPORTED_STATS, unreported_stats};
use tracker::rawstore;
use tracker::time::to_iso;

use crate::maintenance::set_worker_meta;
use crate::parse::{Derived, KnownIds, derive, finals_from_stats, insert_match, int, mode_text, parse_body};
use crate::parse::{replace_derived, roster};
use crate::{Error, Result};

/// How much was rebuilt.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Reprocessed {
    pub matches_recovered: i64,
    pub kill_events_rebuilt: i64,
    pub laning_rows_rebuilt: i64,
    pub damage_source_rows_rebuilt: i64,
    pub ability_events_rebuilt: i64,
    /// Match summaries that held a 0 for a stat their mode never measured.
    pub summary_unreported_nulled: i64,
    /// Matches whose body could not be used. They are left as they were.
    pub matches_skipped: i64,
}

impl Reprocessed {
    /// Count one match, or skip it if its body is to blame. Whether it was usable.
    fn add(&mut self, match_id: i64, result: Result<Derived>) -> Result<bool> {
        match result {
            Ok(derived) => self.count(&derived),
            Err(e) if e.is_bad_data() || matches!(e, Error::RawStore(_)) => {
                tracing::warn!("reprocess-archive: match {match_id} skipped ({e})");
                self.matches_skipped += 1;
                return Ok(false);
            }
            Err(e) => return Err(e),
        }
        Ok(true)
    }

    fn count(&mut self, derived: &Derived) {
        self.kill_events_rebuilt += derived.kill_events.len() as i64;
        self.laning_rows_rebuilt += derived.laning_stats.len() as i64;
        self.damage_source_rows_rebuilt += derived.damage_taken_sources.len() as i64;
        self.ability_events_rebuilt += derived.ability_events.len() as i64;
    }
}

/// Rebuild everything derived from the archive, and store the matches only the response
/// archive has. Bodies are over 1 MB each, so one is in memory at a time.
pub fn reprocess_archive(conn: &Connection, now: DateTime<Utc>) -> Result<Reprocessed> {
    let mut done = Reprocessed::default();
    let ability_ids = KnownIds::load(conn)?.abilities;

    let stored: Vec<i64> = conn
        .prepare("SELECT match_id FROM matches ORDER BY match_id")?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for match_id in &stored {
        let rebuilt = stored_body(conn, *match_id)
            .and_then(|body| body.map(|meta| rebuild_match(conn, *match_id, &meta, &ability_ids)).transpose());
        if let Some(result) = rebuilt.transpose() {
            done.add(*match_id, result)?;
        }
    }

    let stored: HashSet<i64> = stored.into_iter().collect();
    for (match_id, archive_id) in unstored_bodies(conn, &stored)? {
        if done.add(match_id, recover_match(conn, match_id, archive_id, now))? {
            done.matches_recovered += 1;
        }
    }

    done.summary_unreported_nulled = null_unreported_summaries(conn)?;
    // The API's live baseline cache watches this stamp.
    set_worker_meta(conn, "last_reprocess_at", &to_iso(now))?;
    tracing::info!("reprocess-archive: {done:?}");
    Ok(done)
}

/// A stored match's body, or None if it is empty or not a JSON object.
fn stored_body(conn: &Connection, match_id: i64) -> Result<Option<Value>> {
    let body = conn
        .prepare_cached("SELECT raw_json FROM matches WHERE match_id = ?")?
        .query_row([match_id], |row| Ok(rawstore::load(row.get_ref(0)?)))
        .optional()?
        .transpose()?
        .flatten();
    Ok(body.and_then(|text| serde_json::from_str(&text).ok()).filter(Value::is_object))
}

/// Bring one stored match up to what ingesting its body today would store.
fn rebuild_match(conn: &Connection, match_id: i64, meta: &Value, ability_ids: &HashSet<i64>) -> Result<Derived> {
    let derived = derive(meta, ability_ids)?;
    let tx = conn.unchecked_transaction()?;
    replace_derived(&tx, match_id, &derived)?;
    backfill_damage_taken(&tx, match_id, meta)?;
    null_unreported_stats(&tx, match_id, meta)?;
    tx.commit()?;
    Ok(derived)
}

/// Fill match_players.player_damage_taken. Player rows are inserted once and never
/// replaced, so a match stored before the column existed still has NULL there.
fn backfill_damage_taken(conn: &Connection, match_id: i64, meta: &Value) -> Result<()> {
    let mut update =
        conn.prepare_cached("UPDATE match_players SET player_damage_taken = ? WHERE match_id = ? AND player_slot = ?")?;
    for player in roster(meta) {
        update.execute((finals_from_stats(player).player_damage_taken, match_id, int(player, "player_slot")))?;
    }
    Ok(())
}

/// Clear the stats this match's mode never measured, for rows stored as the API's 0.
fn null_unreported_stats(conn: &Connection, match_id: i64, meta: &Value) -> Result<()> {
    let mode = meta.get("match_info").and_then(mode_text);
    for column in unreported_stats(mode.as_deref()) {
        conn.execute(&format!("UPDATE match_players SET {column} = NULL WHERE match_id = ?"), [match_id])?;
    }
    Ok(())
}

/// The same correction for match summaries, which need only their stored mode.
fn null_unreported_summaries(conn: &Connection) -> Result<i64> {
    let tx = conn.unchecked_transaction()?;
    let mut changed = 0;
    for (mode, columns) in UNREPORTED_STATS {
        for column in *columns {
            changed += tx.execute(
                &format!(
                    "UPDATE account_match_summaries SET {column} = NULL
                     WHERE game_mode = ? AND {column} IS NOT NULL"
                ),
                [mode],
            )?;
        }
    }
    tx.commit()?;
    Ok(changed as i64)
}

/// The one field needed to tell whose body it is; the rest is skipped unread.
#[derive(Deserialize)]
struct ArchivedBody {
    match_info: Option<ArchivedInfo>,
}

#[derive(Deserialize)]
struct ArchivedInfo {
    match_id: Option<i64>,
}

/// match id -> its newest archived 200 body (by raw_api_responses id), for matches that
/// are not stored. Bodies that name no match are skipped: the empty 200s end up here.
fn unstored_bodies(conn: &Connection, stored: &HashSet<i64>) -> Result<BTreeMap<i64, i64>> {
    let mut statement = conn.prepare(
        "SELECT id, body FROM raw_api_responses
         WHERE status_code = 200 AND url LIKE '%/metadata%'
         ORDER BY id",
    )?;
    let mut rows = statement.query([])?;
    let mut newest = BTreeMap::new();
    while let Some(row) = rows.next()? {
        let archive_id: i64 = row.get(0)?;
        let body = rawstore::load(row.get_ref(1)?).unwrap_or_else(|e| {
            tracing::warn!("reprocess-archive: archived response {archive_id} skipped ({e})");
            None
        });
        let match_id = body
            .and_then(|body| serde_json::from_str::<ArchivedBody>(&body).ok())
            .and_then(|body| body.match_info?.match_id);
        if let Some(match_id) = match_id.filter(|id| !stored.contains(id)) {
            newest.insert(match_id, archive_id);
        }
    }
    Ok(newest)
}

/// Store a match from its archived body and mark its queue row, if any, as fetched.
fn recover_match(conn: &Connection, match_id: i64, archive_id: i64, now: DateTime<Utc>) -> Result<Derived> {
    let body = conn
        .query_row("SELECT body FROM raw_api_responses WHERE id = ?", [archive_id], |row| {
            Ok(rawstore::load(row.get_ref(0)?))
        })??
        .unwrap_or_default();
    let ingested_at = to_iso(now);
    let parsed = parse_body(conn, &body, &ingested_at)?;
    let tx = conn.unchecked_transaction()?;
    insert_match(&tx, &parsed)?;
    tx.execute(
        "UPDATE fetch_queue SET status = 'fetched', next_retry_at = NULL, last_error = NULL WHERE match_id = ?",
        [match_id],
    )?;
    tx.commit()?;
    Ok(parsed.derived)
}
