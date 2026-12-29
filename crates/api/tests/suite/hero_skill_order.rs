//! A hero's skill order, its ability paths and the population's beside them: scenarios
//! 104-111 in docs/presentation-spec.md. The aggregation is tested in the stats crate.

use rusqlite::params;
use serde_json::{Value, json};

use crate::world::{World, json as to_json};
use api::scope::{CompareTo, Scope};
use api::service::skill_order::hero_skill_order;
use stats::{BASELINE_FLOOR, VERDICT_FLOOR};

const ME: i64 = 1;
const WRAITH: i64 = 7;
/// A hero I never played.
const SOLO: i64 = 8;
const WHEN: &str = "2026-06-15T12:00:00+00:00";
// Clear of the ids the migrations seed.
const OLD_ERA: i64 = 101;
const NEW_ERA: i64 = 102;

const Q: i64 = 10;
const W: i64 = 20;
const E: i64 = 30;
const R: i64 = 40;

fn skill_world() -> World {
    let world = World::empty();
    for (id, name) in [(WRAITH, "Wraith"), (SOLO, "Solo")] {
        world.exec("INSERT INTO heroes(hero_id, name, fetched_at) VALUES (?, ?, 't')", params![id, name]);
    }
    for (id, name, kind) in [
        (Q, "Splatter", "signature"),
        (W, "Card Trick", "ultimate"),
        (E, "Fixation", "signature"),
        (R, "Smoke Bomb", "innate"),
    ] {
        world.exec(
            "INSERT INTO abilities(ability_id, name, ability_type, image_url, fetched_at) VALUES (?, ?, ?, ?, 't')",
            params![id, name, kind, format!("http://img/a{id}.png")],
        );
    }
    world.exec("INSERT INTO tracked_accounts(account_id, is_self, added_at) VALUES (?, 1, 't')", [ME]);
    world.exec("INSERT INTO user_accounts(user_id, account_id, is_self, added_at) VALUES (1, ?, 1, 't')", [ME]);
    world
}

/// One game on Wraith, by a player in slot 1.
struct Game<'a> {
    match_id: i64,
    player: i64,
    won: bool,
    badge: Option<i64>,
    mode: &'a str,
    era: Option<i64>,
    /// (ability, second), in point order.
    points: Vec<(i64, i64)>,
}

impl Default for Game<'_> {
    fn default() -> Self {
        Game { match_id: 0, player: ME, won: true, badge: Some(50), mode: "1", era: None, points: Vec::new() }
    }
}

fn play(world: &World, game: Game<'_>) {
    world.exec(
        "INSERT INTO matches(match_id, start_time, duration_s, game_mode, winning_team, era_id,
                             average_badge_team0, average_badge_team1, raw_json, ingested_at)
         VALUES (?, ?, 1800, ?, ?, ?, ?, ?, '{}', 't')",
        params![game.match_id, WHEN, game.mode, i64::from(!game.won), game.era, game.badge, game.badge],
    );
    world.exec(
        "INSERT INTO match_players(match_id, player_slot, account_id, hero_id, team, won) VALUES (?, 1, ?, ?, 0, ?)",
        params![game.match_id, game.player, WRAITH, game.won],
    );
    for (n, (ability, second)) in (1i64..).zip(game.points) {
        world.exec(
            "INSERT INTO ability_events(match_id, player_slot, account_id, hero_id, ability_id, point_number, game_time_s)
             VALUES (?, 1, ?, ?, ?, ?, ?)",
            params![game.match_id, game.player, WRAITH, ability, n, second],
        );
    }
}

/// A point every 30 s: `order` once each, then its first ability up to level 4.
fn first_maxes(order: [i64; 4]) -> Vec<(i64, i64)> {
    let points = order.into_iter().chain([order[0]; 3]);
    points.zip(1..).map(|(ability, n)| (ability, n * 30)).collect()
}

/// All four unlocked by 0:30, then `maxed` maxed in that order, 300 s apart from `start`.
fn maxes_from(start: i64, maxed: &[i64]) -> Vec<(i64, i64)> {
    let mut points = vec![(Q, 0), (W, 10), (E, 20), (R, 30)];
    for (ability, at) in maxed.iter().zip((start..).step_by(300)) {
        points.extend([(*ability, at - 10), (*ability, at - 10), (*ability, at)]);
    }
    points
}

