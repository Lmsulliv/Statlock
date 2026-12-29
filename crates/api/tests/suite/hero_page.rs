//! The hero page: popular items the player buys less often, and the games behind a
//! matchup row (acceptance scenarios 96-102 in docs/presentation-spec.md).

use chrono::{TimeZone, Utc};
use rusqlite::params;
use serde_json::{Value, json};

use crate::world::{
    E_BRACKET, E_ERA, E_TWO, E_WEAK, ENEMY, ERA2, HERO_BRAWL, HERO_ME, IT_WATCH, IT_WEAK, JUNE, MAY, ME, World,
    json as to_json,
};
use api::queries::matchups::MatchupGame;
use api::scope::{CompareTo, DateWindow, Scope};
use api::service::item_page::item_page;
use api::service::items::popular_items;
use api::service::matchups::{matchup_games, matchups};
use stats::num::round_to;
use stats::{BASELINE_FLOOR, Z_CLEAR, wilson_interval};

/// The seeded world's Normal games on HERO_ME.
const MY_GAMES: i64 = 49;
const NEVER: i64 = 500;
const RETIRED: i64 = 502;
const INTERNAL: i64 = 503;
const NICHE: i64 = 504;

/// The seeded world with more items, and no item baseline until `add_bracket`.
fn items_world() -> World {
    let world = World::seeded();
    world.exec("DELETE FROM baseline_hero_item_stats", []);
    for (id, name, disabled) in
        [(NEVER, "Cold Front", 0), (RETIRED, "Spirit Armor", 1), (INTERNAL, "upgrade_secret", 0), (NICHE, "Warp Stone", 0)]
    {
        world.exec(
            "INSERT INTO items(item_id, name, is_disabled, fetched_at) VALUES (?, ?, ?, 't')",
            params![id, name, disabled],
        );
    }
    world
}

/// One bracket of a hero's baseline: its games, and the buyers of each item.
struct Totals {
    games: Option<i64>,
    badge: i64,
    era: i64,
    hero: i64,
}

const TOTALS: Totals = Totals { games: Some(1000), badge: 50, era: 0, hero: HERO_ME };

fn add_bracket(world: &World, t: Totals, buyers: &[(i64, i64)]) {
    if let Some(games) = t.games {
        world.exec(
            "INSERT INTO baseline_hero_totals VALUES (1, ?, ?, ?, ?, 0, ?, 't')",
            [t.hero, t.era, t.badge, t.badge + 9, games],
        );
    }
    for (item, n) in buyers {
        world.exec(
            "INSERT INTO baseline_hero_item_stats(snapshot_id, hero_id, item_id, era_id, badge_min, badge_max,
                                                  wins, matches, avg_purchase_s, fetched_at)
             VALUES (1, ?, ?, ?, ?, ?, 0, ?, 300, 't')",
            [t.hero, *item, t.era, t.badge, t.badge + 9, *n],
        );
    }
}

fn popular_at(world: &World, scope: Scope) -> Value {
    to_json(popular_items(&world.ctx(), &scope.snapped(), HERO_ME).unwrap())
}

fn popular(world: &World) -> Value {
    popular_at(world, Scope::default())
}

fn at_badges(badge_min: i64, badge_max: i64) -> Scope {
    Scope { badge_min, badge_max, ..Default::default() }
}

/// One field of every entry in a JSON list.
fn each(list: &Value, field: &str) -> Vec<Value> {
    list.as_array().expect("a list").iter().map(|entry| entry[field].clone()).collect()
}

// ── Popular items you buy less often ─────────────────────────────────────────

