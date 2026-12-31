//! The comparison group (presentation-spec acceptance scenarios 2, 38-42 and 44): "Compare
//! against: one bracket above my rank" moves every population baseline and none of the
//! personal numbers.
//!
//! I am rank 46 (Sentinel 6), so the bracket above is badges 50-59. Every bracket's
//! baseline has its own size and its own kill count, so an assertion on either names the
//! bracket it came from.

use api::scope::{CompareTo, GAME_MODE_NORMAL, Scope};
use rusqlite::params;
use serde_json::{Value, json};
use stats::BASELINE_FLOOR;
use tracker::reference::load_ranks;
use tracker::testing::load_fixture;

use crate::http::Server;
use crate::scope_world::{ENEMY_HERO, FIELD, Game, ME, MY_HERO, NOW, digest_entries, entry, play, scope_world, screen};
use crate::world::{World, add_hero_totals};

/// Before the ranked launch of July 30.
const LEGACY: &str = "2026-07-01T12:00:00+00:00";
const SEASON_1: &str = "2026-10-01T12:00:00+00:00";
const SEASON_2: &str = "2026-12-01T12:00:00+00:00";

const FIELD_GAMES_40: i64 = 35;
/// In the bracket above me.
const FIELD_GAMES_50: i64 = BASELINE_FLOOR;
const FIELD_KILLS_50: i64 = 10;
/// (bracket floor, the field's games on my hero, their kills)
const FIELD_BRACKETS: [(i64, i64, i64); 3] =
    [(40, FIELD_GAMES_40, 20), (50, FIELD_GAMES_50, FIELD_KILLS_50), (60, 32, 30)];

const STORED_40: i64 = 4_000;
const STORED_50: i64 = 500;
const STORED_110: i64 = 11_000;
/// (bracket floor, games in the stored matchup and item baselines)
const STORED: [(i64, i64); 4] = [(40, STORED_40), (50, STORED_50), (60, 60_000), (110, STORED_110)];

/// My matches, six of each: (team badge, won). Badge 0 is what matches report since the
/// launch.
const MINE: [(i64, bool); 3] = [(0, false), (45, false), (45, true)];
const MY_GAMES: i64 = 18;
const LOSING_ITEM: i64 = 901;

const GAME: Game<'static> = Game {
    start: LEGACY,
    account: FIELD,
    won: false,
    mode: GAME_MODE_NORMAL,
    kills: 5,
    badge: 0,
    era: None,
    lane_worth: 4000,
};

fn world() -> World {
    let world = scope_world();
    let ranks = load_fixture("assets_ranks_seasonal.json");
    load_ranks(&world.db, ranks.as_array().unwrap(), NOW).unwrap();
    for (bracket, matches) in STORED {
        store_baselines(&world, bracket, matches, false);
    }
    for (bracket, games, kills) in FIELD_BRACKETS {
        for _ in 0..games {
            play(&world, Game { badge: bracket + 5, kills, ..GAME });
        }
    }
    // A win comes with a big lane lead, so the digest has a win condition to show.
    for (badge, won) in MINE {
        for _ in 0..6 {
            play(&world, Game { account: ME, badge, won, lane_worth: if won { 8000 } else { 1000 }, ..GAME });
        }
    }
    // A second item, only in my losses: without other games there is nothing to judge it by.
    world.exec("INSERT INTO items(item_id, name, fetched_at) VALUES (?, 'Lost cause', ?)", params![LOSING_ITEM, NOW]);
    world.exec(
        "INSERT INTO match_item_purchases(match_id, player_slot, account_id, item_id, purchase_time_s)
         SELECT match_id, player_slot, account_id, ?, 600 FROM match_players WHERE account_id = ? AND won = 0",
        [LOSING_ITEM, ME],
    );
    set_rank(&world, Some((46, SEASON_2)));
    world
}

