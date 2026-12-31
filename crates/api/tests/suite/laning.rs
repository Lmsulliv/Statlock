//! The laning report: rows, the live population baseline at the lane-end mark, and lane
//! deaths. Deriving the snapshots from match data is tested in the ingest crate.

use api::queries::metrics::{LANING_METRICS, personal_laning};
use api::scope::Scope;
use api::service::metrics::{MetricFields, MetricsRow, RowScope, laning};
use rusqlite::params;
use stats::Verdict;
use stats::laning::LANE_END_S;

use crate::habits::{WHEN, add_hero, own_account};
use crate::world::{World, one_of_many};

const ME: i64 = 1;
const POP: i64 = 2;
/// The hero both I and the population play.
const WRAITH: i64 = 7;
/// A hero only I play, so without a population.
const SOLO: i64 = 8;

// At the lane-end mark: raw values, not per minute.
const OWNER_NW: [i64; 6] = [5000, 5100, 4900, 5050, 4950, 5000];
const OWNER_LH: [i64; 6] = [40, 42, 38, 41, 39, 40];
const POP_NW: [i64; 6] = [3000, 3100, 2900, 3050, 2950, 3000];
const POP_LH: [i64; 6] = [25, 26, 24, 25, 24, 26];
/// Times the population's six rows are repeated, to clear the baseline floor without
/// changing a mean.
const POP_COPIES: i64 = 17;

fn add_match(world: &World, id: i64) {
    world.exec(
        "INSERT INTO matches(match_id, start_time, duration_s, game_mode, winning_team,
                             average_badge_team0, average_badge_team1, raw_json, ingested_at)
         VALUES (?, ?, 1800, '1', 0, 50, 50, '{}', ?)",
        params![id, WHEN, WHEN],
    );
}

fn add_player(world: &World, id: i64, slot: i64, account: i64, hero: i64, team: i64, lane: Option<i64>) {
    world.exec(
        "INSERT INTO match_players(match_id, player_slot, account_id, hero_id, team, lane, won)
         VALUES (?, ?, ?, ?, ?, ?, 1)",
        params![id, slot, account, hero, team, lane],
    );
}

fn add_snapshot(world: &World, id: i64, slot: i64, net_worth: i64, last_hits: i64) {
    world.exec(
        "INSERT INTO laning_stats(match_id, player_slot, net_worth, last_hits, denies, sampled_at_s)
         VALUES (?, ?, ?, ?, 5, 540)",
        [id, slot, net_worth, last_hits],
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
                add_player(&world, id, 1, ME, WRAITH, 0, None);
                add_snapshot(&world, id, 1, OWNER_NW[i], OWNER_LH[i]);
            }
            add_player(&world, id, 2, one_of_many(POP, id), WRAITH, 1, None);
            add_snapshot(&world, id, 2, POP_NW[i], POP_LH[i]);
        }
    }
    for i in 0..5 {
        add_match(&world, 5000 + i);
        add_player(&world, 5000 + i, 1, ME, SOLO, 0, None);
        add_snapshot(&world, 5000 + i, 1, 2500 + i * 10, 20);
    }
    tx.commit().unwrap();
    world
}

fn rows(world: &World) -> Vec<MetricsRow> {
    laning(&world.ctx(), &Scope::default()).unwrap()
}

fn fields(rows: &[MetricsRow], hero: Option<i64>, key: &str) -> MetricFields {
    let row = rows.iter().find(|row| row.hero.hero_id == hero).unwrap();
    row.metrics.iter().find(|metric| metric.key == key).unwrap().fields.clone()
}

#[test]
fn rows_are_overall_then_heroes_alphabetical() {
    let rows = rows(&seeded());
    let scopes: Vec<_> = rows.iter().map(|row| row.scope).collect();
    assert_eq!(scopes, [RowScope::Overall, RowScope::Hero, RowScope::Hero]);
    assert_eq!((rows[0].hero.hero_id, rows[0].games), (None, 11)); // 6 Wraith + 5 Solo
    let names: Vec<_> = rows[1..].iter().map(|row| row.hero.hero_name.as_deref().unwrap()).collect();
    assert_eq!(names, ["Solo", "Wraith"]);
}

#[test]
fn net_worth_at_lane_end_is_a_clear_strength() {
    let nw = fields(&rows(&seeded()), Some(WRAITH), "net_worth");
    assert_eq!((nw.games, nw.mean), (6, Some(5000.0)));
    // The population excludes me.
    assert_eq!((nw.baseline_mean, nw.baseline_games), (Some(3000.0), 6 * POP_COPIES));
    assert_eq!((nw.delta, nw.verdict), (Some(2000.0), Verdict::ClearStrength));
}

#[test]
fn a_hero_only_i_play_has_no_baseline() {
    let nw = fields(&rows(&seeded()), Some(SOLO), "net_worth");
    assert!(nw.mean.is_some());
    assert_eq!((nw.baseline_mean, nw.verdict), (None, Verdict::NotEnoughData));
}

