//! The item page: scenarios 68-78 and 80-82 in docs/presentation-spec.md.

use rusqlite::params;
use serde_json::{Value, json};

use crate::world::{ERA2, HERO_ME, IT_WATCH, IT_WEAK, JUNE, ME, World, json as to_json};
use api::scope::{CompareTo, DateWindow, Scope};
use api::service::{item_page, items};
use stats::num::round_to;
use stats::{BASELINE_FLOOR, Z_CLEAR, wilson_interval};

const POPULAR: i64 = 500;
const STATS_ONLY: i64 = 501;
const LEGACY: i64 = 502;
const COMPONENT: i64 = 503;
// Heroes the seeded world already names.
const HAZE: i64 = 17;
const LASH: i64 = 20;
const BEBOP: i64 = 15;

fn details() -> Value {
    json!([{"type": "active", "text": ["Become immune."], "stats": [{"label": "Duration", "value": "4.5s"}]}])
}

fn stats_only_details() -> Value {
    json!([{"type": "innate", "text": [], "stats": [{"label": "Ammo", "value": "+30%"}]}])
}

/// The seeded world with reference data for four items and every era fetched.
fn item_world() -> World {
    let world = World::seeded();
    // The seeded one-bracket (0-116) item rows would sit beside the decade brackets.
    world.exec("DELETE FROM baseline_hero_item_stats WHERE badge_min = 0", []);
    world.exec("DELETE FROM baseline_hero_totals", []);
    let items = [
        (POPULAR, "Extra Spirit", 1, 800, 0, 0, Some(details())),
        (STATS_ONLY, "Colossus", 5, 9999, 1, 0, Some(stats_only_details())),
        (LEGACY, "Spirit Armor", 2, 1600, 0, 1, Some(details())),
        (COMPONENT, "Extra Regen", 1, 800, 0, 0, None),
    ];
    for (id, name, tier, cost, active, disabled, details) in items {
        world.exec(
            "INSERT INTO items(item_id, name, tier, slot_type, cost, is_active, is_disabled, details_json, fetched_at)
             VALUES (?, ?, ?, 'spirit', ?, ?, ?, ?, 't')",
            params![id, name, tier, cost, active, disabled, details.map(|d| d.to_string())],
        );
    }
    world.exec("INSERT INTO item_components VALUES (?, ?)", [POPULAR, COMPONENT]);
    for era in [0, 1, 2] {
        world.exec("INSERT INTO baseline_refresh_state VALUES (?, 't')", [era]);
    }
    world
}

/// One bracket's hero total and, with buyers, its item row.
struct Row {
    hero: i64,
    badge: i64,
    games: Option<i64>,
    buyers: Option<i64>,
    item: i64,
    era: i64,
    buy_s: f64,
}

impl Default for Row {
    fn default() -> Self {
        Row { hero: HAZE, badge: 50, games: None, buyers: None, item: POPULAR, era: 0, buy_s: 300.0 }
    }
}

/// `hero`'s games and buyers of POPULAR in the 50-59 bracket.
fn row(hero: i64, games: i64, buyers: i64) -> Row {
    Row { hero, games: Some(games), buyers: Some(buyers), ..Default::default() }
}

fn seed(world: &World, r: Row) {
    if let Some(games) = r.games {
        world.exec(
            "INSERT INTO baseline_hero_totals VALUES (1, ?, ?, ?, ?, 0, ?, 't')",
            [r.hero, r.era, r.badge, r.badge + 9, games],
        );
    }
    if let Some(buyers) = r.buyers {
        world.exec(
            "INSERT INTO baseline_hero_item_stats(snapshot_id, hero_id, item_id, era_id, badge_min, badge_max,
                                                  wins, matches, avg_purchase_s, fetched_at)
             VALUES (1, ?, ?, ?, ?, ?, 0, ?, ?, 't')",
            params![r.hero, r.item, r.era, r.badge, r.badge + 9, buyers, r.buy_s],
        );
    }
}