/// Replace my rank history with one (badge, time), or with nothing.
fn set_rank(world: &World, rank: Option<(i64, &str)>) {
    world.exec("DELETE FROM account_rank_history", []);
    if let Some((badge, at)) = rank {
        world.exec(
            "INSERT INTO account_rank_history(account_id, match_id, badge, recorded_at) VALUES (?, 1, ?, ?)",
            params![ME, badge, at],
        );
    }
}

/// Set one bracket's stored matchup and item baselines to `matches` games.
fn store_baselines(world: &World, bracket: i64, matches: i64, same_lane: bool) {
    let top = if bracket == 110 { 116 } else { bracket + 9 };
    let wins = matches * 9 / 10;
    world.exec(
        "INSERT OR REPLACE INTO baseline_hero_matchups(snapshot_id, hero_id, enemy_hero_id, era_id, badge_min,
                                                       badge_max, same_lane, wins, matches, fetched_at)
         VALUES (1, ?, ?, 0, ?, ?, ?, ?, ?, ?)",
        params![MY_HERO, ENEMY_HERO, bracket, top, same_lane, wins, matches, NOW],
    );
    world.exec(
        "INSERT OR REPLACE INTO baseline_hero_item_stats(snapshot_id, hero_id, item_id, era_id, badge_min,
                                                         badge_max, wins, matches, avg_purchase_s, fetched_at)
         VALUES (1, ?, ?, 0, ?, ?, ?, ?, 500, ?)",
        params![MY_HERO, LOSING_ITEM, bracket, top, wins, matches, NOW],
    );
    // As many games without the item, and won as often.
    add_hero_totals(world, MY_HERO, 0, (bracket, top), 2 * wins, 2 * matches);
}

// ── Scopes ───────────────────────────────────────────────────────────────────

fn default() -> Scope {
    Scope::default()
}

fn my_bracket() -> Scope {
    Scope { badge_min: 40, badge_max: 49, ..default() }
}

fn brawl() -> Scope {
    Scope { game_mode: "4".into(), ..default() }
}

/// The scope, compared with the bracket above.
fn above(scope: Scope) -> Scope {
    Scope { compare_to: Some(CompareTo::BracketAbove), ..scope }
}

// ── One baselined row of every screen ────────────────────────────────────────

struct Row {
    name: &'static str,
    read: fn(&World, &Scope) -> Value,
    /// The fields that describe only me. Everything else on the row is the baseline or a
    /// comparison with it.
    personal: &'static [&'static str],
    baseline_games: &'static str,
}

const ROWS: [Row; 6] = [
    Row {
        name: "matchups",
        read: matchup,
        personal: &["games", "wins", "winrate", "ci_low", "ci_high", "kills_by_them_on_you", "kills_by_you_on_them"],
        baseline_games: "global_matches",
    },
    Row {
        name: "items",
        read: item,
        // The interval is not here: it is about the gap to the field's gain from the item.
        personal: &["games", "wins", "winrate", "avg_purchase_s", "hero_games", "hero_winrate"],
        baseline_games: "global_matches",
    },
    Row {
        name: "performance",
        read: kills,
        personal: &["games", "mean", "ci_low", "ci_high"],
        baseline_games: "baseline_games",
    },
    Row {
        name: "laning",
        read: lane_worth,
        personal: &["games", "mean", "ci_low", "ci_high"],
        baseline_games: "baseline_games",
    },
    Row { name: "trends", read: kills_trend, personal: &["points"], baseline_games: "baseline_games" },
    Row {
        name: "deaths",
        read: first_minute_deaths,
        personal: &["games", "mean", "ci_low", "ci_high", "deaths"],
        baseline_games: "baseline_games",
    },
];

/// Trends draws a reference line without a verdict, so it has no verdict_reason.
fn verdict_rows() -> impl Iterator<Item = &'static Row> {
    ROWS.iter().filter(|row| row.name != "trends")
}

