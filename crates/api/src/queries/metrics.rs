//! Continuous metrics: performance, laning, early deaths.
//!
//! Personal queries return one row per match, because the statistics need the spread
//! and not only the mean. Baselines are population means computed live from everyone
//! else's rows: only win rates and item timings have a stored baseline.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::LazyLock;

use chrono::{DateTime, Utc};
use rusqlite::types::Value;
use rusqlite::{Connection, Row, params_from_iter};
use stats::laning::LANE_END_S;
use stats::sessions::Timed;
use tracker::db::{get_instant, query_all};

use super::{Sql, badge_clause, baseline_badge_clause, baseline_time_clause, id_in, time_clause};
use crate::scope::Scope;

type Rows<T> = rusqlite::Result<T>;

/// One metric. Its SQL expression serves both the personal value and the population
/// average, so the two sides can't measure different things.
pub struct MetricDef {
    pub key: &'static str,
    pub label: &'static str,
    pub expr: Cow<'static, str>,
    /// Which direction counts as good. The verdict math itself never knows.
    pub higher_is_better: bool,
}

const fn metric(key: &'static str, label: &'static str, expr: &'static str, higher_is_better: bool) -> MetricDef {
    MetricDef { key, label, expr: Cow::Borrowed(expr), higher_is_better }
}

/// The full-game metrics, in display order. Every expression reads only the `mp` alias
/// over `v_account_matches`, which carries the match's duration too.
pub static PERF_METRICS: [MetricDef; 10] = [
    metric("net_worth_per_min", "Net worth / min", "mp.net_worth * 60.0 / mp.duration_s", true),
    metric("kills", "Kills", "mp.kills", true),
    metric("deaths", "Deaths", "mp.deaths", false),
    metric("assists", "Assists", "mp.assists", true),
    metric("last_hits", "Last hits", "mp.last_hits", true),
    metric("denies", "Denies", "mp.denies", true),
    metric("player_damage", "Player damage", "mp.player_damage", true),
    metric("obj_damage", "Obj damage", "mp.obj_damage", true),
    metric("healing", "Healing", "mp.healing", true),
    metric("player_damage_taken", "Damage taken", "mp.player_damage_taken", false),
];

/// The lane-end metrics, in display order. They are raw cumulative values, comparable
/// because every player is read at the same mark.
///
/// `lane_deaths` counts deaths by the mark to an opponent from your own lane pair. A
/// tower kill (no killer slot) or an untimed one can't be placed, so it is left out. A
/// match with no such death is a real 0.
pub static LANING_METRICS: LazyLock<[MetricDef; 4]> = LazyLock::new(|| {
    [
        metric("net_worth", "Net worth @ lane end", "ls.net_worth", true),
        metric("last_hits", "Last hits @ lane end", "ls.last_hits", true),
        metric("denies", "Denies @ lane end", "ls.denies", true),
        MetricDef {
            key: "lane_deaths",
            label: "Lane deaths @ lane end",
            expr: Cow::Owned(format!(
                "(SELECT COUNT(*) FROM kill_events ke \
                 JOIN match_players opp ON opp.match_id = ke.match_id AND opp.player_slot = ke.killer_slot \
                 WHERE ke.match_id = ls.match_id AND ke.victim_slot = ls.player_slot \
                 AND opp.team != mp.team AND (opp.lane + 1) / 2 = (mp.lane + 1) / 2 \
                 AND ke.game_time_s <= {LANE_END_S})"
            )),
            higher_is_better: false,
        },
    ]
});

/// Each metric's expression inside `wrap` ("" or "AVG"), as a select list.
fn select_list(metrics: &[MetricDef], wrap: &str) -> String {
    metrics.iter().map(|m| format!("{wrap}({})", m.expr)).collect::<Vec<_>>().join(", ")
}

/// The metric columns, which come after `skip` others.
fn metric_values(row: &Row<'_>, skip: usize, metrics: &[MetricDef]) -> Rows<Vec<Option<f64>>> {
    (skip..skip + metrics.len()).map(|column| row.get(column)).collect()
}

/// One of the account's matches.
#[derive(Debug, Clone, PartialEq)]
pub struct MetricRow {
    pub hero_id: i64,
    /// The match is only known from a summary, so some values are still missing.
    pub provisional: bool,
    /// In the order of the metric table; None is unknown.
    pub values: Vec<Option<f64>>,
}

/// The account's scoped matches with the performance metrics. Summaries count: a missing
/// duration only leaves net worth per minute unknown.
pub fn personal_performance(conn: &Connection, scope: &Scope) -> Rows<Vec<MetricRow>> {
    let mut sql = Sql::new(
        format!(
            "SELECT mp.hero_id, mp.source = 'summary', {} FROM v_account_matches mp \
             WHERE mp.account_id = ? AND mp.game_mode = ? AND (mp.duration_s IS NULL OR mp.duration_s > 0)",
            select_list(&PERF_METRICS, "")
        ),
        [scope.account_id.into(), scope.game_mode.clone().into()],
    );
    sql.push(time_clause(scope, "mp")).push(badge_clause(scope, "mp.team", "mp"));
    query_all(conn, &sql.text, &sql.params, |row| {
        Ok(MetricRow { hero_id: row.get(0)?, provisional: row.get(1)?, values: metric_values(row, 2, &PERF_METRICS)? })
    })
}

