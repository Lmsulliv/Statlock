//! Trends: the win-rate and metric series, the honesty floor on thin buckets, and the
//! baselines. The bucketing itself is tested in the stats crate.

use api::scope::Scope;
use api::service::trends::{TrendMetric, TrendMode, Trends, trends};
use rusqlite::params;
use stats::num::round_to;
use stats::trends::TRENDS_WINDOW_DEFAULT;
use stats::{VERDICT_FLOOR, Verdict, VerdictReason};

use crate::habits::{add_hero, own_account};
use crate::world::{World, json, one_of_many};

const ME: i64 = 1;
const POP: i64 = 2;
const WRAITH: i64 = 7;

/// Six matches in the week of June 15 (4 won), then three in the next one (1 won), which
/// is below the verdict floor. Matches last 10 minutes; I farm 3000 and the field 2000.
fn seeded() -> World {
    let world = World::empty();
    add_hero(&world, WRAITH, "Wraith");
    own_account(&world, ME);
    let weeks: [(i64, &str, &[bool]); 2] =
        [(1000, "2026-06-15", &[true, true, true, true, false, false]), (2000, "2026-06-22", &[true, false, false])];
    for (first_id, day, results) in weeks {
        for (i, won) in results.iter().enumerate() {
            let id = first_id + i as i64;
            let when = format!("{day}T{}:00:00+00:00", 12 + i);
            world.exec(
                "INSERT INTO matches(match_id, start_time, duration_s, game_mode, winning_team,
                                     average_badge_team0, average_badge_team1, raw_json, ingested_at)
                 VALUES (?, ?, 600, '1', 0, 50, 50, '{}', ?)",
                params![id, when, when],
            );
            for (slot, account, won, net_worth, deaths) in [(1, ME, *won, 3000, 2), (2, POP, !won, 2000, 6)] {
                world.exec(
                    "INSERT INTO match_players(match_id, player_slot, account_id, hero_id, team, won, net_worth,
                                               deaths)
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                    params![id, slot, one_of_many(account, id), WRAITH, slot - 1, won, net_worth, deaths],
                );
            }
        }
    }
    world
}

fn weekly(world: &World) -> Trends {
    trends(&world.ctx(), &Scope::default(), "calendar", "week", TRENDS_WINDOW_DEFAULT, None).unwrap()
}

fn rolling(world: &World, window: i64) -> Trends {
    trends(&world.ctx(), &Scope::default(), "rolling", "week", window, None).unwrap()
}

fn metric<'a>(result: &'a Trends, key: &str) -> &'a TrendMetric {
    result.metrics.iter().find(|metric| metric.key == key).unwrap()
}

#[test]
fn metrics_lead_with_win_rate_then_the_performance_metrics() {
    let result = weekly(&seeded());
    assert_eq!((result.mode, result.granularity), (TrendMode::Calendar, "week"));
    let keys: Vec<_> = result.metrics.iter().map(|metric| metric.key).collect();
    let expected = [
        "win_rate",
        "net_worth_per_min",
        "kills",
        "deaths",
        "assists",
        "last_hits",
        "denies",
        "player_damage",
        "obj_damage",
        "healing",
        "player_damage_taken",
    ];
    assert_eq!(keys, expected);
}

#[test]
fn calendar_buckets_flag_thin_weeks() {
    let result = weekly(&seeded());
    let [week_a, week_b] = &metric(&result, "win_rate").points[..] else { panic!("two weeks") };
    assert_eq!((week_a.label.as_str(), week_b.label.as_str()), ("Jun 15-21", "Jun 22-28"));
    assert_eq!((week_a.n, week_a.enough_data), (6, true));
    assert_eq!(week_a.value, Some(round_to(4.0 / 6.0, 4)));
    assert!(week_a.ci_low.is_some() && week_a.ci_high.is_some());
    assert_eq!((week_b.n, week_b.enough_data), (3, false));
    assert_eq!(VERDICT_FLOOR, 5);
}

#[test]
fn the_win_rate_baseline_is_the_accounts_overall_rate() {
    let result = weekly(&seeded());
    let win_rate = metric(&result, "win_rate");
    assert_eq!((win_rate.baseline, win_rate.baseline_games), (Some(round_to(5.0 / 9.0, 4)), 9));
}