fn maxes(maxed: &[i64]) -> Vec<(i64, i64)> {
    maxes_from(600, maxed)
}

/// `players` different strangers, one game each, from match id `first_match` on.
fn add_strangers(world: &World, first_match: i64, players: i64, like: &Game<'_>) {
    world.exec("BEGIN", []);
    for match_id in first_match..first_match + players {
        play(world, Game { match_id, player: 5000 + match_id, points: like.points.clone(), ..*like });
    }
    world.exec("COMMIT", []);
}

/// Enough strangers who max Q, W, E.
fn add_population(world: &World) {
    add_strangers(world, 1000, BASELINE_FLOOR, &Game { points: maxes(&[Q, W, E]), ..Default::default() });
}

fn my_games(world: &World, first_match: i64, points: Vec<(i64, i64)>, won: bool) {
    for match_id in first_match..first_match + VERDICT_FLOOR {
        play(world, Game { match_id, won, points: points.clone(), ..Default::default() });
    }
}

fn order(world: &World, scope: Scope) -> Value {
    to_json(hero_skill_order(&world.ctx(), &scope.snapped(), WRAITH).unwrap())
}

fn at_badges(badge_min: i64, badge_max: i64) -> Scope {
    Scope { badge_min, badge_max, ..Default::default() }
}

fn names(abilities: &Value) -> Vec<&str> {
    abilities.as_array().unwrap().iter().map(|a| a["ability_name"].as_str().unwrap()).collect()
}

fn paths(section: &Value) -> &Vec<Value> {
    section["paths"].as_array().unwrap()
}

// ── Opening and first maxed ──────────────────────────────────────────────────

#[test]
fn a_hero_i_never_played_is_empty() {
    let world = skill_world();
    let out = to_json(hero_skill_order(&world.ctx(), &Scope::default(), SOLO).unwrap());
    assert_eq!((&out["hero_id"], &out["games"]), (&json!(SOLO), &json!(0)));
    for field in ["opening", "first_maxed", "split"] {
        assert_eq!(out[field], json!(null), "{field}");
    }
}

#[test]
fn the_opening_and_first_maxed_ability_are_named() {
    let world = skill_world();
    for match_id in 100..103 {
        play(&world, Game { match_id, points: first_maxes([Q, W, E, R]), ..Default::default() });
    }
    let out = order(&world, Scope::default());
    assert_eq!((&out["games"], &out["opening"]["games"]), (&json!(3), &json!(3)));
    assert_eq!(names(&out["opening"]["sequence"]), ["Splatter", "Card Trick", "Fixation", "Smoke Bomb"]);
    assert_eq!(
        out["first_maxed"],
        json!({"ability": {"ability_id": Q, "ability_name": "Splatter", "ability_type": "signature",
                           "image_url": "http://img/a10.png"},
               "games": 3, "considered": 3})
    );
    assert_eq!(out["split"], json!(null)); // all wins, so there is no losses side
}

#[test]
fn the_split_shows_when_each_side_meets_the_floor() {
    let world = skill_world();
    my_games(&world, 200, first_maxes([Q, W, E, R]), true);
    my_games(&world, 300, first_maxes([W, Q, E, R]), false);
    let split = &order(&world, Scope::default())["split"];
    assert_eq!(split["wins"]["first_maxed"]["ability"]["ability_name"], "Splatter");
    assert_eq!(split["losses"]["first_maxed"]["ability"]["ability_name"], "Card Trick");
    assert_eq!(split["wins"]["games"], VERDICT_FLOOR);
}

// ── Ability paths ────────────────────────────────────────────────────────────

