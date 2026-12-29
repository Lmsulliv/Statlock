//! A baseline that is itself a small sample earns no verdict (presentation-spec
//! acceptance scenarios 28, 29 and 31). Each world pairs one large personal sample with
//! two baselines, one game below the floor and exactly at it.

use api::scope::Scope;
use api::service::heroes::hero_records;
use api::service::matchups::{MatchupRow, matchups};
use api::service::metrics::{MetricFields, MetricsRow, performance};
use api::service::tilt::tilt;
use rusqlite::params;
use stats::{BASELINE_FLOOR, Verdict, VerdictReason};

use crate::habits::{WHEN, add_hero, own_account};
use crate::world::World;

const ME: i64 = 1;

fn new_world(heroes: &[(i64, &str)]) -> World {
    let world = World::empty();
    own_account(&world, ME);
    for (id, name) in heroes {
        add_hero(&world, *id, name);
    }
    world
}

fn add_match(world: &World, id: i64) {
    world.exec(
        "INSERT INTO matches(match_id, start_time, duration_s, game_mode, winning_team,
                             average_badge_team0, average_badge_team1, raw_json, ingested_at)
         VALUES (?, ?, 600, '1', 0, 50, 50, '{}', ?)",
        params![id, WHEN, WHEN],
    );
}

fn add_player(world: &World, id: i64, account: i64, hero: i64, team: i64, won: bool, net_worth: Option<i64>) {
    world.exec(
        "INSERT INTO match_players(match_id, player_slot, account_id, hero_id, team, net_worth, won)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
        params![id, team + 1, account, hero, team, net_worth, won],
    );
}

// ── Scenario 28: matchups, with a stored win-rate baseline ───────────────────

const MY_HERO: i64 = 7;
const ENEMY_THIN: i64 = 20;
const ENEMY_HEALTHY: i64 = 21;
// A clear strength against a baseline of about one half.
const PERSONAL_GAMES: i64 = 200;
const PERSONAL_WINS: i64 = 150;

fn matchup_against(enemy: i64) -> MatchupRow {
    let world = new_world(&[(MY_HERO, "Wraith"), (ENEMY_THIN, "Haze"), (ENEMY_HEALTHY, "Lash")]);
    let tx = world.db.conn.unchecked_transaction().unwrap();
    for (first_id, enemy) in [(1, ENEMY_THIN), (1001, ENEMY_HEALTHY)] {
        for i in 0..PERSONAL_GAMES {
            let (id, won) = (first_id + i, i < PERSONAL_WINS);
            add_match(&world, id);
            add_player(&world, id, ME, MY_HERO, 0, won, None);
            add_player(&world, id, 99, enemy, 1, !won, None);
        }
    }
    world.exec("INSERT INTO baseline_snapshots(snapshot_id, fetched_at, notes) VALUES (1, ?, 'test')", [WHEN]);
    for (enemy, matches) in [(ENEMY_THIN, BASELINE_FLOOR - 1), (ENEMY_HEALTHY, BASELINE_FLOOR)] {
        world.exec(
            "INSERT INTO baseline_hero_matchups(snapshot_id, hero_id, enemy_hero_id, era_id, badge_min, badge_max,
                                                wins, matches, fetched_at)
             VALUES (1, ?, ?, 0, 0, 116, ?, ?, ?)",
            params![MY_HERO, enemy, matches / 2, matches, WHEN],
        );
    }
    tx.commit().unwrap();
    let rows = matchups(&world.ctx(), &Scope { min_games: 1, ..Scope::default() }, None).unwrap();
    rows.into_iter().find(|row| row.enemy_hero_id == enemy).unwrap()
}

#[test]
fn a_large_sample_against_a_healthy_matchup_baseline_keeps_its_verdict() {
    let row = matchup_against(ENEMY_HEALTHY);
    assert_eq!((row.games, row.stats.global_matches), (PERSONAL_GAMES, BASELINE_FLOOR));
    assert_eq!((row.stats.verdict, row.stats.verdict_reason), (Verdict::ClearStrength, None));
}

#[test]
fn a_large_sample_against_a_thin_matchup_baseline_earns_no_verdict() {
    let row = matchup_against(ENEMY_THIN);
    assert_eq!((row.games, row.wins), (PERSONAL_GAMES, PERSONAL_WINS));
    assert_eq!(row.stats.verdict, Verdict::NotEnoughData);
    assert_eq!(row.stats.verdict_reason, Some(VerdictReason::ThinBaseline));
    // The baseline stays visible: only the verdict is withheld.
    assert_eq!(row.stats.global_matches, BASELINE_FLOOR - 1);
    assert!(row.stats.global_rate.is_some() && row.stats.delta.is_some());
}

// ── Scenario 29: Performance, with a live continuous baseline ────────────────