/// The page as someone without an account sees it, unless the scope names one.
fn page_of(world: &World, item: i64, scope: Scope) -> Value {
    to_json(item_page::item_page(&world.ctx(), &scope.snapped(), item).unwrap().expect("a known item"))
}

fn population(world: &World, scope: Scope) -> Value {
    page_of(world, POPULAR, scope)["population"].clone()
}

fn use_of(world: &World, item: i64, scope: Scope) -> Value {
    to_json(item_page::item_use(&world.ctx(), &scope.snapped(), item).unwrap().expect("a known item"))
}

fn at_badges(badge_min: i64, badge_max: i64) -> Scope {
    Scope { badge_min, badge_max, ..Default::default() }
}

fn in_eras(era_ids: &[i64]) -> Scope {
    Scope { era_ids: Some(era_ids.to_vec()), ..Default::default() }
}

/// The given fields of every entry in a JSON list, each entry as one JSON array.
fn pick(list: &Value, fields: &[&str]) -> Value {
    let entries = list.as_array().expect("a list").iter();
    entries.map(|entry| fields.iter().map(|field| entry[field].clone()).collect::<Value>()).collect()
}

// ── Scenario 68: a popular item ──────────────────────────────────────────────

#[test]
fn a_popular_item_ranks_heroes_and_prints_its_coverage() {
    let world = item_world();
    seed(&world, row(HAZE, 1000, 400));
    seed(&world, Row { buy_s: 200.0, ..row(LASH, 1000, 900) });
    seed(&world, Row { badge: 60, buy_s: 600.0, ..row(HAZE, 1000, 800) });
    seed(&world, Row { badge: 60, buy_s: 200.0, ..row(LASH, 1000, 300) });

    let population = population(&world, Scope::default());

    assert_eq!((&population["reason"], &population["floor"]), (&json!(null), &json!(BASELINE_FLOOR)));
    assert_eq!(
        pick(&population["heroes"], &["hero_name", "buy_rate", "buyers", "games", "rank_status"]),
        json!([["Haze", 0.6, 1200, 2000, "ranked"], ["Lash", 0.6, 1200, 2000, "ranked"]])
    );
    // Weighted by buyers: (400 * 300 + 800 * 600) / 1200.
    assert_eq!(population["heroes"][0]["avg_purchase_s"], 500.0);
    // This world has no seasonal ranks, so the brackets have no names.
    let unnamed = |badge_min: i64| {
        json!({"badge_min": badge_min, "badge_max": badge_min + 9,
               "name": null, "earlier_name": null, "renamed_at": null})
    };
    assert_eq!(
        population["coverage"],
        json!({
            "all_time": true, "games_used": 4000, "games_in_scope": 4000, "share": 1.0,
            "eras": [{"era_id": null, "label": null, "started_at": null, "ended_at": null,
                      "used": [unnamed(50), unnamed(60)], "missing": []}],
        })
    );
}

#[test]
fn brackets_carry_the_rank_selectors_names() {
    let world = item_world();
    world.exec("INSERT INTO ranks(rank_system, tier, name, fetched_at) VALUES ('seasonal', 5, 'Mystic', 't')", []);
    seed(&world, row(HAZE, 1000, 400));
    let population = population(&world, Scope::default());
    assert_eq!(population["coverage"]["eras"][0]["used"][0]["name"], "Mystic");
}

#[test]
fn heroes_are_ranked_by_rate_and_then_games() {
    let world = item_world();
    seed(&world, row(HAZE, 100, 50));
    seed(&world, row(LASH, 1000, 500));
    seed(&world, row(BEBOP, 100, 90));
    let population = population(&world, Scope::default());
    assert_eq!(pick(&population["heroes"], &["hero_id"]), json!([[BEBOP], [LASH], [HAZE]]));
}

