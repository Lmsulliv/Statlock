//! The live baselines are loaded as sums per hero and averaged afterwards. That must give
//! the numbers SQL gives when it averages the pooled rows itself.

use api::queries::deaths::{PopulationDeaths, population_death_timeline};
use api::queries::metrics::{
    LANING_METRICS, MetricBaseline, MetricDef, PERF_METRICS, baseline_early_deaths, baseline_laning,
    baseline_performance,
};
use api::queries::population_size;
use api::scope::Scope;
use api::service::metrics::performance;
use rusqlite::params;

use crate::habits::{WHEN, add_hero, own_account};
use crate::world::World;

const ME: i64 = 1;
const HEROES: [i64; 3] = [7, 8, 9];
const MATCHES: i64 = 40;

const PERFORMANCE_ROWS: &str = "FROM v_account_matches mp \
     WHERE mp.source = 'full' AND mp.account_id != 1 AND mp.game_mode = '1' AND mp.duration_s > 0";
const LANING_ROWS: &str = "FROM laning_stats ls \
     JOIN match_players mp ON mp.match_id = ls.match_id AND mp.player_slot = ls.player_slot \
     JOIN matches m ON m.match_id = ls.match_id \
     WHERE mp.account_id != 1 AND m.game_mode = '1' AND m.duration_s > 0";

/// Heroes with unequal numbers of games and awkward values, some of them unknown.
fn uneven_world() -> World {
    let world = World::empty();
    let tx = world.db.conn.unchecked_transaction().unwrap();
    for hero in HEROES {
        add_hero(&world, hero, &format!("Hero {hero}"));
    }
    own_account(&world, ME);
    for id in 1..=MATCHES {
        world.exec(
            "INSERT INTO matches(match_id, start_time, duration_s, game_mode, winning_team, average_badge_team0,
                                 average_badge_team1, raw_json, ingested_at)
             VALUES (?, ?, ?, '1', 0, 50, 50, '{}', ?)",
            params![id, WHEN, 1507 + id * 13, WHEN],
        );
        for slot in 1..=6 {
            let n = id * 7 + slot * 11;
            let hero = HEROES[if n % 5 == 0 { 2 } else { (n % 2) as usize }];
            world.exec(
                "INSERT INTO match_players(match_id, player_slot, account_id, hero_id, team, lane, won, net_worth,
                                           kills, deaths, assists, last_hits, denies, player_damage, obj_damage,
                                           healing, player_damage_taken)
                 VALUES (?1, ?2, ?2, ?3, ?4, ?5, 1, ?6, ?7, ?8, ?6 % 13, ?6 % 101, ?9, ?6 * 3, ?6 % 997, ?6 % 503, ?10)",
                params![
                    id,
                    slot,
                    hero,
                    slot % 2,
                    1 + slot % 3,
                    9000 + n * 17,
                    n % 9,
                    1 + n % 3,
                    (n % 3 != 0).then_some(n % 7),
                    (n % 4 != 0).then_some(20_000 + n * 31),
                ],
            );
            world.exec(
                "INSERT INTO laning_stats(match_id, player_slot, net_worth, last_hits, denies, sampled_at_s)
                 VALUES (?, ?, ?, ?, ?, 540)",
                params![id, slot, 3000 + n * 3, n % 41, (n % 3 != 0).then_some(n % 5)],
            );
            for death in 0..1 + n % 3 {
                world.exec(
                    "INSERT INTO kill_events(match_id, game_time_s, victim_slot, killer_slot) VALUES (?, ?, ?, ?)",
                    [id, 100 + n % 400 + death * 300, slot, 1 + slot % 6],
                );
            }
        }
    }
    tx.commit().unwrap();
    world
}

fn account(account_id: i64) -> Scope {
    Scope { account_id: Some(account_id), ..Default::default() }
}