/// Scenarios 104 and 111.
#[test]
fn my_path_sits_beside_the_populations() {
    let world = skill_world();
    my_games(&world, 1, maxes_from(700, &[W, Q, R]), true);
    add_population(&world);

    let out = order(&world, Scope::default());

    let [mine] = &paths(&out["path"])[..] else { panic!("one path: {}", out["path"]) };
    assert_eq!((names(&mine["abilities"]), &mine["games"]), (vec!["Card Trick", "Splatter"], &json!(VERDICT_FLOOR)));
    assert_eq!(mine["third"]["ability"]["ability_name"], "Smoke Bomb");

    let population = &out["population"];
    assert_eq!((&population["reason"], &population["has_common"]), (&json!(null), &json!(true)));
    assert_eq!(population["common_share"], 0.25);
    let [theirs] = &paths(population)[..] else { panic!("one path: {population}") };
    assert_eq!(names(&theirs["abilities"]), ["Splatter", "Card Trick"]);
    assert_eq!(
        (&theirs["games"], &theirs["players"], &theirs["share"]),
        (&json!(BASELINE_FLOOR), &json!(BASELINE_FLOOR), &json!(1.0))
    );
    assert_eq!(
        theirs["third"],
        json!({"ability": {"ability_id": E, "ability_name": "Fixation", "ability_type": "signature",
                           "image_url": "http://img/a30.png"},
               "games": BASELINE_FLOOR, "considered": BASELINE_FLOOR})
    );
    // My own games are not in the population.
    assert_eq!(population["games"], BASELINE_FLOOR);
    for verdict_like in ["wins", "winrate", "verdict"] {
        assert!(theirs.get(verdict_like).is_none() && population.get(verdict_like).is_none(), "{verdict_like}");
    }
}

#[test]
fn timing_puts_both_sides_on_one_row() {
    let world = skill_world();
    my_games(&world, 1, maxes_from(700, &[W, Q]), true);
    add_population(&world);

    let timing = order(&world, Scope::default())["timing"].take();
    let row = |id: i64| timing.as_array().unwrap().iter().find(|r| r["ability"]["ability_id"] == id).unwrap();

    assert_eq!(row(W)["you"]["maxed"], json!({"median_s": 700.0, "games": VERDICT_FLOOR}));
    assert_eq!(row(W)["population"]["maxed"], json!({"median_s": 900.0, "games": BASELINE_FLOOR}));
    assert_eq!(row(W)["you"]["unlocked"], json!({"median_s": 10.0, "games": VERDICT_FLOOR}));
    assert_eq!(row(R)["population"]["maxed"], json!({"median_s": null, "games": 0})); // unknown, never 0
    // In the order I max them, then the ones I never maxed.
    let ids: Vec<&Value> = timing.as_array().unwrap().iter().map(|r| &r["ability"]["ability_id"]).collect();
    assert_eq!(ids, [W, Q, E, R]);
}

/// Scenario 105.
#[test]
fn no_common_path_in_the_population() {
    let world = skill_world();
    let abilities = [Q, W, E, R];
    let pairs = abilities.iter().flat_map(|a| abilities.iter().filter(move |b| a != *b).map(move |b| [*a, *b]));
    for (first_match, pair) in (1000..).step_by(10).zip(pairs) {
        add_strangers(&world, first_match, 3, &Game { points: maxes(&pair), ..Default::default() });
    }
    let population = &order(&world, Scope::default())["population"];
    assert_eq!((&population["reason"], &population["has_common"]), (&json!(null), &json!(false)));
    assert_eq!(paths(population).iter().map(|p| &p["games"]).collect::<Vec<_>>(), [3, 3, 3]);
}

/// Scenario 106.
#[test]
fn games_with_a_tied_order_are_counted_apart() {
    let world = skill_world();
    add_population(&world);
    play(&world, Game { match_id: 1, player: 77, points: maxes(&[Q, W]), ..Default::default() });
    world.exec("UPDATE ability_events SET game_time_s = 600 WHERE match_id = 1 AND point_number > 4", []);
    let population = &order(&world, Scope::default())["population"];
    assert_eq!(
        (&population["games"], &population["qualifying"], &population["order_unknown"]),
        (&json!(BASELINE_FLOOR + 1), &json!(BASELINE_FLOOR), &json!(1))
    );
}

