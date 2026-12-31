//! Personal and baseline matchup counts.

use std::collections::{BTreeMap, HashMap};

use rusqlite::{Connection, Row, params_from_iter};
use serde::Serialize;
use stats::mix::Cell;
use tracker::db::{placeholders, query_all};

use super::stored::{StoredEras, matchup_brackets};
use super::{Sql, badge_clause, time_clause};
use crate::scope::Scope;

type Rows<T> = rusqlite::Result<T>;

/// Lanes pair up as {1,2}, {3,4}, {5,6}, and (lane + 1) / 2 is the pair's number. So
/// this keeps both enemies I laned against.
const SAME_LANE_PAIR: &str = " AND (me.lane + 1) / 2 = (opp.lane + 1) / 2";

/// The WHERE of the account's games against enemy heroes, over `me`, `opp` and `m`.
/// Shared, so a matchup's row, its games and its kill trades cover the same games.
fn matchup_filter(scope: &Scope, my_hero_id: Option<i64>, enemy_hero_id: Option<i64>) -> Sql {
    let mut sql = Sql::new(
        " WHERE me.account_id = ? AND m.game_mode = ?",
        [scope.account_id.into(), scope.game_mode.clone().into()],
    );
    sql.push(time_clause(scope, "m")).push(badge_clause(scope, "me.team", "m"));
    if let Some(hero_id) = my_hero_id {
        sql.push(Sql::new(" AND me.hero_id = ?", [hero_id.into()]));
    }
    if let Some(hero_id) = enemy_hero_id {
        sql.push(Sql::new(" AND opp.hero_id = ?", [hero_id.into()]));
    }
    if scope.in_lane {
        sql.push_text(SAME_LANE_PAIR);
    }
    sql
}

/// One row per (my player, enemy player) pair.
const MATCHUP_TABLES: &str = " FROM match_players me \
     JOIN match_players opp ON opp.match_id = me.match_id AND opp.team != me.team \
     JOIN matches m ON m.match_id = me.match_id";

/// My hero against an enemy hero, in one era.
pub type PairCell = Cell<(i64, i64)>;