#[test]
fn coverage_names_each_selected_era() {
    let world = item_world();
    seed(&world, Row { era: 1, ..row(HAZE, 100, 50) });
    seed(&world, Row { era: ERA2, badge: 60, ..row(HAZE, 300, 30) });
    seed(&world, row(HAZE, 9999, 9999)); // all-time rows stay out of an era scope

    let population = population(&world, in_eras(&[1, 2]));

    assert_eq!(population["heroes"][0]["games"], 400);
    assert_eq!(population["coverage"]["all_time"], false);
    let eras = &population["coverage"]["eras"];
    assert_eq!(pick(eras, &["label"]), json!([["E1"], ["E2"]]));
    assert_eq!(pick(&eras[0]["used"], &["badge_min"]), json!([[50]]));
    assert_eq!(pick(&eras[1]["used"], &["badge_min"]), json!([[60]]));
}

#[test]
fn a_rank_range_narrows_the_population() {
    let world = item_world();
    seed(&world, row(HAZE, 100, 50));
    seed(&world, Row { badge: 60, ..row(HAZE, 300, 30) });
    let population = population(&world, at_badges(60, 69));
    assert_eq!(population["heroes"][0]["games"], 300);
    assert_eq!(population["coverage"]["games_in_scope"], 300);
}

// ── Scenarios 69, 70, 80: the reference section ──────────────────────────────

#[test]
fn reference_fields_and_components() {
    let item = &page_of(&item_world(), POPULAR, Scope::default())["item"];
    assert_eq!(
        *item,
        json!({
            "item_id": POPULAR, "name": "Extra Spirit", "image_url": null, "tier": 1, "slot_type": "spirit",
            "cost": 800, "is_active": false, "is_disabled": false, "details": details(),
            "components": [{"item_id": COMPONENT, "name": "Extra Regen", "image_url": null}],
        })
    );
}

#[test]
fn an_item_without_text_has_stats_and_no_placeholder_cost() {
    let item = &page_of(&item_world(), STATS_ONLY, Scope::default())["item"];
    assert_eq!(item["details"], stats_only_details());
    assert_eq!((&item["cost"], &item["is_active"]), (&json!(null), &json!(true)));
}

#[test]
fn an_item_whose_reference_fields_are_not_loaded_yet() {
    let item = &page_of(&item_world(), IT_WEAK, Scope::default())["item"];
    for unknown in ["cost", "is_active", "is_disabled"] {
        assert_eq!(item[unknown], json!(null), "{unknown}");
    }
    assert_eq!((&item["details"], &item["components"]), (&json!([]), &json!([])));
}

#[test]
fn a_disabled_item_without_population_rows() {
    let world = item_world();
    seed(&world, row(HAZE, 1000, 400)); // the bracket works, for another item
    for match_id in [4000, 4001] {
        world.exec(
            "INSERT INTO match_item_purchases(match_id, player_slot, account_id, item_id, purchase_time_s, sold_time_s)
             VALUES (?, 1, ?, ?, 600, 0)",
            [match_id, ME, LEGACY],
        );
    }

    let body = page_of(&world, LEGACY, Scope::default());

    assert_eq!(body["item"]["is_disabled"], true);
    assert_eq!(body["population"]["reason"], "no_purchases");
    assert_eq!(body["population"]["heroes"], json!([]));
    assert_eq!(body["population"]["coverage"]["games_used"], 1000);
    assert_eq!(use_of(&world, LEGACY, Scope::default())["buyers"], 2);
}

/// The HTTP layer turns None into a 404. With an empty database every item is unknown.
#[test]
fn an_unknown_item_is_none() {
    for (world, item) in [(item_world(), 99_999), (World::empty(), 1)] {
        assert!(item_page::item_page(&world.ctx(), &Scope::default(), item).unwrap().is_none());
        assert!(item_page::item_use(&world.ctx(), &Scope::default(), item).unwrap().is_none());
    }
}

// ── Scenario 71: heroes that can't be ranked ─────────────────────────────────