/// Scenario 97. IT_WEAK is in 30 of my 49 games and IT_WATCH in 5.
#[test]
fn a_popular_item_bought_clearly_less_is_listed() {
    let world = items_world();
    add_bracket(&world, TOTALS, &[(NEVER, 600), (IT_WATCH, 700), (IT_WEAK, 650), (NICHE, 399)]);

    let body = popular(&world);

    assert_eq!((&body["reason"], &body["games"], &body["games_needed"]), (&json!(null), &json!(MY_GAMES), &json!(0)));
    // NICHE is just under 40%.
    assert_eq!(
        (&body["popular_share"], &body["popular_count"], &body["population_games"]),
        (&json!(0.4), &json!(3), &json!(1000))
    );
    assert_eq!(each(&body["items"], "item_id"), [IT_WATCH, NEVER]); // most popular first
    let (low, high) = wilson_interval(5, MY_GAMES, Z_CLEAR);
    assert_eq!(
        body["items"][0],
        json!({
            "item_id": IT_WATCH, "name": "Extra Health", "image_url": null,
            "games": MY_GAMES, "buyers": 5, "buy_rate": round_to(5.0 / MY_GAMES as f64, 4),
            "ci_low": round_to(low, 4), "ci_high": round_to(high, 4),
            "population_buy_rate": 0.7, "population_games": 1000,
        })
    );
    let never = &body["items"][1];
    assert_eq!((&never["buyers"], &never["buy_rate"], &never["ci_low"]), (&json!(0), &json!(0.0), &json!(0.0)));
}

#[test]
fn disabled_and_internal_items_are_never_compared() {
    let world = items_world();
    add_bracket(&world, TOTALS, &[(RETIRED, 900), (INTERNAL, 900), (NEVER, 600)]);
    let body = popular(&world);
    assert_eq!(each(&body["items"], "item_id"), [NEVER]);
    assert_eq!(body["popular_count"], 1);
}

#[test]
fn the_population_rate_matches_the_item_page() {
    let world = items_world();
    add_bracket(&world, TOTALS, &[(NEVER, 600)]);
    add_bracket(&world, Totals { games: Some(500), badge: 60, ..TOTALS }, &[(NEVER, 450)]);

    let page = to_json(item_page(&world.ctx(), &Scope::default(), NEVER).unwrap());
    let hero = &page["population"]["heroes"][0];
    let item = &popular(&world)["items"][0];
    assert_eq!((&item["population_buy_rate"], &item["population_games"]), (&hero["buy_rate"], &hero["games"]));
    assert_eq!((&hero["buy_rate"], &hero["games"]), (&json!(0.7), &json!(1500)));
}

/// Scenario 96: a rank range that keeps only my 4 low-badge games.
#[test]
fn below_the_games_minimum() {
    let world = items_world();
    add_bracket(&world, Totals { badge: 20, ..TOTALS }, &[(NEVER, 900)]);
    let body = popular_at(&world, at_badges(20, 29));
    assert_eq!(body["reason"], "too_few_games");
    assert_eq!((&body["games"], &body["games_minimum"], &body["games_needed"]), (&json!(4), &json!(10), &json!(6)));
    assert_eq!((&body["items"], &body["popular_count"]), (&json!([]), &json!(null)));
}

#[test]
fn provisional_games_do_not_count() {
    let world = items_world();
    add_bracket(&world, TOTALS, &[(NEVER, 900)]);
    world.exec(
        "INSERT INTO account_match_summaries(match_id, account_id, hero_id, start_time, game_mode, won, fetched_at)
         VALUES (9999, ?, ?, ?, '1', 1, 't')",
        params![ME, HERO_ME, JUNE],
    );
    // The summary is one of my games everywhere else.
    let known = world.db.count("SELECT COUNT(*) FROM v_account_matches WHERE account_id = 1 AND hero_id = 7");
    assert_eq!(known, MY_GAMES + 1);
    assert_eq!(popular(&world)["games"], MY_GAMES);
}

/// Scenario 98.
#[test]
fn a_player_who_buys_every_popular_item() {
    let world = items_world();
    add_bracket(&world, TOTALS, &[(IT_WEAK, 600)]);
    let body = popular(&world);
    assert_eq!(
        (&body["reason"], &body["popular_count"], &body["items"]),
        (&json!("none_below"), &json!(1), &json!([]))
    );
}