fn read_cell(row: &Row<'_>) -> Rows<PairCell> {
    Ok(Cell { group: (row.get(0)?, row.get(1)?), era_id: row.get(2)? })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonalMatchup {
    pub cell: PairCell,
    pub games: i64,
    pub wins: i64,
}

/// The account's record per (my hero, enemy hero) and era. Anonymized enemies count: their hero
/// is known.
pub fn personal_matchups(conn: &Connection, scope: &Scope, my_hero_id: Option<i64>) -> Rows<Vec<PersonalMatchup>> {
    let filter = matchup_filter(scope, my_hero_id, None);
    let sql = format!(
        "SELECT me.hero_id, opp.hero_id, m.era_id, COUNT(*) AS games, SUM(me.won) AS wins\
         {MATCHUP_TABLES}{} GROUP BY me.hero_id, opp.hero_id, m.era_id",
        filter.text
    );
    query_all(conn, &sql, &filter.params, |row| {
        Ok(PersonalMatchup { cell: read_cell(row)?, games: row.get(3)?, wins: row.get(4)? })
    })
}

/// How many matches are behind those records. Not their sum: a match has several enemies.
pub fn personal_matchup_matches(conn: &Connection, scope: &Scope, my_hero_id: Option<i64>) -> Rows<i64> {
    let filter = matchup_filter(scope, my_hero_id, None);
    let sql = format!("SELECT COUNT(DISTINCT me.match_id){MATCHUP_TABLES}{}", filter.text);
    conn.query_row(&sql, params_from_iter(&filter.params), |row| row.get(0))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MatchupGame {
    pub match_id: i64,
    pub start_time: String,
    pub won: bool,
    pub kills: Option<i64>,
    pub deaths: Option<i64>,
    pub assists: Option<i64>,
    pub duration_s: i64,
}

/// The games behind one `personal_matchups` row, newest first.
pub fn personal_matchup_games(
    conn: &Connection,
    scope: &Scope,
    my_hero_id: i64,
    enemy_hero_id: i64,
) -> Rows<Vec<MatchupGame>> {
    let filter = matchup_filter(scope, Some(my_hero_id), Some(enemy_hero_id));
    let sql = format!(
        "SELECT m.match_id, m.start_time, me.won, me.kills, me.deaths, me.assists, m.duration_s\
         {MATCHUP_TABLES}{} ORDER BY m.start_time DESC, m.match_id DESC",
        filter.text
    );
    query_all(conn, &sql, &filter.params, |row| {
        Ok(MatchupGame {
            match_id: row.get(0)?,
            start_time: row.get(1)?,
            won: row.get(2)?,
            kills: row.get(3)?,
            deaths: row.get(4)?,
            assists: row.get(5)?,
            duration_s: row.get(6)?,
        })
    })
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KillTrades {
    pub by_you_on_them: i64,
    pub by_them_on_you: i64,
}

/// Kills in both directions per enemy hero, over the same games as `personal_matchups`.
/// A separate query, because joining kill_events there would multiply its rows and spoil
/// its counts. An enemy hero never traded with is absent. Deaths to towers and creeps
/// have no killer slot, so they match neither direction.
pub fn personal_kill_trades(
    conn: &Connection,
    scope: &Scope,
    my_hero_id: Option<i64>,
) -> Rows<HashMap<i64, KillTrades>> {
    let filter = matchup_filter(scope, my_hero_id, None);
    let sql = format!(
        "SELECT opp.hero_id AS enemy_hero, \
         SUM(CASE WHEN ke.killer_slot = me.player_slot AND ke.victim_slot = opp.player_slot THEN 1 ELSE 0 END) \
           AS kills_by_you_on_them, \
         SUM(CASE WHEN ke.killer_slot = opp.player_slot AND ke.victim_slot = me.player_slot THEN 1 ELSE 0 END) \
           AS kills_by_them_on_you\
         {MATCHUP_TABLES} \
         JOIN kill_events ke ON ke.match_id = me.match_id \
           AND ((ke.killer_slot = me.player_slot AND ke.victim_slot = opp.player_slot) \
             OR (ke.killer_slot = opp.player_slot AND ke.victim_slot = me.player_slot))\
         {} GROUP BY opp.hero_id",
        filter.text
    );
    let rows = query_all(conn, &sql, &filter.params, |row| {
        Ok((row.get(0)?, KillTrades { by_you_on_them: row.get(1)?, by_them_on_you: row.get(2)? }))
    })?;
    Ok(rows.into_iter().collect())
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WinCount {
    pub wins: i64,
    pub matches: i64,
}

/// The population's record per (hero, enemy hero) and era, summed over every stored bracket
/// inside the badge range. An all-time row has era 0. In-lane has its own stored rows.
pub fn baseline_matchups(
    conn: &Connection,
    scope: &Scope,
    eras: &StoredEras,
    snapshot_id: i64,
) -> Rows<BTreeMap<PairCell, WinCount>> {
    let Some(badges) = scope.baseline_badges() else { return Ok(BTreeMap::new()) };
    let stored = matchup_brackets(conn, snapshot_id, &eras.candidates(), badges, scope.in_lane)?;
    let era_ids = eras.choose(&[&stored]);
    let sql = format!(
        "SELECT hero_id, enemy_hero_id, era_id, SUM(wins) AS wins, SUM(matches) AS matches \
         FROM baseline_hero_matchups \
         WHERE snapshot_id = ? AND era_id IN ({}) AND badge_min >= ? AND badge_max <= ? AND same_lane = ? \
         GROUP BY era_id, hero_id, enemy_hero_id",
        placeholders(era_ids.len())
    );
    let mut params = vec![snapshot_id];
    params.extend(era_ids);
    params.extend([badges.0, badges.1, i64::from(scope.in_lane)]);
    let params: Vec<_> = params.into_iter().map(Into::into).collect();
    let rows = query_all(conn, &sql, &params, |row| {
        Ok((read_cell(row)?, WinCount { wins: row.get(3)?, matches: row.get(4)? }))
    })?;
    Ok(rows.into_iter().collect())
}
