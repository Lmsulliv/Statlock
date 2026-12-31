//! Kill events across the scoped matches.
//!
//! A killer or damage source is found by (match_id, player_slot), so an anonymized
//! opponent still counts under the hero it played. The environment (towers, creeps) has
//! no slot, so the per-hero rankings leave it out.

use std::collections::HashMap;

use rusqlite::{Connection, params_from_iter};
use tracker::db::query_all;

use super::{Sql, badge_clause, baseline_badge_clause, baseline_time_clause, time_clause};
use crate::scope::Scope;

type Rows<T> = rusqlite::Result<T>;

/// What one enemy hero did to the player over the games they met.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnemyTotal {
    pub enemy_hero_id: i64,
    /// Matches, so meeting two of the same hero in one match counts once.
    pub games_faced: i64,
    /// Deaths or damage. 0 for a hero that was faced but did nothing.
    pub total: i64,
}

/// Sum `total` per enemy hero, over the rows of `source_join`.
fn enemy_totals(conn: &Connection, scope: &Scope, total: &str, source_join: &str) -> Rows<Vec<EnemyTotal>> {
    let mut sql = Sql::new(
        format!(
            "SELECT opp.hero_id, COUNT(DISTINCT me.match_id), {total} \
             FROM match_players me \
             JOIN match_players opp ON opp.match_id = me.match_id AND opp.team != me.team \
             JOIN matches m ON m.match_id = me.match_id \
             LEFT JOIN {source_join} \
             WHERE me.account_id = ? AND m.game_mode = ?"
        ),
        [scope.account_id.into(), scope.game_mode.clone().into()],
    );
    sql.push(time_clause(scope, "m")).push(badge_clause(scope, "me.team", "m")).push_text(" GROUP BY opp.hero_id");
    query_all(conn, &sql.text, &sql.params, |row| {
        Ok(EnemyTotal {
            enemy_hero_id: row.get(0)?,
            games_faced: row.get(1)?,
            total: row.get::<_, Option<i64>>(2)?.unwrap_or(0),
        })
    })
}

/// The player's deaths to each enemy hero, untimed ones included.
pub fn death_by_enemy_hero(conn: &Connection, scope: &Scope) -> Rows<Vec<EnemyTotal>> {
    enemy_totals(
        conn,
        scope,
        "SUM(CASE WHEN ke.event_id IS NOT NULL THEN 1 ELSE 0 END)",
        "kill_events ke ON ke.match_id = me.match_id \
         AND ke.killer_slot = opp.player_slot AND ke.victim_slot = me.player_slot",
    )
}

/// The GROSS damage each enemy hero dealt to the player. It is measured before
/// mitigation, so it only ranks heroes and never matches the net damage-taken total.
pub fn damage_taken_by_enemy_hero(conn: &Connection, scope: &Scope) -> Rows<Vec<EnemyTotal>> {
    enemy_totals(
        conn,
        scope,
        "SUM(dts.damage_taken)",
        "damage_taken_sources dts ON dts.match_id = me.match_id \
         AND dts.source_slot = opp.player_slot AND dts.victim_slot = me.player_slot",
    )
}

/// How many games the death timeline is averaged over.
pub fn scoped_match_count(conn: &Connection, scope: &Scope) -> Rows<i64> {
    let mut sql = Sql::new(
        "SELECT COUNT(*) FROM match_players mp JOIN matches m ON m.match_id = mp.match_id \
         WHERE mp.account_id = ? AND m.game_mode = ? AND m.duration_s > 0",
        [scope.account_id.into(), scope.game_mode.clone().into()],
    );
    sql.push(time_clause(scope, "m")).push(badge_clause(scope, "mp.team", "m"));
    conn.query_row(&sql.text, params_from_iter(&sql.params), |row| row.get(0))
}

/// The player's deaths as (match_id, game_time_s). Untimed ones have no place on a
/// timeline, so they are left out.
pub fn personal_death_times(conn: &Connection, scope: &Scope) -> Rows<Vec<(i64, i64)>> {
    let mut sql = Sql::new(
        "SELECT me.match_id, ke.game_time_s FROM match_players me \
         JOIN kill_events ke ON ke.match_id = me.match_id AND ke.victim_slot = me.player_slot \
         JOIN matches m ON m.match_id = me.match_id \
         WHERE me.account_id = ? AND m.game_mode = ? AND m.duration_s > 0 AND ke.game_time_s IS NOT NULL",
        [scope.account_id.into(), scope.game_mode.clone().into()],
    );
    sql.push(time_clause(scope, "m")).push(badge_clause(scope, "me.team", "m"));
    query_all(conn, &sql.text, &sql.params, |row| Ok((row.get(0)?, row.get(1)?)))
}

/// Everyone else's deaths on one hero, for comparison.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PopulationDeaths {
    /// Player-games, those without a death included.
    pub games: i64,
    /// Deaths per game minute, without a cap: `stats::deaths` folds the tail.
    pub by_minute: HashMap<i64, i64>,
}

impl PopulationDeaths {
    /// Every hero together.
    pub fn pooled(by_hero: &HashMap<i64, PopulationDeaths>) -> Self {
        let mut all = PopulationDeaths::default();
        for hero in by_hero.values() {
            all.games += hero.games;
            for (minute, deaths) in &hero.by_minute {
                *all.by_minute.entry(*minute).or_default() += deaths;
            }
        }
        all
    }
}

/// Everyone else's deaths, per hero they played.
pub fn population_death_timeline(conn: &Connection, scope: &Scope) -> Rows<HashMap<i64, PopulationDeaths>> {
    // The games and their deaths take the same filters, so deaths per game is honest.
    let grouped = |select: &str, deaths: &str, group_by: &str| {
        let mut sql = Sql::new(
            format!(
                "SELECT v.hero_id, {select} FROM match_players v JOIN matches m ON m.match_id = v.match_id {deaths} \
                 WHERE v.account_id != ? AND m.game_mode = ? AND m.duration_s > 0"
            ),
            [scope.account_id.into(), scope.game_mode.clone().into()],
        );
        sql.push(baseline_time_clause(scope, "m"))
            .push(baseline_badge_clause(scope, "v.team", "m"))
            .push_text(&format!(" GROUP BY {group_by}"));
        sql
    };
    let games = grouped("COUNT(*)", "", "v.hero_id");
    let mut by_hero: HashMap<i64, PopulationDeaths> = query_all(conn, &games.text, &games.params, |row| {
        Ok((row.get(0)?, PopulationDeaths { games: row.get(1)?, by_minute: HashMap::new() }))
    })?
    .into_iter()
    .collect();
    let deaths = grouped(
        "ke.game_time_s / 60 AS minute, COUNT(*)",
        "JOIN kill_events ke ON ke.match_id = v.match_id AND ke.victim_slot = v.player_slot \
         AND ke.game_time_s IS NOT NULL",
        "v.hero_id, minute",
    );
    let deaths: Vec<(i64, i64, i64)> =
        query_all(conn, &deaths.text, &deaths.params, |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
    for (hero_id, minute, deaths) in deaths {
        by_hero.entry(hero_id).or_default().by_minute.insert(minute, deaths);
    }
    Ok(by_hero)
}