/// One match of the time series behind Trends.
#[derive(Debug, Clone, PartialEq)]
pub struct SeriesRow {
    pub at: DateTime<Utc>,
    pub hero_id: i64,
    pub won: bool,
    pub provisional: bool,
    pub values: Vec<Option<f64>>,
}

impl Timed for SeriesRow {
    fn played_at(&self) -> DateTime<Utc> {
        self.at
    }
}

/// `personal_performance` oldest first, with the result of each match. A match whose
/// result is unknown is dropped: it must not count as a loss.
pub fn performance_series(conn: &Connection, scope: &Scope, my_hero_id: Option<i64>) -> Rows<Vec<SeriesRow>> {
    let mut sql = Sql::new(
        format!(
            "SELECT mp.hero_id, mp.won, mp.source = 'summary', {}, mp.start_time FROM v_account_matches mp \
             WHERE mp.account_id = ? AND mp.game_mode = ? AND (mp.duration_s IS NULL OR mp.duration_s > 0) \
             AND mp.won IS NOT NULL",
            select_list(&PERF_METRICS, "")
        ),
        [scope.account_id.into(), scope.game_mode.clone().into()],
    );
    sql.push(time_clause(scope, "mp"))
        .push(badge_clause(scope, "mp.team", "mp"))
        .push(id_in(my_hero_id.as_ref().map(std::slice::from_ref), "mp.hero_id"))
        .push_text(" ORDER BY mp.start_time ASC, mp.match_id ASC");
    query_all(conn, &sql.text, &sql.params, |row| {
        Ok(SeriesRow {
            at: get_instant(row, "start_time")?,
            hero_id: row.get(0)?,
            won: row.get(1)?,
            provisional: row.get(2)?,
            values: metric_values(row, 3, &PERF_METRICS)?,
        })
    })
}

/// Population means over `games` player-games.
#[derive(Debug, Clone, PartialEq)]
pub struct MetricMeans {
    pub games: i64,
    /// In the order of the metric table; None when nobody has the metric.
    pub means: Vec<Option<f64>>,
}

/// The population means a player's metrics are compared with.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MetricBaseline {
    pub by_hero: HashMap<i64, MetricMeans>,
    /// Pooled over exactly the heroes the player played; None when there are none.
    pub overall: Option<MetricMeans>,
}

/// Average the metrics over `population` (a FROM and WHERE), per hero and pooled.
fn baseline_means(
    conn: &Connection,
    metrics: &[MetricDef],
    population: Sql,
    my_hero_ids: &[i64],
) -> Rows<MetricBaseline> {
    let averages = select_list(metrics, "AVG");
    let means = |row: &Row<'_>| Ok(MetricMeans { games: row.get(1)?, means: metric_values(row, 2, metrics)? });

    let per_hero = format!("SELECT mp.hero_id, COUNT(*), {averages}{} GROUP BY mp.hero_id", population.text);
    let by_hero = query_all(conn, &per_hero, &population.params, |row| Ok((row.get(0)?, means(row)?)))?;
    let mut baseline = MetricBaseline { by_hero: by_hero.into_iter().collect(), overall: None };

    if !my_hero_ids.is_empty() {
        let mut pooled = Sql::new(format!("SELECT NULL, COUNT(*), {averages}"), []);
        pooled.push(population).push(id_in(Some(my_hero_ids), "mp.hero_id"));
        baseline.overall = Some(conn.query_row(&pooled.text, params_from_iter(&pooled.params), means)?);
    }
    Ok(baseline)
}

/// Everyone else's means for the performance metrics. Full metadata only: a baseline
/// must not rest on another account's summaries. Each row is placed by its OWN team's
/// badge, as on the personal side.
pub fn baseline_performance(conn: &Connection, scope: &Scope, my_hero_ids: &[i64]) -> Rows<MetricBaseline> {
    let mut population = Sql::new(
        " FROM v_account_matches mp \
         WHERE mp.source = 'full' AND mp.account_id != ? AND mp.game_mode = ? AND mp.duration_s > 0",
        [scope.account_id.into(), scope.game_mode.clone().into()],
    );
    population.push(baseline_time_clause(scope, "mp")).push(baseline_badge_clause(scope, "mp.team", "mp"));
    baseline_means(conn, &PERF_METRICS, population, my_hero_ids)
}

// ── Laning ───────────────────────────────────────────────────────────────────

/// Lane-end snapshots with their player and match. A match without one has no row, so it
/// drops out instead of counting as 0. A game shorter than the mark has one, from before
/// the lane ended, so both readers also ask for `LANE_END_S`, as early deaths do.
const LANING_FROM: &str = " FROM laning_stats ls \
     JOIN match_players mp ON mp.match_id = ls.match_id AND mp.player_slot = ls.player_slot \
     JOIN matches m ON m.match_id = ls.match_id";