const HERO_THIN: i64 = 30;
const HERO_HEALTHY: i64 = 31;
const OWNER_NW: [i64; 3] = [3000, 3100, 2900];
const OWNER_GAMES: i64 = 30;
const POP_NW: [i64; 3] = [2000, 2100, 1900];

fn performance_rows() -> Vec<MetricsRow> {
    let world = new_world(&[(HERO_THIN, "Vindicta"), (HERO_HEALTHY, "Paradox")]);
    let tx = world.db.conn.unchecked_transaction().unwrap();
    for (hero, population) in [(HERO_THIN, BASELINE_FLOOR - 1), (HERO_HEALTHY, BASELINE_FLOOR)] {
        for i in 0..OWNER_GAMES {
            let id = hero * 1000 + i;
            add_match(&world, id);
            add_player(&world, id, ME, hero, 0, true, Some(OWNER_NW[i as usize % 3]));
        }
        for i in 0..population {
            let id = hero * 1000 + 500 + i;
            add_match(&world, id);
            add_player(&world, id, id, hero, 0, true, Some(POP_NW[i as usize % 3]));
        }
    }
    tx.commit().unwrap();
    performance(&world.ctx(), &Scope::default()).unwrap().rows
}

fn fields(hero: Option<i64>, key: &str) -> MetricFields {
    let rows = performance_rows();
    let row = rows.iter().find(|row| row.hero.hero_id == hero).unwrap();
    row.metrics.iter().find(|metric| metric.key == key).unwrap().fields.clone()
}

#[test]
fn a_large_sample_against_a_healthy_population_keeps_its_verdict() {
    let nw = fields(Some(HERO_HEALTHY), "net_worth_per_min");
    assert_eq!((nw.games, nw.baseline_games), (OWNER_GAMES, BASELINE_FLOOR));
    assert_eq!((nw.verdict, nw.verdict_reason), (Verdict::ClearStrength, None));
}

#[test]
fn a_large_sample_against_a_thin_population_earns_no_verdict() {
    let nw = fields(Some(HERO_THIN), "net_worth_per_min");
    assert_eq!((nw.games, nw.mean), (OWNER_GAMES, Some(300.0)));
    assert_eq!((nw.verdict, nw.verdict_reason), (Verdict::NotEnoughData, Some(VerdictReason::ThinBaseline)));
    assert_eq!(nw.baseline_games, BASELINE_FLOOR - 1);
    assert!(nw.baseline_mean.is_some() && nw.delta.is_some());
}

#[test]
fn an_empty_population_is_no_baseline_not_a_thin_one() {
    let healing = fields(None, "healing");
    assert_eq!((healing.verdict, healing.verdict_reason), (Verdict::NotEnoughData, None));
}

// ── Scenario 31: self-baselined screens are unaffected ───────────────────────

const HERO_WINS: i64 = 40;
const HERO_LOSSES: i64 = 41;
/// Per hero, so that the account's WHOLE record is still below the floor.
const SELF_GAMES: i64 = (BASELINE_FLOOR - 1) / 2;

/// All wins on one hero and all losses on the other.
fn self_world() -> World {
    let world = new_world(&[(HERO_WINS, "Seven"), (HERO_LOSSES, "Bebop")]);
    for (hero, won) in [(HERO_WINS, true), (HERO_LOSSES, false)] {
        for i in 0..SELF_GAMES {
            add_match(&world, hero * 100 + i);
            add_player(&world, hero * 100 + i, ME, hero, 0, won, None);
        }
    }
    world
}

#[test]
fn hero_records_ignore_the_floor() {
    let heroes = hero_records(&self_world().ctx(), &Scope::default()).unwrap().heroes;
    let stats = |hero: i64| &heroes.iter().find(|row| row.hero_id == hero).unwrap().stats;
    const { assert!(2 * SELF_GAMES < BASELINE_FLOOR) };
    assert_eq!(stats(HERO_WINS).global_matches, 2 * SELF_GAMES);
    assert_eq!(stats(HERO_WINS).verdict, Verdict::ClearStrength);
    assert_eq!(stats(HERO_LOSSES).verdict, Verdict::ClearWeakness);
    assert!(heroes.iter().all(|row| row.stats.verdict_reason.is_none()));
}

#[test]
fn tilt_rows_never_carry_a_thin_baseline_reason() {
    let result = tilt(&self_world().ctx(), &Scope::default()).unwrap();
    let mut reasons = result.by_session_index.iter().map(|row| row.bucket.stats.verdict_reason).collect::<Vec<_>>();
    reasons.extend(result.by_loss_streak.iter().map(|row| row.bucket.stats.verdict_reason));
    assert!(!reasons.is_empty());
    assert!(result.overall.games < BASELINE_FLOOR);
    assert!(reasons.iter().all(Option::is_none));
}
