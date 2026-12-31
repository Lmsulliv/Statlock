//! Reference data and account lookups shared by every screen: names, ranks, seasons,
//! eras, the default account, and the cache version tokens.

use std::collections::HashMap;

use rusqlite::types::Value;
use rusqlite::{Connection, OptionalExtension, Row};
use serde::Serialize;

use tracker::db::{get_instant, placeholders, query_all};

use super::{baseline_badge_clause, baseline_time_clause};
use crate::scope::Scope;

type Rows<T> = rusqlite::Result<T>;

/// The user's own account, the one flagged is_self.
pub fn resolve_self_account_id(conn: &Connection, user_id: i64) -> Rows<Option<i64>> {
    conn.query_row(
        "SELECT account_id FROM user_accounts WHERE user_id = ? AND is_self = 1 ORDER BY account_id LIMIT 1",
        [user_id],
        |row| row.get(0),
    )
    .optional()
}

pub fn latest_snapshot_id(conn: &Connection) -> Rows<Option<i64>> {
    conn.query_row("SELECT MAX(snapshot_id) FROM baseline_snapshots", [], |row| row.get(0))
}

/// Moves whenever the stored baselines could have changed. Three signals: a new snapshot;
/// a staggered refresh, which rewrites rows inside the SAME snapshot; and a retry of one
/// failed call, which moves neither of those.
pub fn baseline_version(conn: &Connection) -> Rows<String> {
    let snapshot = latest_snapshot_id(conn)?;
    let refreshed: Option<String> =
        conn.query_row("SELECT MAX(last_refreshed_at) FROM baseline_refresh_state", [], |row| row.get(0))?;
    let retried: Option<String> = conn
        .query_row("SELECT value FROM worker_meta WHERE key = 'last_baseline_retry_at'", [], |row| row.get(0))
        .optional()?;
    Ok(format!("{snapshot:?} {refreshed:?} {retried:?}"))
}

/// Moves whenever the rows behind the live baselines could have changed. Four signals:
/// - the number of matches, for an ingest. Not the newest match id: the queue is drained
///   newest first, so an import mostly adds matches below it;
/// - the newest kill event, for each match that `reprocess-archive` rewrites. Its ids are
///   never used again (AUTOINCREMENT);
/// - the end of a `reprocess-archive`, for matches without a kill;
/// - the newest era, because confirming one moves matches between eras.
pub fn ingest_version(conn: &Connection) -> Rows<String> {
    conn.query_row(
        "SELECT (SELECT COUNT(*) FROM matches), (SELECT MAX(event_id) FROM kill_events),
                (SELECT value FROM worker_meta WHERE key = 'last_reprocess_at'),
                (SELECT MAX(era_id) FROM patch_eras)",
        [],
        |row| {
            let matches: i64 = row.get(0)?;
            let (kill, reprocessed, era): (Option<i64>, Option<String>, Option<i64>) =
                (row.get(1)?, row.get(2)?, row.get(3)?);
            Ok(format!("{matches} {kill:?} {reprocessed:?} {era:?}"))
        },
    )
}

/// How many player-games the live baselines draw on at this scope, and the newest one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PopulationSize {
    pub games: i64,
    pub newest_at: Option<String>,
}

pub fn population_size(conn: &Connection, scope: &Scope) -> Rows<PopulationSize> {
    let mut sql = super::Sql::new(
        "SELECT COUNT(*), MAX(m.start_time) FROM match_players v JOIN matches m ON m.match_id = v.match_id \
         WHERE v.account_id != ? AND m.game_mode = ? AND m.duration_s > 0",
        [scope.account_id.into(), scope.game_mode.clone().into()],
    );
    sql.push(baseline_time_clause(scope, "m")).push(baseline_badge_clause(scope, "v.team", "m"));
    conn.query_row(&sql.text, rusqlite::params_from_iter(&sql.params), |row| {
        Ok(PopulationSize { games: row.get(0)?, newest_at: row.get(1)? })
    })
}

/// When every known match of the account was played, oldest first. No scope filter on
/// purpose, and unanalyzed summaries count: this answers "was the player active".
pub fn account_match_times(conn: &Connection, account_id: i64) -> Rows<Vec<chrono::DateTime<chrono::Utc>>> {
    query_all(
        conn,
        "SELECT start_time FROM v_account_matches WHERE account_id = ? ORDER BY start_time",
        &[account_id.into()],
        |row| get_instant(row, "start_time"),
    )
}

/// Whether the account's own match history is discovered. If not, we only know the games
/// it shared with tracked players.
pub fn is_tracked(conn: &Connection, account_id: i64) -> Rows<bool> {
    conn.prepare_cached("SELECT 1 FROM tracked_accounts WHERE account_id = ?")?.exists([account_id])
}

// ── Names and images ─────────────────────────────────────────────────────────

fn by_id<T: rusqlite::types::FromSql>(conn: &Connection, sql: &str) -> Rows<HashMap<i64, T>> {
    conn.prepare_cached(sql)?.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?.collect()
}

pub fn hero_names(conn: &Connection) -> Rows<HashMap<i64, String>> {
    by_id(conn, "SELECT hero_id, name FROM heroes")
}