/// The last snapshot of a five-minute game is not the end of laning, for me or the field.
#[test]
fn a_game_that_ended_before_the_mark_is_left_out() {
    let world = seeded();
    for (id, duration) in [(9000, LANE_END_S - 1), (9001, LANE_END_S)] {
        add_match(&world, id);
        world.exec("UPDATE matches SET duration_s = ? WHERE match_id = ?", [duration, id]);
        for (slot, account) in [(1, ME), (2, POP)] {
            add_player(&world, id, slot, account, WRAITH, slot - 1, None);
            add_snapshot(&world, id, slot, 1000, 5);
        }
    }
    let nw = fields(&rows(&world), Some(WRAITH), "net_worth");
    assert_eq!((nw.games, nw.baseline_games), (7, 6 * POP_COPIES + 1));
}

#[test]
fn an_empty_database_returns_no_rows() {
    assert_eq!(rows(&World::empty()), []);
}

// ── Lane deaths: killed by an opponent of my own lane pair, by the mark ──────

// I am slot 1, team 0, lane 1, so my lane pair is lanes 1 and 2.
const PAIR_OPP: Option<i64> = Some(2);
const OTHER_LANE_OPP: Option<i64> = Some(3);
const TEAMMATE: Option<i64> = Some(4);
const TOWER: Option<i64> = None;

fn add_kill(world: &World, id: i64, killer: Option<i64>, at: i64) {
    world.exec(
        "INSERT INTO kill_events(match_id, game_time_s, victim_slot, killer_slot) VALUES (?, ?, 1, ?)",
        params![id, at, killer],
    );
}

/// Six games of mine with 2, 0, 1, 1, 1 and 1 lane deaths. The game with none has only
/// deaths that don't qualify. The population dies in lane once in five games.
fn lane_deaths_world() -> World {
    let world = World::empty();
    let tx = world.db.conn.unchecked_transaction().unwrap();
    add_hero(&world, WRAITH, "Wraith");
    own_account(&world, ME);
    let games: [&[(Option<i64>, i64)]; 6] = [
        &[(PAIR_OPP, 200), (PAIR_OPP, 590)],
        &[(PAIR_OPP, 700), (OTHER_LANE_OPP, 200), (TEAMMATE, 200), (TOWER, 100)],
        &[(PAIR_OPP, 540)],
        &[(PAIR_OPP, 300)],
        &[(PAIR_OPP, 450)],
        &[(PAIR_OPP, 120)],
    ];
    for (id, kills) in (7001..).zip(games) {
        add_match(&world, id);
        for (slot, account, team, lane) in [(1, ME, 0, 1), (2, 20, 1, 2), (3, 30, 1, 3), (4, 40, 0, 2)] {
            add_player(&world, id, slot, account, WRAITH, team, Some(lane));
        }
        add_snapshot(&world, id, 1, 4000, 30);
        for (killer, at) in kills {
            add_kill(&world, id, *killer, *at);
        }
    }
    for i in 0..105 {
        let id = 8000 + i;
        add_match(&world, id);
        add_player(&world, id, 1, 100 + i, WRAITH, 0, Some(1));
        add_player(&world, id, 2, 300 + i, WRAITH, 1, Some(2));
        add_snapshot(&world, id, 1, 4000, 30);
        if i % 5 == 0 {
            add_kill(&world, id, PAIR_OPP, 300);
        }
    }
    tx.commit().unwrap();
    world
}

#[test]
fn only_qualifying_deaths_count_and_none_is_a_real_zero() {
    let world = lane_deaths_world();
    let column = LANING_METRICS.iter().position(|metric| metric.key == "lane_deaths").unwrap();
    let scope = Scope { account_id: Some(ME), ..Scope::default() };
    let rows = personal_laning(&world.db, &scope).unwrap();
    let mut deaths: Vec<_> = rows.iter().map(|row| row.values[column].unwrap()).collect();
    deaths.sort_by(f64::total_cmp);
    assert_eq!(deaths, [0.0, 1.0, 1.0, 1.0, 1.0, 2.0]);
}

#[test]
fn lane_deaths_are_compared_with_the_population_and_more_is_a_weakness() {
    let rows = rows(&lane_deaths_world());
    let deaths = fields(&rows, Some(WRAITH), "lane_deaths");
    assert_eq!((deaths.games, deaths.mean), (6, Some(1.0)));
    assert_eq!((deaths.baseline_mean, deaths.baseline_games), (Some(0.2), 105));
    assert_eq!(deaths.delta, Some(0.8));
    assert!(matches!(deaths.verdict, Verdict::ClearWeakness | Verdict::LeaningWeakness), "{:?}", deaths.verdict);
    let entry = rows[1].metrics.iter().find(|metric| metric.key == "lane_deaths").unwrap();
    assert!(!entry.higher_is_better);
}

#[test]
fn overall_lane_deaths_pool_the_played_heroes() {
    // I only played Wraith, so the overall mean is that hero's.
    let deaths = fields(&rows(&lane_deaths_world()), None, "lane_deaths");
    assert_eq!(deaths.mean, Some(1.0));
}