/// Scenario 107. Thirty more games by one of them don't add a player.
#[test]
fn a_thin_population_is_hidden() {
    let world = skill_world();
    let like = Game { points: maxes(&[Q, W, E]), ..Default::default() };
    add_strangers(&world, 1000, BASELINE_FLOOR - 1, &like);
    for match_id in 2000..2000 + BASELINE_FLOOR {
        play(&world, Game { match_id, player: 6000, points: maxes(&[Q, W]), ..Default::default() });
    }
    let out = order(&world, Scope::default());
    let population = &out["population"];
    assert_eq!(
        (&population["reason"], &population["players"], &population["floor"]),
        (&json!("too_few_players"), &json!(BASELINE_FLOOR - 1), &json!(BASELINE_FLOOR))
    );
    assert_eq!((&population["paths"], &population["has_common"]), (&json!([]), &json!(null)));
    assert_eq!(out["timing"], json!([]));
}

/// Scenario 108: badge 0 and NULL both mean no recorded rank.
#[test]
fn a_rank_range_without_ranked_matches_says_why() {
    let world = skill_world();
    let unranked = |badge| Game { badge, points: maxes(&[Q, W, E]), ..Default::default() };
    add_strangers(&world, 1000, BASELINE_FLOOR, &unranked(Some(0)));
    add_strangers(&world, 3000, 4, &unranked(None));
    play(&world, Game { match_id: 1, ..unranked(Some(0)) }); // mine is not one of the others

    let population = &order(&world, at_badges(50, 59))["population"];
    assert_eq!((&population["reason"], &population["players"]), (&json!("too_few_players"), &json!(0)));
    assert_eq!(population["unranked_games_left_out"], BASELINE_FLOOR + 4);
    assert_eq!(population["brackets"], json!([]));

    // A range from 0 keeps the badge-0 games, so only the NULL ones are left out.
    let low = &order(&world, at_badges(0, 59))["population"];
    assert_eq!(
        (&low["reason"], &low["ranked_games"], &low["unranked_games_left_out"]),
        (&json!(null), &json!(0), &json!(4))
    );
    assert_eq!(order(&world, Scope::default())["population"]["unranked_games_left_out"], 0);
}

fn compared_upward() -> Scope {
    Scope { compare_to: Some(CompareTo::BracketAbove), ..Default::default() }
}

/// Scenario 108: this account has no rank, so there is no bracket above it.
#[test]
fn no_bracket_to_compare_with_is_named() {
    let world = skill_world();
    add_population(&world);
    let population = &order(&world, compared_upward())["population"];
    assert_eq!((&population["reason"], &population["comparison_reason"]), (&json!("no_comparison"), &json!("no_rank")));
    assert_eq!(population["paths"], json!([]));
}

/// My rank is 55, so the bracket above is badges 60-69.
#[test]
fn comparing_upward_changes_only_the_population() {
    let world = skill_world();
    world.exec(
        "INSERT INTO account_rank_history(account_id, match_id, badge, recorded_at)
         VALUES (?, 9, 55, '2026-12-01T00:00:00+00:00')",
        [ME],
    );
    my_games(&world, 1, maxes(&[W, Q]), true);
    let strangers = |badge, maxed: &[i64]| Game { badge: Some(badge), points: maxes(maxed), ..Default::default() };
    add_strangers(&world, 1000, BASELINE_FLOOR, &strangers(65, &[Q, W, E]));
    add_strangers(&world, 3000, BASELINE_FLOOR, &strangers(55, &[E, R]));

    let out = order(&world, compared_upward());
    assert_eq!(out["path"]["qualifying"], VERDICT_FLOOR);
    assert_eq!(out["population"]["qualifying"], BASELINE_FLOOR);
    assert_eq!(names(&paths(&out["population"])[0]["abilities"]), ["Splatter", "Card Trick"]);
}

/// Scenario 109.
#[test]
fn too_few_games_of_my_own() {
    let world = skill_world();
    for (match_id, maxed) in [(1, vec![Q, W]), (2, vec![Q, W]), (3, vec![Q])] {
        play(&world, Game { match_id, points: maxes(&maxed), ..Default::default() });
    }
    add_population(&world);
    let out = order(&world, Scope::default());
    assert_eq!(
        out["path"],
        json!({"games": 3, "qualifying": 2, "too_short": 1, "order_unknown": 0,
               "floor": VERDICT_FLOOR, "games_needed": 3, "paths": []})
    );
    assert_eq!(paths(&out["population"]).len(), 1);
}

