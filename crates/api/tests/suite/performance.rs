//! Performance: per-hero and overall rows, the live population baseline, the flipped
//! direction of deaths, and the personal-only fallback. The math itself is tested in the
//! stats crate.

use api::scope::Scope;
use api::service::metrics::{MetricFields, MetricsRow, RowScope, performance};
use rusqlite::params;
use serde_json::json as j;
use stats::{Verdict, mean_verdict};

use crate::habits::{WHEN, add_hero, own_account};
use crate::world::{World, json, one_of_many};

const ME: i64 = 1;
const POP: i64 = 2;
/// The hero both I and the population play.
const WRAITH: i64 = 7;
/// A hero only I play, so without a population.
const SOLO: i64 = 8;

// Matches last 10 minutes, so net worth per minute is a tenth of the net worth.
const OWNER_NW: [i64; 6] = [3000, 3100, 2900, 3050, 2950, 3000];
const OWNER_DEATHS: [i64; 6] = [2, 3, 2, 3, 2, 3];
const OWNER_DMG_TAKEN: [i64; 6] = [40000, 42000, 38000, 41000, 39000, 40000];
const POP_NW: [i64; 6] = [2000, 2100, 1900, 2050, 1950, 2000];
const POP_DEATHS: [i64; 6] = [6, 7, 5, 6, 6, 6];
const POP_DMG_TAKEN: [i64; 6] = [60000, 62000, 58000, 61000, 59000, 60000];
/// Times the population's six games are repeated, to clear the baseline floor without
/// changing a mean.
const POP_COPIES: i64 = 17;

fn add_match(world: &World, id: i64) {
    world.exec(
        "INSERT INTO matches(match_id, start_time, duration_s, game_mode, winning_team,
                             average_badge_team0, average_badge_team1, raw_json, ingested_at)
         VALUES (?, ?, 600, '1', 0, 50, 50, '{}', ?)",
        params![id, WHEN, WHEN],
    );
}

fn add_player(world: &World, id: i64, account: i64, hero: i64, net_worth: i64, deaths: i64, damage: Option<i64>) {
    let team = i64::from(account != ME);
    world.exec(
        "INSERT INTO match_players(match_id, player_slot, account_id, hero_id, team, won, net_worth, deaths,
                                   player_damage_taken)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        params![id, team + 1, account, hero, team, 1 - team, net_worth, deaths, damage],
    );
}

fn seeded() -> World {
    let world = World::empty();
    let tx = world.db.conn.unchecked_transaction().unwrap();
    add_hero(&world, WRAITH, "Wraith");
    add_hero(&world, SOLO, "Solo");
    own_account(&world, ME);
    // The first copy of the population's games shares my matches.
    for copy in 0..POP_COPIES {
        for i in 0..6 {
            let id = 1000 + copy * 10 + i as i64;
            add_match(&world, id);
            if copy == 0 {
                add_player(&world, id, ME, WRAITH, OWNER_NW[i], OWNER_DEATHS[i], Some(OWNER_DMG_TAKEN[i]));
            }
            add_player(&world, id, one_of_many(POP, id), WRAITH, POP_NW[i], POP_DEATHS[i], Some(POP_DMG_TAKEN[i]));
        }
    }
    for i in 0..5 {
        add_match(&world, 5000 + i);
        add_player(&world, 5000 + i, ME, SOLO, 1500 + i * 10, 4, None);
    }
    tx.commit().unwrap();
    world
}

fn rows(world: &World) -> Vec<MetricsRow> {
    performance(&world.ctx(), &Scope::default()).unwrap().rows
}

fn fields(rows: &[MetricsRow], hero: i64, key: &str) -> MetricFields {
    let row = rows.iter().find(|row| row.hero.hero_id == Some(hero)).unwrap();
    row.metrics.iter().find(|metric| metric.key == key).unwrap().fields.clone()
}