impl Row {
    fn personal(&self, world: &World, scope: &Scope) -> Vec<Value> {
        let row = (self.read)(world, scope);
        self.personal.iter().map(|name| row.get(name).unwrap_or_else(|| panic!("no {name} in {row}")).clone()).collect()
    }

    fn baseline_games(&self, world: &World, scope: &Scope) -> i64 {
        (self.read)(world, scope)[self.baseline_games].as_i64().unwrap()
    }
}

fn matchup(world: &World, scope: &Scope) -> Value {
    screen(world, "matchups", scope)[0].clone()
}

fn item(world: &World, scope: &Scope) -> Value {
    entry(&screen(world, "items", scope), "item_name", "Lost cause").clone()
}

fn kills(world: &World, scope: &Scope) -> Value {
    entry(&screen(world, "performance", scope)["rows"][0]["metrics"], "key", "kills").clone()
}

fn lane_worth(world: &World, scope: &Scope) -> Value {
    screen(world, "laning", scope)[0]["metrics"][0].clone()
}

fn trend(world: &World, key: &str, scope: &Scope) -> Value {
    entry(&screen(world, "trends", scope)["metrics"], "key", key).clone()
}

fn kills_trend(world: &World, scope: &Scope) -> Value {
    let mut body = trend(world, "kills", scope);
    for point in body["points"].as_array_mut().unwrap() {
        point.as_object_mut().unwrap().remove("baseline"); // the rest of a point is mine
    }
    body
}

fn first_minute_deaths(world: &World, scope: &Scope) -> Value {
    let body = screen(world, "death-patterns", scope);
    body["timeline"].as_array().unwrap().iter().find(|bucket| bucket["deaths"] != 0).unwrap().clone()
}

fn comparison(world: &World, scope: Scope) -> Value {
    screen(world, "scope-comparison", &above(scope))
}

// ── Scenario 2: what the rank range moves under each setting ─────────────────

#[test]
fn the_rank_range_moves_both_sides_by_default() {
    let world = world();
    let (all, narrow) = (matchup(&world, &default()), matchup(&world, &my_bracket()));
    assert_eq!((&all["games"], &narrow["games"]), (&json!(MY_GAMES), &json!(12)));
    assert_eq!(all["global_matches"], STORED.map(|(_, matches)| matches).iter().sum::<i64>());
    assert_eq!(narrow["global_matches"], STORED_40);
    assert_eq!(kills(&world, &my_bracket())["baseline_games"], FIELD_GAMES_40);
}

#[test]
fn the_rank_range_moves_only_my_side_against_the_bracket_above() {
    let world = world();
    let (all, narrow) = (above(default()), above(my_bracket()));
    for row in &ROWS {
        assert_ne!(row.personal(&world, &all), row.personal(&world, &narrow), "{}", row.name);
        assert_eq!(row.baseline_games(&world, &all), row.baseline_games(&world, &narrow), "{}", row.name);
    }
}

// ── Scenario 38: my numbers stay, the baseline moves to badges 50-59 ─────────

#[test]
fn my_numbers_are_identical_under_both_settings() {
    let world = world();
    for (label, scope) in [("all ranks", default()), ("my bracket", my_bracket())] {
        let compared = above(scope.clone());
        for row in &ROWS {
            let context = format!("{} at {label}", row.name);
            assert_eq!(row.personal(&world, &scope), row.personal(&world, &compared), "{context}");
            assert_ne!(row.baseline_games(&world, &scope), row.baseline_games(&world, &compared), "{context}");
        }
    }
}

#[test]
fn every_baseline_covers_exactly_the_bracket_above() {
    let (world, scope) = (world(), above(default()));
    assert_eq!(matchup(&world, &scope)["global_matches"], STORED_50);
    assert_eq!(item(&world, &scope)["global_matches"], STORED_50);
    let kills = kills(&world, &scope);
    assert_eq!(kills["baseline_games"], FIELD_GAMES_50);
    assert_eq!(kills["baseline_mean"], FIELD_KILLS_50 as f64);
    assert_eq!(lane_worth(&world, &scope)["baseline_games"], FIELD_GAMES_50);
    let trend = kills_trend(&world, &scope);
    assert_eq!(trend["baseline_games"], FIELD_GAMES_50);
    assert_eq!(trend["baseline"], FIELD_KILLS_50 as f64);
    assert_eq!(first_minute_deaths(&world, &scope)["baseline_games"], FIELD_GAMES_50);
}