#[test]
fn the_population_shows_for_a_hero_i_have_no_ability_data_on() {
    let world = skill_world();
    add_population(&world);
    let out = order(&world, Scope::default());
    assert_eq!((&out["games"], &out["path"]["games_needed"]), (&json!(0), &json!(VERDICT_FLOOR)));
    assert_eq!(out["population"]["reason"], json!(null));
    assert!(!out["timing"].as_array().unwrap().is_empty());
}

/// Scenario 110.
#[test]
fn the_population_names_its_eras_and_ranks() {
    let world = skill_world();
    for (era, label, start) in [(OLD_ERA, "Old", "2026-01-01T00:00:00Z"), (NEW_ERA, "New", "2026-06-01T00:00:00Z")] {
        world.exec("INSERT INTO patch_eras(era_id, label, started_at) VALUES (?, ?, ?)", params![era, label, start]);
    }
    let strangers =
        |badge, era| Game { badge: Some(badge), era: Some(era), points: maxes(&[Q, W, E]), ..Default::default() };
    add_strangers(&world, 1000, BASELINE_FLOOR, &strangers(55, NEW_ERA));
    add_strangers(&world, 2000, 5, &strangers(0, NEW_ERA));
    add_strangers(&world, 3000, 7, &strangers(35, OLD_ERA));

    let population = &order(&world, Scope { era_ids: Some(vec![NEW_ERA]), ..Default::default() })["population"];
    assert_eq!(
        (&population["qualifying"], &population["ranked_games"]),
        (&json!(BASELINE_FLOOR + 5), &json!(BASELINE_FLOOR))
    );
    assert_eq!((&population["all_time"], &population["eras"][0]["label"]), (&json!(false), &json!("New")));
    assert_eq!(population["eras"].as_array().unwrap().len(), 1);
    // The games were played in June 2026, on the legacy ladder.
    assert_eq!(
        population["brackets"],
        json!([{"badge_min": 50, "badge_max": 59, "name": "Ritualist", "earlier_name": null, "renamed_at": null}])
    );

    let everything = &order(&world, Scope::default())["population"];
    assert_eq!(everything["all_time"], true);
    let brackets = everything["brackets"].as_array().unwrap();
    assert_eq!(brackets.iter().map(|b| &b["badge_min"]).collect::<Vec<_>>(), [30, 50]);
}

#[test]
fn the_population_keeps_to_the_mode() {
    let world = skill_world();
    add_population(&world);
    add_strangers(&world, 3000, 3, &Game { mode: "4", points: maxes(&[Q, W, E]), ..Default::default() });
    let brawl = Scope { game_mode: "4".into(), ..Default::default() };
    assert_eq!(order(&world, Scope::default())["population"]["games"], BASELINE_FLOOR);
    assert_eq!(order(&world, brawl)["population"]["games"], 3);
}

/// Scenario 111.
#[test]
fn the_split_is_unchanged_by_the_population() {
    let world = skill_world();
    my_games(&world, 1, maxes(&[Q, W]), true);
    my_games(&world, 50, maxes(&[W, Q]), false);
    let before = order(&world, Scope::default())["split"].take();
    add_population(&world);
    let after = order(&world, Scope::default())["split"].take();
    assert_eq!(before, after);
    let mut fields: Vec<&String> = after["wins"].as_object().unwrap().keys().collect();
    fields.sort();
    assert_eq!(fields, ["first_maxed", "games", "opening"]);
}

#[test]
fn with_no_account_there_is_nothing_to_compare() {
    let out = order(&World::empty(), Scope::default());
    assert_eq!((&out["games"], &out["population"], &out["timing"]), (&json!(0), &json!(null), &json!([])));
    assert_eq!(
        out["path"],
        json!({"games": 0, "qualifying": 0, "too_short": 0, "order_unknown": 0,
               "floor": VERDICT_FLOOR, "games_needed": VERDICT_FLOOR, "paths": []})
    );
}