#[test]
fn no_item_is_popular() {
    let world = items_world();
    add_bracket(&world, TOTALS, &[(NICHE, 100)]);
    let body = popular(&world);
    assert_eq!((&body["reason"], &body["popular_count"]), (&json!("nothing_popular"), &json!(0)));
}

/// Scenario 99: hero totals exist, but the bracket's item call failed.
#[test]
fn a_missing_baseline_is_named_before_the_games_minimum() {
    let world = items_world();
    add_bracket(&world, Totals { badge: 20, ..TOTALS }, &[]);
    world.exec("INSERT INTO baseline_fetch_failures VALUES (0, 'item-stats', 20, 0, 1, 't')", []);
    let body = popular_at(&world, at_badges(20, 29));
    assert_eq!(
        (&body["reason"], &body["games"], &body["games_needed"]),
        (&json!("no_baseline"), &json!(4), &json!(null))
    );
    assert_eq!((&body["population_games"], &body["items"]), (&json!(0), &json!([])));
    let missing = &body["coverage"]["eras"][0]["missing"];
    assert_eq!(each(missing, "badge_min"), [20]);
    assert_eq!(each(missing, "reason"), ["fetch_failed"]);
}

#[test]
fn brackets_without_this_hero_are_no_baseline_for_it() {
    let world = items_world();
    add_bracket(&world, Totals { hero: E_TWO, ..TOTALS }, &[(NEVER, 900)]);
    assert_eq!(popular(&world)["reason"], "no_baseline");
}

#[test]
fn a_thin_baseline() {
    let world = items_world();
    add_bracket(&world, Totals { games: Some(BASELINE_FLOOR - 1), ..TOTALS }, &[(NEVER, 25)]);
    let body = popular(&world);
    assert_eq!(
        (&body["reason"], &body["population_games"]),
        (&json!("thin_baseline"), &json!(BASELINE_FLOOR - 1))
    );
    assert_eq!((&body["games_needed"], &body["items"]), (&json!(null), &json!([])));
}

#[test]
fn item_rows_of_an_unusable_bracket_do_not_count() {
    let world = items_world();
    add_bracket(&world, TOTALS, &[(NEVER, 100)]);
    // No hero totals, so it counts on neither side.
    add_bracket(&world, Totals { games: None, badge: 60, ..TOTALS }, &[(NEVER, 900)]);
    assert_eq!(popular(&world)["reason"], "nothing_popular");
}

/// Scenario 100.
#[test]
fn coverage_names_eras_and_ranks() {
    let world = items_world();
    add_bracket(&world, Totals { era: ERA2, ..TOTALS }, &[(NEVER, 900)]);
    let body = popular_at(&world, Scope { era_ids: Some(vec![ERA2]), ..Default::default() });
    assert_eq!(body["coverage"]["all_time"], false);
    assert_eq!(each(&body["coverage"]["eras"], "label"), ["E2"]);
    assert_eq!(each(&body["coverage"]["eras"][0]["used"], "badge_min"), [50]);
}

#[test]
fn scopes_without_a_population() {
    let world = items_world();
    add_bracket(&world, TOTALS, &[(NEVER, 900)]);
    let brawl = Scope { game_mode: "4".into(), ..Default::default() };
    let above = Scope { compare_to: Some(CompareTo::BracketAbove), ..Default::default() };
    for (scope, reason, why) in
        [(brawl, "street_brawl", json!(null)), (above, "no_comparison", json!("no_rank"))]
    {
        let body = popular_at(&world, scope);
        assert_eq!((&body["reason"], &body["comparison_reason"]), (&json!(reason), &why));
        assert_eq!((&body["coverage"], &body["population_games"]), (&json!(null), &json!(null)), "{reason}");
        assert_eq!(body["items"], json!([]), "{reason}");
    }
}

// ── The games behind a matchup row ───────────────────────────────────────────

fn games_against(world: &World, enemy: i64, scope: &Scope) -> Vec<MatchupGame> {
    matchup_games(&world.ctx(), scope, HERO_ME, enemy).unwrap()
}