pub fn hero_images(conn: &Connection) -> Rows<HashMap<i64, Option<String>>> {
    by_id(conn, "SELECT hero_id, image_url FROM heroes")
}

pub fn item_names(conn: &Connection) -> Rows<HashMap<i64, String>> {
    by_id(conn, "SELECT item_id, name FROM items")
}

pub fn item_images(conn: &Connection) -> Rows<HashMap<i64, Option<String>>> {
    by_id(conn, "SELECT item_id, image_url FROM items")
}

/// A hero, item or ability's name, or its id as text when the assets don't have it.
pub fn name_or_id(names: &HashMap<i64, String>, id: i64) -> String {
    names.get(&id).cloned().unwrap_or_else(|| id.to_string())
}

/// What the assets say about an ability. Any field may be missing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AbilityAsset {
    pub name: Option<String>,
    pub ability_type: Option<String>,
    pub image_url: Option<String>,
}

pub fn ability_assets(conn: &Connection) -> Rows<HashMap<i64, AbilityAsset>> {
    conn.prepare_cached("SELECT ability_id, name, ability_type, image_url FROM abilities")?
        .query_map([], |row| {
            Ok((row.get(0)?, AbilityAsset { name: row.get(1)?, ability_type: row.get(2)?, image_url: row.get(3)? }))
        })?
        .collect()
}

/// The best name for each account: the viewer's own label, then the Steam persona, then
/// the bare id. Labels are PRIVATE to the user who wrote them, so pass the viewer's
/// user id, and None for a visitor who isn't logged in, which skips labels entirely.
pub fn resolve_names(conn: &Connection, account_ids: &[i64], user_id: Option<i64>) -> Rows<HashMap<i64, String>> {
    let mut names: HashMap<i64, String> = account_ids.iter().map(|id| (*id, id.to_string())).collect();
    if names.is_empty() {
        return Ok(names);
    }
    let ids: Vec<Value> = names.keys().map(|id| (*id).into()).collect();
    let id_list = placeholders(ids.len());
    let mut overlay = |sql: String, params: &[Value]| -> Rows<()> {
        for (id, name) in query_all(conn, &sql, params, |row| Ok((row.get(0)?, row.get::<_, Option<String>>(1)?)))? {
            if let Some(name) = name.filter(|name| !name.is_empty()) {
                names.insert(id, name);
            }
        }
        Ok(())
    };
    overlay(format!("SELECT account_id, persona_name FROM steam_personas WHERE account_id IN ({id_list})"), &ids)?;
    if let Some(user_id) = user_id {
        let params: Vec<Value> = std::iter::once(user_id.into()).chain(ids).collect();
        overlay(
            format!(
                "SELECT account_id, display_name FROM account_labels WHERE user_id = ? AND account_id IN ({id_list})"
            ),
            &params,
        )?;
    }
    Ok(names)
}

// ── Ranks, seasons, eras ─────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RankTier {
    pub rank_system: String,
    pub tier: i64,
    pub name: String,
    pub color: Option<String>,
}

/// The tiers of both rank systems, low to high.
pub fn list_ranks(conn: &Connection) -> Rows<Vec<RankTier>> {
    query_all(conn, "SELECT rank_system, tier, name, color FROM ranks ORDER BY rank_system, tier", &[], |row| {
        Ok(RankTier { rank_system: row.get(0)?, tier: row.get(1)?, name: row.get(2)?, color: row.get(3)? })
    })
}

/// A ranked season. It covers [started_at, the next one's started_at).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Season {
    pub slug: String,
    pub label: String,
    pub rank_system: String,
    pub started_at: String,
}

/// Oldest first.
pub fn list_ranked_seasons(conn: &Connection) -> Rows<Vec<Season>> {
    query_all(conn, "SELECT slug, label, rank_system, started_at FROM ranked_seasons ORDER BY started_at", &[], |row| {
        Ok(Season { slug: row.get(0)?, label: row.get(1)?, rank_system: row.get(2)?, started_at: row.get(3)? })
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Era {
    pub era_id: i64,
    pub label: String,
    pub started_at: String,
}

/// Oldest first; each era ends where the next begins.
pub fn list_eras(conn: &Connection) -> Rows<Vec<Era>> {
    query_all(conn, "SELECT era_id, label, started_at FROM patch_eras ORDER BY started_at", &[], |row| {
        Ok(Era { era_id: row.get(0)?, label: row.get(1)?, started_at: row.get(2)? })
    })
}

/// One known rank of an account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RankRow {
    pub match_id: i64,
    pub badge: i64,
    pub start_time: String,
}

/// The account's ranks over time, by the rank rows' OWN timestamp. No join to matches:
/// that would drop every rank whose match we never ingested (api-findings, spike 12).
pub fn mmr_series(conn: &Connection, account_id: i64) -> Rows<Vec<RankRow>> {
    query_all(
        conn,
        "SELECT match_id, badge, recorded_at FROM account_rank_history \
         WHERE account_id = ? AND recorded_at IS NOT NULL AND badge IS NOT NULL ORDER BY recorded_at",
        &[account_id.into()],
        |row: &Row<'_>| Ok(RankRow { match_id: row.get(0)?, badge: row.get(1)?, start_time: row.get(2)? }),
    )
}
