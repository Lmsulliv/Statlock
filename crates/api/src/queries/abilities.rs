//! Ability level-ups.

use std::collections::BTreeMap;

use rusqlite::{Connection, params_from_iter};
use stats::ability_order::PathGame;
use tracker::db::query_all;

use super::{Sql, badge_clause, baseline_badge_clause, baseline_time_clause, time_clause};
use crate::scope::{Scope, is_full_range};

type Rows<T> = rusqlite::Result<T>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AbilityPoint {
    pub match_id: i64,
    pub won: bool,
    pub ability_id: i64,
    pub game_time_s: Option<i64>,
}

/// Every ability point the account spent on one hero, by match and then in the order
/// they were spent.
pub fn personal_ability_points(conn: &Connection, scope: &Scope, hero_id: i64) -> Rows<Vec<AbilityPoint>> {
    let mut sql = Sql::new(
        "SELECT ae.match_id, mp.won, ae.ability_id, ae.game_time_s \
         FROM match_players mp \
         JOIN ability_events ae ON ae.match_id = mp.match_id AND ae.player_slot = mp.player_slot \
         JOIN matches m ON m.match_id = mp.match_id \
         WHERE mp.account_id = ? AND mp.hero_id = ? AND m.game_mode = ?",
        [scope.account_id.into(), hero_id.into(), scope.game_mode.clone().into()],
    );
    sql.push(time_clause(scope, "m"))
        .push(badge_clause(scope, "mp.team", "m"))
        .push_text(" ORDER BY ae.match_id, ae.point_number");
    query_all(conn, &sql.text, &sql.params, |row| {
        Ok(AbilityPoint { match_id: row.get(0)?, won: row.get(1)?, ability_id: row.get(2)?, game_time_s: row.get(3)? })
    })
}

/// The average badge of a player's own team. Badges 0-9 and NULL mean no recorded rank.
const TEAM_BADGE: &str = "(CASE WHEN mp.team = 0 THEN m.average_badge_team0 ELSE m.average_badge_team1 END)";

/// When a game was played, and its rank if one was recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameRank {
    pub badge: Option<i64>,
    pub start_time: String,
}

/// Everyone else's games on one hero.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PathPopulation {
    /// One per player-game with ability data.
    pub games: Vec<PathGame>,
    /// In the same order as `games`.
    pub ranks: Vec<GameRank>,
    pub unranked_games_left_out: i64,
}

/// The population of the ability paths, live from the ingested matches at the baseline
/// eras and ranks, without the scoped account.
pub fn ability_path_population(conn: &Connection, scope: &Scope, hero_id: i64) -> Rows<PathPopulation> {
    let mut sql = Sql::new(
        format!(
            "SELECT mp.match_id, mp.player_slot, mp.account_id, m.start_time, {TEAM_BADGE} AS badge, \
             ae.ability_id, ae.game_time_s \
             FROM match_players mp \
             JOIN matches m ON m.match_id = mp.match_id \
             JOIN ability_events ae ON ae.match_id = mp.match_id AND ae.player_slot = mp.player_slot \
             WHERE mp.hero_id = ? AND mp.account_id != ? AND m.game_mode = ? AND m.duration_s > 0"
        ),
        [hero_id.into(), scope.account_id.into(), scope.game_mode.clone().into()],
    );
    sql.push(baseline_time_clause(scope, "m")).push(baseline_badge_clause(scope, "mp.team", "m"));

    let mut played: BTreeMap<(i64, i64), (PathGame, GameRank)> = BTreeMap::new();
    let mut statement = conn.prepare_cached(&sql.text)?;
    let mut rows = statement.query(params_from_iter(&sql.params))?;
    while let Some(row) = rows.next()? {
        let point = (row.get(5)?, row.get(6)?);
        let player_game = (row.get(0)?, row.get(1)?);
        if let Some((game, _)) = played.get_mut(&player_game) {
            game.points.push(point);
            continue;
        }
        let badge = row.get::<_, Option<i64>>(4)?.filter(|badge| *badge >= 10);
        let game = PathGame { account_id: row.get(2)?, points: vec![point] };
        played.insert(player_game, (game, GameRank { badge, start_time: row.get(3)? }));
    }
    let (games, ranks) = played.into_values().unzip();
    Ok(PathPopulation { games, ranks, unranked_games_left_out: unranked_hero_games_left_out(conn, scope, hero_id)? })
}

/// Other players' games on the hero that the rank range drops only because they carry no
/// rank: badges 0-9 or NULL. A range starting at 0 keeps the badge-0 ones, and the full
/// range drops nothing.
fn unranked_hero_games_left_out(conn: &Connection, scope: &Scope, hero_id: i64) -> Rows<i64> {
    let Some((badge_min, _)) = scope.baseline_badges().filter(|(low, high)| !is_full_range(*low, *high)) else {
        return Ok(0);
    };
    let mut sql = Sql::new(
        format!(
            "SELECT COUNT(*) FROM match_players mp JOIN matches m ON m.match_id = mp.match_id \
             WHERE mp.hero_id = ? AND mp.account_id != ? AND m.game_mode = ? AND m.duration_s > 0 \
             AND COALESCE({TEAM_BADGE}, 0) < 10 AND COALESCE({TEAM_BADGE}, -1) < ? \
             AND EXISTS (SELECT 1 FROM ability_events ae \
               WHERE ae.match_id = mp.match_id AND ae.player_slot = mp.player_slot)"
        ),
        [hero_id.into(), scope.account_id.into(), scope.game_mode.clone().into(), badge_min.into()],
    );
    sql.push(baseline_time_clause(scope, "m"));
    conn.query_row(&sql.text, params_from_iter(&sql.params), |row| row.get(0))
}