#[test]
fn heroes_below_a_floor_come_last_without_a_rate() {
    let world = item_world();
    seed(&world, row(HAZE, BASELINE_FLOOR, 20));
    seed(&world, row(LASH, BASELINE_FLOOR - 1, 25));
    seed(&world, Row { hero: BEBOP, games: Some(500), ..Default::default() });

    let population = population(&world, Scope::default());

    assert_eq!(
        pick(&population["heroes"], &["hero_id", "rank_status", "buy_rate", "buyers"]),
        json!([
            [HAZE, "ranked", 0.6667, 20],
            [BEBOP, "few_purchases", null, null], // unknown, not zero
            [LASH, "too_few_games", null, 25],
        ])
    );
}

// ── Scenario 72: missing brackets ────────────────────────────────────────────

fn missing(population: &Value) -> Value {
    pick(&population["coverage"]["eras"][0]["missing"], &["badge_min", "reason"])
}

fn fail_item_call(world: &World, badge_min: i64) {
    world.exec("INSERT INTO baseline_fetch_failures VALUES (0, 'item-stats', ?, 0, 1, 't')", [badge_min]);
}

#[test]
fn a_missing_bracket_counts_on_neither_side_and_is_named() {
    let world = item_world();
    seed(&world, row(HAZE, 1000, 400));
    seed(&world, Row { badge: 60, games: Some(3000), ..Default::default() });
    fail_item_call(&world, 60);
    seed(&world, Row { badge: 70, buyers: Some(300), ..Default::default() }); // no hero total

    let population = population(&world, Scope::default());

    assert_eq!(pick(&population["heroes"], &["games", "buyers"]), json!([[1000, 400]]));
    assert_eq!(missing(&population), json!([[60, "fetch_failed"], [70, "not_reported"]]));
    let coverage = &population["coverage"];
    assert_eq!(
        (&coverage["games_used"], &coverage["games_in_scope"], &coverage["share"]),
        (&json!(1000), &json!(4000), &json!(0.25))
    );
}

#[test]
fn unranked_games_are_never_a_failed_fetch() {
    let world = item_world();
    seed(&world, row(HAZE, 1000, 400));
    seed(&world, Row { badge: 0, games: Some(9000), ..Default::default() });
    fail_item_call(&world, 0);
    assert_eq!(missing(&population(&world, Scope::default())), json!([[0, "not_reported"]]));
}

/// In neither baseline table: only the failure record tells us it exists.
#[test]
fn a_bracket_missing_on_both_sides() {
    let world = item_world();
    seed(&world, row(HAZE, 1000, 400));
    fail_item_call(&world, 60);
    assert_eq!(missing(&population(&world, Scope::default())), json!([[60, "fetch_failed"]]));
}

/// The hero-stats call covers every bracket, so its failure is recorded once, at badge 0.
#[test]
fn a_failed_hero_total_call_explains_every_bracket() {
    let world = item_world();
    seed(&world, Row { buyers: Some(300), ..Default::default() });
    world.exec("INSERT INTO baseline_fetch_failures VALUES (0, 'hero-stats', 0, 0, 1, 't')", []);
    let population = population(&world, at_badges(50, 69));
    assert_eq!(missing(&population), json!([[50, "fetch_failed"], [60, "fetch_failed"]]));
}

#[test]
fn an_era_never_fetched() {
    let world = item_world();
    world.exec("DELETE FROM baseline_refresh_state WHERE era_id = ?", [ERA2]);
    let population = population(&world, Scope { era_ids: Some(vec![ERA2]), ..at_badges(50, 69) });
    assert_eq!(population["reason"], "no_baseline");
    assert_eq!(missing(&population), json!([[50, "not_fetched"], [60, "not_fetched"]]));
    assert_eq!(population["coverage"]["share"], json!(null));
}

// ── Scenarios 73, 74: Your use ───────────────────────────────────────────────

#[test]
fn an_item_i_never_bought() {
    let body = use_of(&item_world(), POPULAR, Scope::default());
    let games = body["games"].as_i64().unwrap();
    let (low, high) = wilson_interval(0, games, Z_CLEAR);
    assert!(games > 0);
    assert_eq!((&body["buyers"], &body["buy_rate"]), (&json!(0), &json!(0.0)));
    assert_eq!((&body["ci_low"], &body["ci_high"]), (&json!(round_to(low, 4)), &json!(round_to(high, 4))));
    assert_eq!(pick(&body["heroes"], &["item", "hero_games"]), json!([[null, games]]));
}