#[test]
fn a_metrics_baseline_is_the_population_without_me() {
    let result = weekly(&seeded());
    let nw = metric(&result, "net_worth_per_min");
    assert_eq!((nw.baseline, nw.baseline_games), (Some(200.0), 9));
    let week_a = &nw.points[0];
    assert_eq!((week_a.n, week_a.value, week_a.enough_data), (6, Some(300.0), true));
    // Nobody has a kill count here, so there is nothing to draw or compare with.
    let kills = metric(&result, "kills");
    assert_eq!((kills.baseline, kills.baseline_games), (None, 0));
    assert_eq!((kills.points[0].n, kills.points[0].value, kills.points[0].ci_low), (0, None, None));
}

#[test]
fn deaths_say_that_lower_is_better() {
    assert!(!metric(&weekly(&seeded()), "deaths").higher_is_better);
}

#[test]
fn rolling_windows_apply_the_floor() {
    // 9 matches make 9 points; the first four windows are below the floor.
    let result = rolling(&seeded(), 5);
    let enough: Vec<_> = metric(&result, "win_rate").points.iter().map(|point| point.enough_data).collect();
    assert_eq!(enough, [false, false, false, false, true, true, true, true, true]);
}

/// `seeded` with some spread in my numbers.
fn varied() -> World {
    let world = seeded();
    world.exec(
        "UPDATE match_players SET net_worth = net_worth + 10 * (match_id % 5), deaths = match_id % 2
         WHERE account_id = ?",
        [ME],
    );
    world
}

fn add_field_games(world: &World, games: i64) {
    for id in 3000..3000 + games {
        let when = "2026-06-16T12:00:00+00:00";
        world.exec(
            "INSERT INTO matches(match_id, start_time, duration_s, game_mode, winning_team, raw_json, ingested_at)
             VALUES (?, ?, 600, '1', 0, '{}', ?)",
            params![id, when, when],
        );
        world.exec(
            "INSERT INTO match_players(match_id, player_slot, account_id, hero_id, team, won, net_worth, deaths)
             VALUES (?, 1, ?, ?, 0, 1, 2000, 6)",
            [id, one_of_many(POP, id), WRAITH],
        );
    }
}

#[test]
fn the_latest_point_is_judged_against_the_population() {
    let world = varied();
    add_field_games(&world, 21); // with the nine shared matches, exactly the floor
    let result = rolling(&world, 5);
    for key in ["net_worth_per_min", "deaths"] {
        let metric = metric(&result, key);
        // Fewer deaths than the field is a strength.
        assert_eq!((metric.verdict, metric.verdict_reason), (Verdict::ClearStrength, None), "{key}");
    }
}

#[test]
fn a_thin_baseline_withholds_the_verdict() {
    let world = varied();
    add_field_games(&world, 20);
    let nw = metric(&rolling(&world, 5), "net_worth_per_min").clone();
    assert_eq!(nw.baseline_games, 29);
    assert_eq!((nw.verdict, nw.verdict_reason), (Verdict::NotEnoughData, Some(VerdictReason::ThinBaseline)));
}

/// Its size doesn't matter: nine games are my whole record, not a sample of one.
#[test]
fn the_win_rate_is_judged_against_my_own_record() {
    let result = rolling(&seeded(), 5); // the last five: L L W L L
    let win_rate = metric(&result, "win_rate");
    assert_eq!((win_rate.verdict, win_rate.verdict_reason), (stats::verdict(1, 5, 5.0 / 9.0, None), None));
    assert_eq!(win_rate.verdict, Verdict::LeaningWeakness);
}

#[test]
fn a_thin_latest_point_has_no_verdict() {
    let world = varied();
    add_field_games(&world, 30);
    let result = weekly(&world); // three games in the last week
    assert!(result.metrics.iter().all(|metric| metric.verdict == Verdict::NotEnoughData));
}

/// An unknown setting is not an error: the response is a 200 that says what was used.
#[test]
fn unknown_settings_fall_back_to_the_defaults() {
    let world = seeded();
    let odd = trends(&world.ctx(), &Scope::default(), "sideways", "day", 0, None).unwrap();
    assert_eq!((odd.mode, odd.granularity, odd.window_games), (TrendMode::Rolling, "week", TRENDS_WINDOW_DEFAULT));
    assert_eq!(odd, rolling(&world, TRENDS_WINDOW_DEFAULT));
}

#[test]
fn another_hero_has_no_series() {
    let world = seeded();
    let result = trends(&world.ctx(), &Scope::default(), "rolling", "week", 5, Some(WRAITH + 1)).unwrap();
    assert_eq!(result.metrics, []);
}

#[test]
fn an_empty_database_returns_no_metrics() {
    let body = json(rolling(&World::empty(), 20));
    let expected = serde_json::json!({
        "mode": "rolling", "granularity": "week", "window_games": 20, "provisional": false, "metrics": []
    });
    assert_eq!(body, expected);
}