/// One of the account's matches at the lane-end mark, with its result.
#[derive(Debug, Clone, PartialEq)]
pub struct LaningOutcome {
    pub hero_id: i64,
    pub won: bool,
    /// In the order of `LANING_METRICS`; None is unknown.
    pub values: Vec<Option<f64>>,
}

pub fn personal_laning_outcomes(conn: &Connection, scope: &Scope) -> Rows<Vec<LaningOutcome>> {
    let mut sql = Sql::new(
        format!(
            "SELECT mp.hero_id, mp.won, {}{LANING_FROM} \
             WHERE mp.account_id = ? AND m.game_mode = ? AND m.duration_s >= {LANE_END_S}",
            select_list(&*LANING_METRICS, "")
        ),
        [scope.account_id.into(), scope.game_mode.clone().into()],
    );
    sql.push(time_clause(scope, "m")).push(badge_clause(scope, "mp.team", "m"));
    query_all(conn, &sql.text, &sql.params, |row| {
        Ok(LaningOutcome { hero_id: row.get(0)?, won: row.get(1)?, values: metric_values(row, 2, &*LANING_METRICS)? })
    })
}

/// The same matches without their results. Never provisional: only full metadata has a
/// lane-end snapshot.
pub fn personal_laning(conn: &Connection, scope: &Scope) -> Rows<Vec<MetricRow>> {
    let outcomes = personal_laning_outcomes(conn, scope)?;
    Ok(outcomes
        .into_iter()
        .map(|row| MetricRow { hero_id: row.hero_id, provisional: false, values: row.values })
        .collect())
}

/// Everyone else's means at the lane-end mark.
pub fn baseline_laning(conn: &Connection, scope: &Scope, my_hero_ids: &[i64]) -> Rows<MetricBaseline> {
    let mut population = Sql::new(
        format!("{LANING_FROM} WHERE mp.account_id != ? AND m.game_mode = ? AND m.duration_s >= {LANE_END_S}"),
        [scope.account_id.into(), scope.game_mode.clone().into()],
    );
    population.push(baseline_time_clause(scope, "m")).push(baseline_badge_clause(scope, "mp.team", "m"));
    baseline_means(conn, &*LANING_METRICS, population, my_hero_ids)
}

// ── Early deaths ─────────────────────────────────────────────────────────────

/// How many games can be judged, and how many of them had a death by the lane-end mark.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EarlyDeaths {
    pub games: i64,
    pub games_with: i64,
}

/// Whether a player died by the lane-end mark: 1, 0, or NULL when the death records can't
/// say. It is 0 only when every recorded death has a time and none is early, so a missing
/// or untimed death never passes for a "no".
fn early_death_expr() -> String {
    format!(
        "(SELECT CASE WHEN COUNT(CASE WHEN ke.game_time_s <= {LANE_END_S} THEN 1 END) > 0 THEN 1 \
         WHEN COUNT(ke.game_time_s) >= mp.deaths THEN 0 END \
         FROM kill_events ke WHERE ke.match_id = mp.match_id AND ke.victim_slot = mp.player_slot)"
    )
}

/// Count the players that `filter` selects. COUNT and SUM skip the unknown games, and
/// matches that ended before the mark are left out. Summaries have no death times, so
/// this reads match_players only.
fn count_early_deaths(conn: &Connection, scope: &Scope, filter: Sql) -> Rows<EarlyDeaths> {
    let died_early = early_death_expr();
    let mut sql = Sql::new(
        format!(
            "SELECT COUNT({died_early}), COALESCE(SUM({died_early}), 0) \
             FROM match_players mp JOIN matches m ON m.match_id = mp.match_id \
             WHERE m.game_mode = ? AND m.duration_s >= {LANE_END_S}"
        ),
        [Value::from(scope.game_mode.clone())],
    );
    sql.push(filter);
    conn.query_row(&sql.text, params_from_iter(&sql.params), |row| {
        Ok(EarlyDeaths { games: row.get(0)?, games_with: row.get(1)? })
    })
}

pub fn personal_early_deaths(conn: &Connection, scope: &Scope) -> Rows<EarlyDeaths> {
    let mut mine = Sql::new(" AND mp.account_id = ?", [scope.account_id.into()]);
    mine.push(time_clause(scope, "m")).push(badge_clause(scope, "mp.team", "m"));
    count_early_deaths(conn, scope, mine)
}

/// Everyone else's games on the heroes the player played.
pub fn baseline_early_deaths(conn: &Connection, scope: &Scope, my_hero_ids: &[i64]) -> Rows<EarlyDeaths> {
    let mut field = Sql::new(" AND mp.account_id != ?", [scope.account_id.into()]);
    field
        .push(id_in(Some(my_hero_ids), "mp.hero_id"))
        .push(baseline_time_clause(scope, "m"))
        .push(baseline_badge_clause(scope, "mp.team", "m"));
    count_early_deaths(conn, scope, field)
}