#[test]
fn a_use_row_equals_the_items_table_row() {
    let world = item_world();
    seed(&world, Row { item: IT_WEAK, buy_s: 540.0, ..row(HERO_ME, 1000, 500) });
    let body = use_of(&world, IT_WEAK, Scope::default());
    let hero = &body["heroes"][0];
    let table = items::items(&world.ctx(), &Scope::default(), HERO_ME).unwrap();
    let table_row = to_json(table.iter().find(|row| row.item_id == IT_WEAK).unwrap());

    assert_eq!(body["heroes"].as_array().unwrap().len(), 1);
    assert_eq!(hero["item"], table_row);
    assert_eq!(table_row["purchase_timing_delta_s"], 60.0);
    let (low, high) = wilson_interval(30, hero["hero_games"].as_i64().unwrap(), Z_CLEAR);
    assert_eq!(
        (&hero["buyers"], &hero["ci_low"], &hero["ci_high"]),
        (&json!(30), &json!(round_to(low, 4)), &json!(round_to(high, 4)))
    );
    assert_eq!((&hero["population_buy_rate"], &hero["population_games"]), (&json!(0.5), &json!(1000)));
}

#[test]
fn unanalyzed_games_are_not_counted_as_games_without_the_item() {
    let world = item_world();
    let before = use_of(&world, IT_WEAK, Scope::default())["games"].clone();
    world.exec(
        "INSERT INTO account_match_summaries(account_id, match_id, hero_id, start_time, duration_s, game_mode, won,
                                             fetched_at)
         VALUES (?, 9999, ?, ?, 1800, '1', 1, ?)",
        params![ME, HERO_ME, JUNE, JUNE],
    );
    // The summary is one of my games everywhere else.
    let known = world.db.count("SELECT COUNT(*) FROM v_account_matches WHERE account_id = 1 AND hero_id = 7");
    assert_eq!(json!(known - 1), before);
    assert_eq!(use_of(&world, IT_WEAK, Scope::default())["games"], before);
}

#[test]
fn the_population_rate_is_null_when_the_hero_is_not_ranked() {
    let world = item_world();
    seed(&world, Row { item: IT_WEAK, ..row(HERO_ME, BASELINE_FLOOR - 1, 25) });
    let body = use_of(&world, IT_WEAK, Scope::default());
    assert_eq!(
        pick(&body["heroes"], &["population_buy_rate", "population_games"]),
        json!([[null, BASELINE_FLOOR - 1]])
    );
}

#[test]
fn use_follows_the_personal_scope() {
    let world = item_world();
    assert_eq!(use_of(&world, IT_WATCH, Scope::default())["games"], 49);
    assert_eq!(use_of(&world, IT_WATCH, at_badges(20, 29))["games"], 4);
}

#[test]
fn use_heroes_are_ordered_by_games() {
    let world = item_world();
    world.exec("UPDATE match_players SET hero_id = ? WHERE account_id = ? AND match_id IN (1000, 1001)", [BEBOP, ME]);
    let body = use_of(&world, IT_WEAK, Scope::default());
    assert_eq!(pick(&body["heroes"], &["hero_id"]), json!([[HERO_ME], [BEBOP]]));
}

// ── Scenarios 75, 77: no account ─────────────────────────────────────────────

#[test]
fn a_missing_account_never_falls_back_to_the_default_one() {
    let world = item_world();
    seed(&world, row(HAZE, 1000, 400));
    seed(&world, Row { badge: 60, ..row(HAZE, 1000, 100) });
    // Looking up the default account would now fail the request.
    world.exec("DROP TABLE user_accounts", []);

    let mut plain = population(&world, Scope::default());
    let mut relative = population(
        &world,
        Scope {
            compare_to: Some(CompareTo::BracketAbove),
            date_window: Some(DateWindow::SinceReturn),
            ..Default::default()
        },
    );

    assert_eq!(relative["not_applied"].take(), json!(["since-return", "bracket-above"]));
    assert_eq!(plain["not_applied"].take(), json!([]));
    assert_eq!(relative, plain);
}