#[test]
fn in_lane_uses_the_same_lane_baseline_of_the_bracket_above() {
    let world = world();
    store_baselines(&world, 40, 77, true);
    store_baselines(&world, 50, 88, true);
    let scope = above(Scope { in_lane: true, ..default() });
    assert_eq!(matchup(&world, &scope)["global_matches"], 88);
}

#[test]
fn the_win_rate_trend_keeps_its_own_baseline() {
    let world = world();
    let plain = trend(&world, "win_rate", &default());
    assert_eq!(trend(&world, "win_rate", &above(default())), plain);
    assert_eq!(plain["baseline_games"], MY_GAMES);
}

#[test]
fn self_baselined_and_descriptive_screens_ignore_the_setting() {
    let world = world();
    for name in ["tilt", "hero-records", "recurring-players", "hero-skill-order", "heroes"] {
        assert_eq!(screen(&world, name, &above(default())), screen(&world, name, &default()), "{name}");
    }
}

#[test]
fn the_digest_follows_the_setting_without_moving_my_numbers() {
    let world = world();
    let body = screen(&world, "improvement", &above(default()));
    let entries = digest_entries(&body);
    for kind in ["matchup", "item"] {
        assert!(entries.iter().any(|entry| entry["kind"] == kind), "no {kind}");
    }
    for entry in entries {
        let row = match entry["kind"].as_str().unwrap() {
            "matchup" => matchup(&world, &default()),
            "item" => item(&world, &default()),
            kind => panic!("unexpected {kind}"),
        };
        for name in ["games", "wins", "winrate", "ci_low", "ci_high"] {
            assert!(row[name].is_number(), "{name}");
            assert_eq!(entry[name], row[name], "{name}");
        }
        assert_eq!(entry["global_matches"], STORED_50);
    }
}

#[test]
fn what_wins_your_games_does_not_move() {
    let world = world();
    // A bracket above so rich that nobody at my rank "wins lane" by its standard.
    for _ in 0..40 {
        play(&world, Game { badge: 55, lane_worth: 500_000, ..GAME });
    }
    let plain = screen(&world, "improvement", &my_bracket())["win_conditions"].clone();
    entry(&plain, "key", "won_lane");
    assert_eq!(screen(&world, "improvement", &above(my_bracket()))["win_conditions"], plain);
}

#[test]
fn the_resolved_group_is_described() {
    let body = comparison(&world(), default());
    assert_eq!(body["reason"], Value::Null);
    let rank = &body["current_rank"];
    assert_eq!((&rank["name"], &rank["badge"]), (&json!("Sentinel"), &json!(46)));
    assert_eq!(body["bracket"], json!({ "tier": 5, "name": "Mystic", "badge_min": 50, "badge_max": 59 }));
    assert_eq!(body["local_games"], 2 * FIELD_GAMES_50);
    assert_eq!(body["local_newest_match_at"], LEGACY);
    assert_eq!(body["local_bracket_name"], "Ritualist"); // what 50-59 meant back then
}

#[test]
fn the_old_bracket_name_goes_once_newer_matches_exist() {
    let world = world();
    play(&world, Game { badge: 55, start: SEASON_2, ..GAME });
    let body = comparison(&world, default());
    assert_eq!(body["local_newest_match_at"], SEASON_2);
    assert_eq!(body["local_bracket_name"], Value::Null);
}

