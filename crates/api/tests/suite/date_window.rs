//! The date window (presentation-spec acceptance scenarios 32-37).
//!
//! Today is 2026-12-23, and there are three eras: OLD (from Jan 1), A (from Jun 1) and B
//! (from Dec 1). "Last 30 days" starts Nov 23, inside A, so it crosses the A/B boundary.
//! My side must stop at the date, while every population baseline covers A and B in full
//! and nothing of OLD.

use std::collections::BTreeSet;

use api::scope::{DateWindow, GAME_MODE_NORMAL, Scope};
use api::service::heroes::played_heroes;
use api::service::overview::overview;
use chrono::{TimeDelta, TimeZone, Utc};
use rusqlite::params;
use serde_json::{Value, json};
use stats::num::round_to;

use crate::http::Server;
use crate::scope_world::{
    ENEMY_HERO, FIELD, Game, ITEM, ME, MY_HERO, NOW, digest_entries, entry, next_match_id, play, scope_world, screen,
};
use crate::world::{self, World, set_eras};

const UNTRACKED: i64 = 902;
const ABILITY: i64 = 500;

const OLD: i64 = 1;
const A: i64 = 2;
const B: i64 = 3;
const A_START: &str = "2026-06-01T00:00:00Z";
const B_START: &str = "2026-12-01T00:00:00Z";

/// My matches, never 30 days apart. Two sit exactly on a window's first instant and two
/// exactly one second before it.
const BEFORE_THE_30_DAYS: [&str; 5] = [
    "2026-09-23T23:59:59+00:00", // before the 90 days too
    "2026-09-24T00:00:00+00:00",
    "2026-10-20T12:00:00+00:00",
    "2026-11-10T12:00:00+00:00",
    "2026-11-22T23:59:59+00:00",
];
const IN_THE_30_DAYS: [&str; 6] = [
    "2026-11-23T00:00:00+00:00", // three in era A
    "2026-11-25T12:00:00+00:00",
    "2026-11-28T12:00:00+00:00",
    "2026-12-02T12:00:00+00:00", // three in era B
    "2026-12-05T12:00:00+00:00",
    "2026-12-10T12:00:00+00:00",
];

/// Matches I'm not in: (date, how many, the field's kills on my hero).
const FIELD_MATCHES: [(&str, i64, i64); 3] = [
    ("2026-03-01T12:00:00+00:00", 5, 100), // OLD
    ("2026-07-01T12:00:00+00:00", 7, 10),  // A, before the window
    ("2026-12-15T12:00:00+00:00", 4, 21),  // B
];
/// The field's games on my hero in A and B, 7 + 4.
const FIELD_A_AND_B: i64 = 11;
/// Their mean kills there: (7 * 10 + 4 * 21) / 11.
const FIELD_A_AND_B_KILLS: f64 = 14.0;

/// Games in each era's stored matchup and item baselines, distinct so that a sum names its
/// eras. Era 0 is all time.
const STORED: [(i64, i64); 4] = [(0, STORED_ALL_TIME), (OLD, 10_000), (A, STORED_A), (B, STORED_B)];
const STORED_ALL_TIME: i64 = 100_000;
const STORED_A: i64 = 2_000;
const STORED_B: i64 = 400;

const GAME: Game<'static> = Game {
    start: "",
    account: ME,
    won: false,
    mode: GAME_MODE_NORMAL,
    kills: 5,
    badge: 50,
    era: None,
    lane_worth: 4000,
};

/// The three games in A and the three in B count alike, whatever their eras' sizes:
/// 1 / (1/4 / 2000 + 1/4 / 400).
const STORED_A_AND_B: i64 = 1_333;

/// A match in the era of its date, with the ability point and the damage that the skill
/// order and death pattern screens read.
fn add_match(world: &World, game: Game<'_>) {
    let day = &game.start[..10];
    let era = [(OLD, "2026-01-01"), (A, "2026-06-01"), (B, "2026-12-01")]
        .iter()
        .rfind(|(_, start)| *start <= day)
        .map(|(era, _)| *era);
    let id = play(world, Game { era, ..game });
    world.exec(
        "INSERT INTO ability_events(match_id, player_slot, account_id, hero_id, ability_id, point_number, game_time_s)
         VALUES (?, 1, ?, ?, ?, 1, 10)",
        params![id, game.account, MY_HERO, ABILITY],
    );
    world.exec(
        "INSERT INTO damage_taken_sources(match_id, victim_slot, source_slot, damage_taken) VALUES (?, 1, 2, 500)",
        [id],
    );
}