fn last_30_days() -> Scope {
    Scope { date_window: Some(DateWindow::Last30Days), ..Default::default() }
}

#[test]
fn a_fixed_window_applies_without_an_account() {
    let world = item_world();
    seed(&world, row(HAZE, 1000, 400));
    seed(&world, Row { era: ERA2, ..row(HAZE, 100, 90) });
    let population = population(&world, last_30_days());
    assert_eq!(population["not_applied"], json!([]));
    assert_eq!(pick(&population["coverage"]["eras"], &["label"]), json!([["E2"]]));
}

#[test]
fn no_overlap_between_eras_and_dates() {
    let population = population(&item_world(), Scope { era_ids: Some(vec![1]), ..last_30_days() });
    assert_eq!((&population["reason"], &population["coverage"]), (&json!("no_eras"), &json!(null)));
}

fn compared_upward() -> Scope {
    Scope { account_id: Some(ME), compare_to: Some(CompareTo::BracketAbove), ..Default::default() }
}

#[test]
fn an_account_with_no_rank_keeps_the_no_comparison_rule() {
    let world = item_world();
    seed(&world, row(HAZE, 1000, 400));
    let population = population(&world, compared_upward());
    assert_eq!(
        (&population["reason"], &population["comparison_reason"], &population["heroes"]),
        (&json!("no_comparison"), &json!("no_rank"), &json!([]))
    );
}

#[test]
fn the_bracket_above_moves_the_population() {
    let world = item_world();
    seed(&world, row(HAZE, 1000, 400));
    seed(&world, Row { badge: 60, ..row(HAZE, 1000, 100) });
    world.exec(
        "INSERT INTO account_rank_history(account_id, match_id, badge, recorded_at)
         VALUES (?, 1000, 56, '2026-12-01T00:00:00+00:00')",
        [ME],
    );
    let population = population(&world, compared_upward());
    assert_eq!(population["heroes"][0]["buy_rate"], 0.1);
}

// ── Scenario 78: Street Brawl ────────────────────────────────────────────────

#[test]
fn street_brawl_has_reference_only() {
    let world = item_world();
    seed(&world, row(HAZE, 1000, 400));
    let brawl = Scope { game_mode: "4".into(), ..Default::default() };
    let body = page_of(&world, POPULAR, brawl.clone());
    assert_eq!(body["item"]["name"], "Extra Spirit");
    assert_eq!((&body["population"]["reason"], &body["population"]["heroes"]), (&json!("street_brawl"), &json!([])));
    let personal = use_of(&world, POPULAR, brawl);
    assert_eq!((&personal["reason"], &personal["heroes"]), (&json!("street_brawl"), &json!([])));
}

// ── Scenarios 81-82: the item list ───────────────────────────────────────────

#[test]
fn the_item_list_has_every_named_item_by_tier_then_name() {
    let world = item_world();
    for (id, name, disabled) in [(510, "upgrade_yule_log", Some(0)), (511, "Upgrade Kit", None)] {
        world.exec(
            "INSERT INTO items(item_id, name, tier, slot_type, is_disabled, fetched_at)
             VALUES (?, ?, 1, 'spirit', ?, 't')",
            params![id, name, disabled],
        );
    }

    let mut list = items::item_list(&world.ctx()).unwrap();
    list.retain(|item| item.tier.is_some()); // the seeded world's own items have none
    let list = to_json(list);

    assert_eq!(
        pick(&list, &["name", "is_disabled"]),
        json!([
            ["Extra Regen", false],
            ["Extra Spirit", false],
            ["Upgrade Kit", null],
            ["Spirit Armor", true],
            ["Colossus", false],
        ])
    );
    assert_eq!(
        list[1],
        json!({"item_id": POPULAR, "name": "Extra Spirit", "image_url": null, "tier": 1,
               "slot_type": "spirit", "is_disabled": false})
    );
}