/// Each metric's average and known games over `rows`, straight from SQL.
fn averages(world: &World, metrics: &[MetricDef], rows: &str, heroes: &str) -> Vec<(Option<f64>, i64)> {
    metrics
        .iter()
        .map(|metric| {
            let sql = format!("SELECT AVG({0}), COUNT({0}) {rows} AND mp.hero_id IN ({heroes})", metric.expr);
            world.db.query_row(&sql, [], |row| Ok((row.get(0)?, row.get(1)?))).unwrap()
        })
        .collect()
}

fn assert_same_averages(world: &World, metrics: &[MetricDef], rows: &str, baseline: &MetricBaseline) {
    for heroes in [&[7][..], &[8], &[9], &[7, 9], &[7, 8, 9], &[7, 404], &[404]] {
        let list = heroes.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
        let expected = averages(world, metrics, rows, &list);
        for (i, (mean, games)) in expected.into_iter().enumerate() {
            let sum = baseline.pooled(heroes, i);
            assert_eq!(sum.games, games, "{} on {heroes:?}", metrics[i].key);
            let same = match (sum.mean(), mean) {
                (Some(ours), Some(sql)) => (ours - sql).abs() <= sql.abs() * 1e-12,
                (ours, sql) => ours == sql,
            };
            assert!(same, "{} on {heroes:?}: {:?} is not {mean:?}", metrics[i].key, sum.mean());
        }
    }
}

#[test]
fn pooled_sums_give_the_averages_sql_gives() {
    let world = uneven_world();
    let performance = baseline_performance(&world.db, &account(ME)).unwrap();
    assert_same_averages(&world, &PERF_METRICS, PERFORMANCE_ROWS, &performance);
    let laning = baseline_laning(&world.db, &account(ME)).unwrap();
    assert_same_averages(&world, &*LANING_METRICS, LANING_ROWS, &laning);
}

/// A mean over 100 of 200 games is a sample of 100. Counting all 200 could pass a thin
/// baseline as a solid one.
#[test]
fn a_metrics_baseline_games_are_the_ones_that_know_it() {
    let world = uneven_world();
    let report = performance(&world.ctx(), &account(ME)).unwrap();
    let known = |column: &str| {
        world
            .db
            .count(&format!("SELECT COUNT({column}) FROM match_players WHERE account_id != 1 AND hero_id IN (7, 8, 9)"))
    };
    let shown = |key: &str| {
        let metric = report.rows[0].metrics.iter().find(|metric| metric.key == key).unwrap();
        metric.fields.baseline_games
    };
    assert_eq!((shown("kills"), shown("denies")), (known("kills"), known("denies")));
    assert!(shown("denies") < shown("kills"));
}

/// The same check for the two counts: every hero together is the whole population.
#[test]
fn early_deaths_and_the_death_timeline_add_up_over_the_heroes() {
    let world = uneven_world();
    let early = baseline_early_deaths(&world.db, &account(ME)).unwrap();
    let early: api::queries::metrics::EarlyDeaths = early.into_values().sum();
    let died_early = "SELECT COUNT(DISTINCT match_id * 100 + victim_slot) FROM kill_events
                       WHERE victim_slot != 1 AND game_time_s <= 600";
    assert_eq!((early.games, early.games_with), (MATCHES * 5, world.db.count(died_early)));

    let by_hero = population_death_timeline(&world.db, &account(ME)).unwrap();
    assert_eq!(by_hero.len(), HEROES.len());
    let all = PopulationDeaths::pooled(&by_hero);
    assert_eq!(all.games, population_size(&world.db, &account(ME)).unwrap().games);
    for (minute, deaths) in &all.by_minute {
        let sql = format!("SELECT COUNT(*) FROM kill_events WHERE victim_slot != 1 AND game_time_s / 60 = {minute}");
        assert_eq!(*deaths, world.db.count(&sql), "minute {minute}");
    }
    assert_eq!(
        all.by_minute.values().sum::<i64>(),
        world.db.count("SELECT COUNT(*) FROM kill_events WHERE victim_slot != 1")
    );
}