#[test]
fn rows_are_overall_then_heroes_alphabetical() {
    let world = seeded();
    let result = performance(&world.ctx(), &Scope::default()).unwrap();
    assert!(!result.provisional);
    let scopes: Vec<_> = result.rows.iter().map(|row| row.scope).collect();
    assert_eq!(scopes, [RowScope::Overall, RowScope::Hero, RowScope::Hero]);
    assert_eq!((result.rows[0].hero.hero_id, result.rows[0].games), (None, 11)); // 6 Wraith + 5 Solo
    let names: Vec<_> = result.rows[1..].iter().map(|row| row.hero.hero_name.as_deref().unwrap()).collect();
    assert_eq!(names, ["Solo", "Wraith"]);
}

#[test]
fn the_overall_row_names_no_hero_and_every_metric_entry_is_complete() {
    let rows = json(rows(&seeded()));
    let overall = &rows[0];
    assert_eq!(overall["scope"], "overall");
    for key in ["hero_id", "hero_name", "hero_image_url"] {
        assert_eq!(overall.get(key), Some(&j!(null)), "{key}");
    }
    let mut keys: Vec<_> = overall["metrics"][0].as_object().unwrap().keys().cloned().collect();
    keys.sort_unstable();
    let expected = [
        "baseline_games",
        "baseline_mean",
        "baseline_players",
        "ci_high",
        "ci_low",
        "delta",
        "games",
        "games_needed",
        "higher_is_better",
        "key",
        "label",
        "left_out_games",
        "mean",
        "priority",
        "verdict",
        "verdict_reason",
    ];
    assert_eq!(keys, expected);
}

#[test]
fn net_worth_per_min_is_a_clear_strength_against_the_population() {
    let nw = fields(&rows(&seeded()), WRAITH, "net_worth_per_min");
    assert_eq!((nw.games, nw.mean), (6, Some(300.0)));
    // The population excludes me.
    assert_eq!((nw.baseline_mean, nw.baseline_games), (Some(200.0), 6 * POP_COPIES));
    assert_eq!(nw.delta, Some(100.0));
    assert_eq!(nw.verdict, Verdict::ClearStrength);
    assert!(nw.ci_low.unwrap() < 300.0 && nw.ci_high.unwrap() > 300.0);
}

#[test]
fn metrics_where_lower_is_better_are_flipped() {
    let rows = rows(&seeded());
    let cases = [("deaths", OWNER_DEATHS, 2.5, 6.0), ("player_damage_taken", OWNER_DMG_TAKEN, 40000.0, 60000.0)];
    for (key, mine, mean, field) in cases {
        let metric = fields(&rows, WRAITH, key);
        assert_eq!((metric.games, metric.mean, metric.baseline_mean), (6, Some(mean), Some(field)), "{key}");
        // To the math, being below the baseline is a weakness.
        assert_eq!(mean_verdict(&mine.map(|v| v as f64), field, None), Verdict::ClearWeakness);
        assert_eq!(metric.verdict, Verdict::ClearStrength, "{key}");
        let entry = rows[0].metrics.iter().find(|metric| metric.key == key).unwrap();
        assert!(!entry.higher_is_better);
    }
}

#[test]
fn a_metric_nobody_has_is_never_compared() {
    let healing = fields(&rows(&seeded()), WRAITH, "healing");
    assert_eq!((healing.games, healing.mean), (0, None));
    assert_eq!((healing.baseline_mean, healing.baseline_games), (None, 0));
    assert_eq!(healing.verdict, Verdict::NotEnoughData);
}

#[test]
fn a_hero_only_i_play_has_no_baseline() {
    let nw = fields(&rows(&seeded()), SOLO, "net_worth_per_min");
    assert!(nw.mean.is_some());
    assert_eq!((nw.baseline_mean, nw.baseline_games), (None, 0));
    assert_eq!(nw.verdict, Verdict::NotEnoughData);
}

#[test]
fn an_empty_database_returns_no_rows() {
    let world = World::empty();
    let body = json(performance(&world.ctx(), &Scope::default()).unwrap());
    assert_eq!(body, j!({"provisional": false, "rows": []}));
}