fn add_my_match(world: &World, start: &str) {
    add_match(world, Game { start, ..GAME });
}

/// A match known only from my match history, not analyzed yet.
fn add_summary(world: &World, start: &str) {
    world.exec(
        "INSERT INTO account_match_summaries(account_id, match_id, hero_id, start_time, game_mode, won, kills, deaths,
                                             assists, net_worth, duration_s, fetched_at)
         VALUES (?, ?, ?, ?, '1', 1, 5, 2, 1, 9000, 1800, ?)",
        params![ME, next_match_id(world), MY_HERO, start, start],
    );
}

/// The eras, the stored baselines and the field, but no matches of mine yet.
fn world_without_my_matches() -> World {
    let world = scope_world();
    set_eras(&world.db, &[("Old", "2026-01-01T00:00:00Z"), ("Era A", A_START), ("Era B", B_START)]).unwrap();
    for (era, matches) in STORED {
        let wins = matches * 9 / 10;
        world.exec(
            "INSERT INTO baseline_hero_matchups(snapshot_id, hero_id, enemy_hero_id, era_id, wins, matches, fetched_at)
             VALUES (1, ?, ?, ?, ?, ?, ?)",
            params![MY_HERO, ENEMY_HERO, era, wins, matches, NOW],
        );
        world.exec(
            "INSERT INTO baseline_hero_item_stats(snapshot_id, hero_id, item_id, era_id, badge_min, badge_max, wins,
                                                  matches, avg_purchase_s, fetched_at)
             VALUES (1, ?, ?, ?, 0, 116, ?, ?, 500, ?)",
            params![MY_HERO, ITEM, era, wins, matches, NOW],
        );
        world::add_hero_totals(&world, MY_HERO, era, (0, 116), 2 * wins, 2 * matches);
    }
    for (start, copies, kills) in FIELD_MATCHES {
        for _ in 0..copies {
            add_match(&world, Game { start, account: FIELD, kills, ..GAME });
        }
    }
    world
}

/// With my eleven matches: wins before the 30-day window, losses inside it.
fn world() -> World {
    let world = world_without_my_matches();
    for (starts, won) in [(&BEFORE_THE_30_DAYS[..], true), (&IN_THE_30_DAYS[..], false)] {
        for start in starts {
            add_match(&world, Game { start, won, ..GAME });
        }
    }
    world
}

// ── Scopes and screens ───────────────────────────────────────────────────────

fn all_time() -> Scope {
    Scope::default()
}

fn window(date_window: DateWindow) -> Scope {
    Scope { date_window: Some(date_window), ..Scope::default() }
}

fn last_30_days() -> Scope {
    window(DateWindow::Last30Days)
}

fn since_return() -> Scope {
    window(DateWindow::SinceReturn)
}

fn in_eras(era_ids: &[i64], scope: Scope) -> Scope {
    Scope { era_ids: Some(era_ids.to_vec()), ..scope }
}

fn scope_window(world: &World, scope: &Scope) -> Value {
    screen(world, "scope-window", scope)
}

type CountGames = fn(&Value) -> i64;

/// Every analytical screen, and how to read "my matches counted" from it.
const SCREENS: [(&str, CountGames); 11] = [
    ("matchups", |body| int(&body[0]["games"])),
    ("items", |body| int(&body[0]["games"])),
    ("hero-skill-order", |body| int(&body["games"])),
    ("hero-records", |body| int(&body["heroes"][0]["games"])),
    ("performance", |body| int(&body["rows"][0]["games"])),
    ("laning", |body| int(&body[0]["games"])),
    ("trends-by-month", |body| {
        body["metrics"][0]["points"].as_array().unwrap().iter().map(|point| int(&point["n"])).sum()
    }),
    ("death-patterns", |body| int(&body["games"])),
    ("tilt", |body| int(&body["overall"]["games"])),
    ("recurring-players", |body| int(&body["opponents"][0]["games"])),
    ("improvement", improvement_games),
];

fn int(value: &Value) -> i64 {
    value.as_i64().unwrap_or_else(|| panic!("not a count: {value}"))
}

