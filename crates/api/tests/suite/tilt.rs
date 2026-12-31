//! Tilt: win rates by position in a session and by loss streak. The grouping itself is
//! tested in the stats crate.

use api::scope::{DateWindow, Scope};
use api::service::tilt::{Tilt, tilt};
use chrono::{DateTime, TimeDelta, TimeZone, Utc};
use rusqlite::params;
use serde_json::json as j;
use stats::Verdict;
use tracker::time::to_iso;

use crate::habits::{add_hero, own_account};
use crate::world::{World, json};

const ME: i64 = 1;
const HERO: i64 = 7;

// Two sittings with six minutes between games. The second starts six hours after the
// first, well past the gap that ends a session.
const SESSION_A: &str = "WLLWWL";
const SESSION_B: &str = "LLLLL";

fn seeded() -> World {
    let world = World::empty();
    add_hero(&world, HERO, "Wraith");
    own_account(&world, ME);
    let noon = Utc.with_ymd_and_hms(2026, 6, 15, 12, 0, 0).unwrap();
    add_session(&world, 1000, noon, SESSION_A);
    add_session(&world, 2000, noon + TimeDelta::hours(6), SESSION_B);
    world
}

fn add_session(world: &World, first_id: i64, start: DateTime<Utc>, results: &str) {
    add_session_in(world, "1", first_id, start, results);
}

fn add_session_in(world: &World, game_mode: &str, first_id: i64, start: DateTime<Utc>, results: &str) {
    for (i, result) in (0..).zip(results.chars()) {
        let (id, at, won) = (first_id + i, to_iso(start + TimeDelta::minutes(6 * i)), result == 'W');
        world.exec(
            "INSERT INTO matches(match_id, start_time, duration_s, game_mode, winning_team, raw_json, ingested_at)
             VALUES (?, ?, 1800, ?, ?, '{}', ?)",
            params![id, at, game_mode, !won, at],
        );
        world.exec(
            "INSERT INTO match_players(match_id, player_slot, account_id, hero_id, team, won)
             VALUES (?, 1, ?, ?, 0, ?)",
            params![id, ME, HERO, won],
        );
    }
}

fn tilt_of(world: &World) -> Tilt {
    tilt(&world.ctx(), &Scope::default()).unwrap()
}

#[test]
fn overall_record_and_session_count() {
    let body = json(tilt_of(&seeded()));
    assert_eq!(body["sessions"], 2);
    assert_eq!(body["session_gap_hours"], j!(3.0));
    assert_eq!(body["overall"], j!({"games": 11, "wins": 3, "winrate": 0.2727}));
    assert_eq!(body["provisional"], false);
}

#[test]
fn session_index_buckets() {
    let rows = tilt_of(&seeded()).by_session_index;
    // Positions 1 to 5 have one game from each session, 6 only one from the first.
    assert_eq!(rows.iter().map(|row| row.index).collect::<Vec<_>>(), [1, 2, 3, 4, 5, 6]);
    assert_eq!((rows[0].bucket.games, rows[0].bucket.wins), (2, 1));
    let last = &rows[5].bucket;
    assert_eq!((last.games, last.label.as_str(), last.capped), (1, "6+", true));
    assert!(rows.iter().all(|row| row.bucket.stats.verdict == Verdict::NotEnoughData));
}

#[test]
fn loss_streak_buckets() {
    let rows = tilt_of(&seeded()).by_loss_streak;
    let shown: Vec<_> =
        rows.iter().map(|row| (row.streak, row.bucket.games, row.bucket.wins, row.bucket.label.as_str())).collect();
    assert_eq!(shown, [(0, 5, 2, "0 losses"), (1, 2, 0, "1 loss"), (2, 2, 1, "2 losses"), (3, 2, 0, "3+ losses")]);
    assert!(rows[3].bucket.capped);
    assert_eq!(rows[3].bucket.stats.verdict, Verdict::NotEnoughData);
}

#[test]
fn buckets_are_compared_with_the_accounts_own_rate() {
    let body = json(tilt_of(&seeded()));
    let row = &body["by_session_index"][0];
    for key in ["winrate", "ci_low", "ci_high", "global_rate", "adjusted_rate", "delta", "raw_delta", "verdict"] {
        assert!(row.get(key).is_some(), "{key}");
    }
    assert_eq!((&row["global_rate"], &row["index"], &row["capped"]), (&j!(0.2727), &j!(1), &j!(false)));
}

/// Three Street Brawl losses, then two Normal games six minutes later: one sitting,
/// whichever mode is on screen.
#[test]
fn games_outside_the_scope_still_make_the_sitting() {
    let world = World::empty();
    add_hero(&world, HERO, "Wraith");
    own_account(&world, ME);
    let noon = Utc.with_ymd_and_hms(2026, 6, 15, 12, 0, 0).unwrap();
    add_session_in(&world, "4", 1000, noon, "LLL");
    add_session(&world, 2000, noon + TimeDelta::minutes(18), "WL");
    add_session_in(&world, "4", 3000, noon + TimeDelta::days(1), "W"); // a sitting with no Normal game

    let result = tilt_of(&world);
    let positions: Vec<_> = result.by_session_index.iter().map(|row| (row.index, row.bucket.games)).collect();
    let streaks: Vec<_> = result.by_loss_streak.iter().map(|row| (row.streak, row.bucket.games)).collect();
    assert_eq!(positions, [(4, 1), (5, 1)]);
    assert_eq!(streaks, [(0, 1), (3, 1)]);
    assert_eq!((result.sessions, result.overall.games, result.overall.wins), (1, 2, 1));
}

/// A date window that opens in the middle of a sitting doesn't restart it.
#[test]
fn a_window_does_not_restart_a_sitting() {
    let mut world = World::empty();
    add_hero(&world, HERO, "Wraith");
    own_account(&world, ME);
    let late = Utc.with_ymd_and_hms(2026, 6, 14, 23, 50, 0).unwrap();
    add_session(&world, 1000, late, "LLLL"); // 23:50, 23:56, 00:02, 00:08
    world.now = Utc.with_ymd_and_hms(2026, 7, 15, 12, 0, 0).unwrap(); // so 30 days start on June 15
    let scope = Scope { date_window: Some(DateWindow::Last30Days), ..Scope::default() };
    let result = tilt(&world.ctx(), &scope).unwrap();
    assert_eq!(result.by_session_index.iter().map(|row| row.index).collect::<Vec<_>>(), [3, 4]);
}

#[test]
fn no_account_gives_the_empty_shape() {
    let expected = j!({
        "by_session_index": [],
        "by_loss_streak": [],
        "overall": {"games": 0, "wins": 0, "winrate": null},
        "sessions": 0,
        "session_gap_hours": 3.0,
        "provisional": false,
    });
    assert_eq!(json(tilt_of(&World::empty())), expected);
}