#[test]
fn the_local_count_follows_the_rest_of_the_scope() {
    // Eras are assigned at ingestion; no match here has one, so none qualifies.
    let body = comparison(&world(), Scope { era_ids: Some(vec![1]), ..default() });
    assert_eq!(body["bracket"]["tier"], 5);
    assert_eq!((&body["local_games"], &body["local_newest_match_at"]), (&json!(0), &Value::Null));
}

#[test]
fn cached_baselines_do_not_leak_between_the_settings() {
    let world = world();
    let counts = |scope: &Scope| ROWS.each_ref().map(|row| row.baseline_games(&world, scope));
    let (plain, compared) = (counts(&default()), counts(&above(default())));
    for (i, row) in ROWS.iter().enumerate() {
        assert_ne!(plain[i], compared[i], "{}", row.name);
    }
    assert_eq!((counts(&default()), counts(&above(default()))), (plain, compared));
    // Rank ranges share the entry, because the baseline ignores them here.
    let misses = world.caches.snapshot.stats().misses;
    matchup(&world, &above(my_bracket()));
    assert_eq!(world.caches.snapshot.stats().misses, misses);
}

// ── Scenarios 39-41: no bracket to compare with ──────────────────────────────

/// (my rank, the reason there is no bracket above it)
const NO_BRACKET: [(Option<(i64, &str)>, &str); 3] =
    [(Some((113, SEASON_2)), "top_bracket"), (None, "no_rank"), (Some((46, LEGACY)), "no_rank")];

fn assert_no_comparison(row: &Value, context: &str) {
    assert_eq!(row["verdict"], "not_enough_data", "{context}");
    assert_eq!(row["verdict_reason"], "no_comparison", "{context}");
    for name in ["delta", "global_rate", "baseline_mean"] {
        assert!(row[name].is_null(), "{context}: {name}");
    }
}

#[test]
fn no_bracket_keeps_my_numbers_and_compares_with_nothing() {
    let world = world();
    for (rank, _) in NO_BRACKET {
        set_rank(&world, rank);
        for row in &ROWS {
            let context = format!("{} at {rank:?}", row.name);
            assert_eq!(row.personal(&world, &above(default())), row.personal(&world, &default()), "{context}");
            assert_eq!(row.baseline_games(&world, &above(default())), 0, "{context}");
            if row.name != "trends" {
                assert_no_comparison(&(row.read)(&world, &above(default())), &context);
            }
        }
        assert_eq!(kills_trend(&world, &above(default()))["baseline"], Value::Null, "{rank:?}");
    }
}

#[test]
fn no_bracket_gives_the_reason_and_an_empty_digest() {
    let world = world();
    for (rank, reason) in NO_BRACKET {
        set_rank(&world, rank);
        let body = comparison(&world, default());
        assert_eq!(body["reason"], reason, "{rank:?}");
        assert!(body["bracket"].is_null() && body["local_games"].is_null(), "{rank:?}");
        let digest = screen(&world, "improvement", &above(default()));
        assert!(digest_entries(&digest).is_empty(), "{rank:?}");
        assert_eq!(digest["win_conditions"], screen(&world, "improvement", &default())["win_conditions"], "{rank:?}");
    }
}

#[test]
fn the_bracket_is_the_next_tier_up() {
    let world = world();
    for (badge, tier, badge_max) in [(16, 2, 29), (96, 10, 109), (106, 11, 116)] {
        set_rank(&world, Some((badge, SEASON_2)));
        let bracket = &comparison(&world, default())["bracket"];
        assert_eq!(
            json!([bracket["tier"], bracket["badge_min"], bracket["badge_max"]]),
            json!([tier, tier * 10, badge_max])
        );
    }
}

#[test]
fn the_top_bracket_is_reachable_from_the_one_below() {
    let world = world();
    set_rank(&world, Some((106, SEASON_2)));
    assert_eq!(matchup(&world, &above(default()))["global_matches"], STORED_110);
}