/// The matchup is seen in every one of my matches. So is the item, which is why it can't be
/// judged: there are no games without it.
fn improvement_games(body: &Value) -> i64 {
    let entries = digest_entries(body);
    let kinds: BTreeSet<&str> = entries.iter().map(|entry| entry["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, BTreeSet::from(["matchup"]));
    let games: BTreeSet<i64> = entries.iter().map(|entry| int(&entry["games"])).collect();
    assert_eq!(games.len(), 1);
    *games.first().unwrap()
}

fn tilt_games(world: &World, scope: &Scope) -> i64 {
    int(&screen(world, "tilt", scope)["overall"]["games"])
}

// ── Scenario 32: the fixed presets ───────────────────────────────────────────

#[test]
fn fixed_presets_count_only_matches_from_the_first_instant() {
    let world = world();
    for (name, games) in SCREENS {
        let counted = |scope: Scope| games(&screen(&world, name, &scope));
        assert_eq!(counted(all_time()), 11, "{name}");
        assert_eq!(counted(window(DateWindow::Last90Days)), 10, "{name}");
        assert_eq!(counted(last_30_days()), 6, "{name}");
    }
}

#[test]
fn death_pattern_tallies_and_the_recurring_baseline_are_windowed() {
    let world = world();
    let deaths = screen(&world, "death-patterns", &last_30_days());
    assert_eq!(deaths["total_deaths"], 6);
    assert_eq!(deaths["by_enemy_hero"][0]["games_faced"], 6);
    assert_eq!(deaths["by_damage_source"][0]["games_faced"], 6);
    let recurring = screen(&world, "recurring-players", &last_30_days());
    assert_eq!(recurring["overall"], json!({ "games": 6, "wins": 0, "winrate": 0.0 }));
    assert_eq!(screen(&world, "matchups", &last_30_days())[0]["kills_by_them_on_you"], 6);
}

#[test]
fn the_fixed_presets_resolve_to_dates() {
    let world = world();
    let last_30 = scope_window(&world, &last_30_days());
    assert_eq!(
        json!([last_30["date_from"], last_30["date_to"], last_30["reason"]]),
        json!(["2026-11-23", "2026-12-23", null])
    );
    assert_eq!(scope_window(&world, &window(DateWindow::Last90Days))["date_from"], "2026-09-24");
}

#[test]
fn a_window_alone_keeps_unanalyzed_summaries() {
    let world = world();
    add_summary(&world, "2026-12-20T12:00:00+00:00");
    add_summary(&world, "2026-11-01T12:00:00+00:00");
    let body = screen(&world, "performance", &last_30_days());
    assert_eq!(json!([body["provisional"], body["rows"][0]["games"]]), json!([true, 7]));
    // An era selection still drops them: a summary has no era.
    let body = screen(&world, "performance", &in_eras(&[A, B], last_30_days()));
    assert_eq!(json!([body["provisional"], body["rows"][0]["games"]]), json!([false, 6]));
}

// ── Scenario 33: since I came back ───────────────────────────────────────────

#[test]
fn since_return_starts_after_the_most_recent_break() {
    let world = world_without_my_matches();
    for start in [
        "2026-01-05T12:00:00+00:00",
        "2026-04-05T12:00:00+00:00", // back from a first break
        "2026-10-14T21:30:00+00:00", // back from the latest one
        "2026-10-14T22:10:00+00:00",
        "2026-11-05T12:00:00+00:00",
    ] {
        add_my_match(&world, start);
    }
    let window = scope_window(&world, &since_return());
    assert_eq!(json!([window["date_from"], window["reason"], window["gap_days"]]), json!(["2026-10-14", null, 30]));
    assert_eq!(tilt_games(&world, &since_return()), 3);
}

#[test]
fn the_since_return_date_ignores_the_other_filters() {
    let world = world();
    add_my_match(&world, "2026-06-02T12:00:00+00:00");
    assert_eq!(scope_window(&world, &since_return())["date_from"], "2026-09-23");
    let narrowed = Scope { badge_min: 100, game_mode: "4".into(), ..in_eras(&[B], since_return()) };
    assert_eq!(scope_window(&world, &narrowed)["date_from"], "2026-09-23");
}

#[test]
fn any_known_match_counts_as_activity() {
    for fill in ["street brawl", "a summary"] {
        let world = world_without_my_matches();
        add_my_match(&world, "2026-10-01T12:00:00+00:00");
        add_my_match(&world, "2026-11-20T12:00:00+00:00");
        assert_eq!(scope_window(&world, &since_return())["date_from"], "2026-11-20");
        let start = "2026-10-25T12:00:00+00:00";
        match fill {
            "a summary" => add_summary(&world, start),
            _ => add_match(&world, Game { start, mode: "4", ..GAME }),
        }
        assert_eq!(scope_window(&world, &since_return())["reason"], "no_break", "{fill}");
    }
}

// ── Scenario 34: no break, and no history to find one in ─────────────────────

#[test]
fn no_break_equals_no_window() {
    let world = world();
    for (name, _) in SCREENS {
        assert_eq!(screen(&world, name, &since_return()), screen(&world, name, &all_time()), "{name}");
    }
}

#[test]
fn no_break_is_reported() {
    let window = scope_window(&world(), &since_return());
    assert_eq!(
        json!([window["reason"], window["date_from"], window["baseline_all_time"], window["baseline_eras"]]),
        json!(["no_break", null, true, []])
    );
}

#[test]
fn an_untracked_account_is_not_given_a_return_date() {
    let world = world_without_my_matches();
    // Two shared games months apart: a hole in OUR data, not a break of theirs.
    for start in ["2026-06-02T12:00:00+00:00", "2026-12-02T12:00:00+00:00"] {
        add_match(&world, Game { start, account: UNTRACKED, ..GAME });
    }
    let scope = Scope { account_id: Some(UNTRACKED), ..since_return() };
    let window = scope_window(&world, &scope);
    assert_eq!(json!([window["reason"], window["date_from"]]), json!(["untracked", null]));
    assert_eq!(tilt_games(&world, &scope), 2);
}

#[test]
fn an_empty_database_resolves_without_an_error() {
    let world = World::empty();
    assert_eq!(scope_window(&world, &since_return())["date_from"], Value::Null);
    assert_eq!(screen(&world, "performance", &last_30_days())["rows"], json!([]));
}

// ── Scenario 35: a window that crosses an era boundary ───────────────────────

/// What the screens with a live baseline report about it.
#[derive(Debug, PartialEq)]
struct LiveBaselines {
    performance_games: i64,
    laning_games: i64,
    kills: f64,
    trend_kills: f64,
}

fn live_baselines(world: &World, scope: &Scope) -> LiveBaselines {
    let performance = screen(world, "performance", scope);
    let kills = entry(&performance["rows"][0]["metrics"], "key", "kills");
    let trends = screen(world, "trends", scope);
    let mean = |value: &Value| round_to(value.as_f64().unwrap(), 6);
    LiveBaselines {
        performance_games: int(&kills["baseline_games"]),
        laning_games: int(&screen(world, "laning", scope)[0]["metrics"][0]["baseline_games"]),
        kills: mean(&kills["baseline_mean"]),
        trend_kills: mean(&entry(&trends["metrics"], "key", "kills")["baseline"]),
    }
}

fn stored_matchup_games(world: &World, scope: &Scope) -> i64 {
    int(&screen(world, "matchups", scope)[0]["global_matches"])
}

fn stored_item_games(world: &World, scope: &Scope) -> i64 {
    int(&screen(world, "items", scope)[0]["global_matches"])
}

fn baseline_era_ids(window: &Value) -> Vec<i64> {
    window["baseline_eras"].as_array().unwrap().iter().map(|era| int(&era["era_id"])).collect()
}

#[test]
fn baselines_cover_every_overlapped_era_in_full() {
    let (world, scope) = (world(), last_30_days());
    assert_eq!(stored_matchup_games(&world, &scope), STORED_A_AND_B);
    assert_eq!(stored_item_games(&world, &scope), STORED_A_AND_B);
    assert_eq!(
        live_baselines(&world, &scope),
        LiveBaselines {
            performance_games: FIELD_A_AND_B,
            laning_games: FIELD_A_AND_B,
            kills: FIELD_A_AND_B_KILLS,
            trend_kills: FIELD_A_AND_B_KILLS,
        }
    );
    let deaths = screen(&world, "death-patterns", &scope);
    assert_eq!(deaths["timeline"][0]["baseline_games"], FIELD_A_AND_B);
}

#[test]
fn no_window_keeps_the_all_time_baselines() {
    let world = world();
    assert_eq!(stored_matchup_games(&world, &all_time()), STORED_ALL_TIME);
    assert_eq!(live_baselines(&world, &all_time()).performance_games, FIELD_A_AND_B + 5);
}

#[test]
fn the_scope_names_the_overlapped_eras_and_their_dates() {
    let window = scope_window(&world(), &last_30_days());
    assert_eq!(window["baseline_all_time"], false);
    assert_eq!(
        window["baseline_eras"],
        json!([
            { "era_id": A, "label": "Era A", "started_at": A_START, "ended_at": B_START },
            { "era_id": B, "label": "Era B", "started_at": B_START, "ended_at": null },
        ])
    );
}

#[test]
fn a_window_starting_on_a_boundary_leaves_the_earlier_era_out() {
    let mut world = world();
    // 30 days before Dec 31 is Dec 1, B's first instant.
    world.now += TimeDelta::days(8);
    let window = scope_window(&world, &last_30_days());
    assert_eq!(window["date_from"], "2026-12-01");
    assert_eq!(baseline_era_ids(&window), [B]);
}

#[test]
fn a_window_starting_before_the_first_era_uses_the_all_time_baseline() {
    let mut world = world();
    world.now = Utc.with_ymd_and_hms(2026, 1, 20, 0, 0, 0).unwrap();
    let window = scope_window(&world, &last_30_days());
    assert_eq!(json!([window["date_from"], window["baseline_all_time"]]), json!(["2025-12-21", true]));
}

#[test]
fn cached_baselines_do_not_leak_between_windows() {
    let world = world();
    let games = |scope: &Scope| {
        let live = live_baselines(&world, scope);
        [
            stored_matchup_games(&world, scope),
            stored_item_games(&world, scope),
            live.performance_games,
            live.laning_games,
        ]
    };
    let (plain, windowed) = (games(&all_time()), games(&last_30_days()));
    assert!(plain.iter().zip(windowed).all(|(a, w)| *a != w), "{plain:?} {windowed:?}");
    assert_eq!(games(&all_time()), plain); // and back again, from cache
    // Two windows over the same eras share the entry rather than recomputing.
    let misses = world.caches.snapshot.stats().misses;
    screen(&world, "matchups", &window(DateWindow::Last90Days));
    assert_eq!(world.caches.snapshot.stats().misses, misses);
}

// ── Scenario 36: a window combined with an era selection ─────────────────────

#[test]
fn window_and_era_both_filter_my_matches() {
    let (world, scope) = (world(), in_eras(&[A], last_30_days()));
    for (name, games) in SCREENS {
        let body = screen(&world, name, &scope);
        if name == "improvement" {
            // Three matches are under the verdict floor, so the digest has nothing to list.
            assert_eq!(body["confirmed_weaknesses"], json!([]));
        } else {
            assert_eq!(games(&body), 3, "{name}");
        }
    }
}

#[test]
fn baselines_use_only_selected_eras_the_window_overlaps() {
    let (world, scope) = (world(), in_eras(&[OLD, A], last_30_days()));
    assert_eq!(stored_matchup_games(&world, &scope), STORED_A);
    assert_eq!(live_baselines(&world, &scope).performance_games, 7);
    assert_eq!(baseline_era_ids(&scope_window(&world, &scope)), [A]);
}

/// Exactly the answer an account with no matches at all gets.
#[test]
fn eras_and_dates_that_do_not_overlap_give_the_empty_state() {
    let world = world();
    add_my_match(&world, "2026-02-01T12:00:00+00:00"); // a real match in OLD
    let nobody = Scope { account_id: Some(424_242), ..all_time() };
    for (name, _) in SCREENS {
        let mut body = screen(&world, name, &in_eras(&[OLD], last_30_days()));
        let mut empty = screen(&world, name, &nobody);
        if name == "hero-skill-order" {
            // This part describes other players at the scope, and the two scopes differ.
            assert_eq!(body["population"].take()["reason"], "no_eras");
            empty["population"].take();
        }
        assert_eq!(body, empty, "{name}");
    }
}

#[test]
fn no_overlap_is_visible_in_the_resolved_window() {
    let window = scope_window(&world(), &in_eras(&[OLD], last_30_days()));
    assert_eq!(json!([window["baseline_all_time"], window["baseline_eras"]]), json!([false, []]));
}

// ── Scenario 37: no window, and an unknown one ───────────────────────────────

#[test]
fn no_window_resolves_to_nothing() {
    let window = scope_window(&world(), &all_time());
    assert_eq!(json!([window["date_window"], window["date_from"]]), json!([null, null]));
}

#[test]
fn an_unknown_window_is_rejected() {
    let server = Server::new(World::empty());
    for path in ["/api/scope-window", "/api/performance"] {
        assert_eq!(server.client().get(&format!("{path}?date_window=last-week")).status, 422, "{path}");
    }
}

#[test]
fn the_hero_picker_and_recent_matches_ignore_the_window() {
    let world = world_without_my_matches();
    add_my_match(&world, "2026-06-02T12:00:00+00:00");
    let read = |scope: &Scope| {
        let overview = world::json(overview(&world.ctx(), scope, false).unwrap());
        (world::json(played_heroes(&world.ctx(), scope).unwrap()), overview)
    };
    let plain = read(&all_time());
    assert_eq!(read(&last_30_days()), plain);
    assert_eq!(plain.1["last_matches"].as_array().unwrap().len(), 1);
}