fn match_ids(games: &[MatchupGame]) -> Vec<i64> {
    games.iter().map(|game| game.match_id).collect()
}

/// Scenario 101. Same start time, so the higher match id comes first.
#[test]
fn a_two_game_matchup_lists_both() {
    let world = World::seeded();
    let games = games_against(&world, E_TWO, &Scope::default());
    assert_eq!(match_ids(&games), [1001, 1000]);
    assert_eq!(
        to_json(&games[0]),
        json!({"match_id": 1001, "start_time": JUNE, "won": true, "kills": null, "deaths": null,
               "assists": null, "duration_s": 1800})
    );
}

#[test]
fn newest_first() {
    let world = World::seeded();
    let games = games_against(&world, E_ERA, &Scope::default());
    let starts: Vec<&str> = games.iter().map(|game| game.start_time.as_str()).collect();
    assert_eq!(starts, [JUNE, JUNE, MAY, MAY]);
}

/// Put me in lane 1, and the enemy in the lane this SQL expression gives.
fn set_lanes(world: &World, enemy_lane: &str) {
    world.exec("UPDATE match_players SET lane = 1 WHERE account_id = ?", [ME]);
    world.exec(&format!("UPDATE match_players SET lane = {enemy_lane} WHERE account_id = ?"), [ENEMY]);
}

/// Scenarios 101-102.
#[test]
fn the_list_is_as_long_as_every_rows_count() {
    let mut world = World::seeded();
    // The last 90 days then keep the June games and drop the May ones.
    world.now = Utc.with_ymd_and_hms(2026, 8, 20, 12, 0, 0).unwrap();
    set_lanes(&world, "CASE WHEN match_id % 3 = 0 THEN 2 ELSE 5 END");
    let scopes = [
        (Scope::default(), MY_GAMES),
        (Scope { era_ids: Some(vec![ERA2]), ..Default::default() }, 47),
        (at_badges(20, 29), 4),
        (Scope { in_lane: true, ..Default::default() }, 16),
        (Scope { date_window: Some(DateWindow::Last90Days), ..Default::default() }, 47),
    ];
    for (scope, games_in_scope) in scopes {
        let rows = matchups(&world.ctx(), &scope, Some(HERO_ME)).unwrap();
        assert_eq!(rows.iter().map(|row| row.games).sum::<i64>(), games_in_scope, "{scope:?}");
        for row in rows {
            let listed = games_against(&world, row.enemy_hero_id, &scope);
            assert_eq!(listed.len() as i64, row.games, "{scope:?}");
            assert_eq!(listed.iter().filter(|game| game.won).count() as i64, row.wins, "{scope:?}");
        }
    }
}

/// Scenario 102: lanes 1 and 2 are one pair, 3 is the next.
#[test]
fn in_lane_keeps_only_the_same_lane_pair() {
    let world = World::seeded();
    set_lanes(&world, "CASE match_id WHEN 1000 THEN 2 ELSE 3 END");
    let in_lane = Scope { in_lane: true, ..Default::default() };
    assert_eq!(match_ids(&games_against(&world, E_TWO, &in_lane)), [1000]);
    assert_eq!(games_against(&world, E_TWO, &Scope::default()).len(), 2);
}

#[test]
fn only_this_hero_and_mode() {
    let world = World::seeded();
    assert_eq!(matchup_games(&world.ctx(), &Scope::default(), HERO_BRAWL, E_WEAK).unwrap(), []);
    assert_eq!(games_against(&world, E_BRACKET, &Scope::default()).len(), 8);
}

#[test]
fn no_account_is_empty_not_an_error() {
    let world = World::empty();
    assert_eq!(games_against(&world, E_TWO, &Scope::default()), []);
    let body = popular(&world);
    assert_eq!(
        (&body["reason"], &body["games"], &body["games_needed"], &body["items"]),
        (&json!("too_few_games"), &json!(0), &json!(10), &json!([]))
    );
}