#[test]
fn a_rank_from_an_earlier_season_of_this_system_counts() {
    let world = world();
    set_rank(&world, Some((46, SEASON_1)));
    assert_eq!(comparison(&world, default())["bracket"]["name"], "Mystic");
}

#[test]
fn street_brawl_has_no_bracket_above() {
    let world = world();
    for (account, games) in [(ME, 6), (FIELD, BASELINE_FLOOR)] {
        for _ in 0..games {
            play(&world, Game { account, mode: "4", ..GAME });
        }
    }
    assert_eq!(comparison(&world, brawl())["reason"], "street_brawl");
    let (plain, compared) = (kills_trend(&world, &brawl()), kills_trend(&world, &above(brawl())));
    assert!(plain["baseline"].is_number());
    assert_eq!(compared["baseline"], Value::Null);
    assert_eq!(compared["points"], plain["points"]);
}

#[test]
fn an_empty_database_resolves_without_an_error() {
    let world = World::empty();
    assert_eq!(comparison(&world, default())["reason"], "no_rank");
    assert_eq!(screen(&world, "performance", &above(default()))["rows"], json!([]));
}

// ── Scenario 42: a sparse bracket above ──────────────────────────────────────

#[test]
fn a_sparse_bracket_above_reads_as_a_thin_baseline() {
    for (games, reason) in [(BASELINE_FLOOR - 1, json!("thin_baseline")), (BASELINE_FLOOR, Value::Null)] {
        let world = world();
        set_rank(&world, Some((66, SEASON_2))); // 70-79: empty until this test fills it
        store_baselines(&world, 70, games, false);
        for _ in 0..games {
            play(&world, Game { badge: 75, ..GAME });
        }
        for row in verdict_rows() {
            let context = format!("{} at {games} games", row.name);
            let body = (row.read)(&world, &above(default()));
            assert_eq!(body["verdict_reason"], reason, "{context}");
            assert_eq!(body[row.baseline_games], games, "{context}");
            assert!(body["global_rate"].is_number() || body["baseline_mean"].is_number(), "{context}");
            if !reason.is_null() {
                assert_eq!(body["verdict"], "not_enough_data", "{context}");
            }
        }
    }
}

#[test]
fn a_bracket_above_with_no_games_is_no_comparison() {
    let world = world();
    set_rank(&world, Some((66, SEASON_2)));
    assert_eq!(comparison(&world, default())["bracket"]["tier"], 7);
    for row in verdict_rows() {
        assert_no_comparison(&(row.read)(&world, &above(default())), row.name);
    }
}

#[test]
fn the_default_setting_never_says_no_comparison() {
    let world = world();
    world.exec("DELETE FROM baseline_hero_matchups", []);
    let row = matchup(&world, &default());
    assert_eq!((&row["global_matches"], &row["verdict_reason"]), (&json!(0), &Value::Null));
}

// ── Scenario 44: the setting in a request ────────────────────────────────────

#[test]
fn no_setting_resolves_to_nothing() {
    let body = screen(&world(), "scope-comparison", &default());
    let fields = body.as_object().unwrap();
    assert!(!fields.is_empty() && fields.values().all(Value::is_null), "{body}");
}

#[test]
fn an_unknown_setting_is_rejected() {
    let server = Server::new(World::empty());
    for path in ["/api/scope-comparison", "/api/performance"] {
        assert_eq!(server.client().get(&format!("{path}?compare_to=two-above")).status, 422, "{path}");
    }
}

/// The group gives away the account's rank, so it sits behind the same gate.
#[test]
fn a_private_account_hides_its_comparison_group() {
    let world = world();
    let user_id = api::auth::find_or_create_user(&world.db, ME, world.now).unwrap();
    world.exec("UPDATE users SET profile_private = 1 WHERE user_id = ?", [user_id]);
    let path = format!("/api/scope-comparison?compare_to=bracket-above&account_id={ME}");
    Server::with_login_on(world).client().get(&path).assert_not_available(&path);
}
