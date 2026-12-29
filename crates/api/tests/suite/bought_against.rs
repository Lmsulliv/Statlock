//! Who an item is bought against, and the notes: scenarios 84-91 and 94 in
//! docs/presentation-spec.md.

use rand::rngs::StdRng;
use rand::seq::IndexedRandom;
use rand::{RngExt, SeedableRng};
use rusqlite::params;
use serde_json::{Value, json};

use crate::world::{ERA1, ERA2, JUNE, MAY, ME, World, json as to_json};
use api::item_notes::parse_notes;
use api::queries::items::bought_against_population;
use api::scope::{CompareTo, DateWindow, Scope};
use api::service::item_page::{cached_bought_against, item_page};
use stats::BASELINE_FLOOR;
use tracker::config::Config;
use tracker::testing::{load_fixture, repo_root};

/// ITEM can depend on the enemy; everybody always buys PLAIN.
const ITEM: i64 = 700;
const PLAIN: i64 = 701;
/// The enemy hero that can matter.
const FOE: i64 = 200;
const HERO_COUNT: i64 = 16;
const E1_START: &str = "2020-01-01T00:00:00+00:00";
const E2_START: &str = "2026-06-01T00:00:00+00:00";

/// The seeded world with its 1v1 matches replaced by random 6v6 ones.
struct Matches {
    world: World,
    rng: StdRng,
    next_id: i64,
}

/// How a batch of matches is drawn.
#[derive(Clone, Copy)]
struct Batch {
    /// Chance of buying ITEM when facing FOE, and when not.
    against_foe: f64,
    otherwise: f64,
    badges: (Option<i64>, Option<i64>),
    era: i64,
    mode: &'static str,
    /// Whether FOE plays in every match or in none; None leaves it to chance.
    foe: Option<bool>,
}

const BATCH: Batch =
    Batch { against_foe: 0.3, otherwise: 0.3, badges: (Some(50), Some(50)), era: ERA2, mode: "1", foe: None };
const UNRANKED: Batch = Batch { badges: (Some(0), Some(0)), ..BATCH };

impl Matches {
    fn new() -> Self {
        let mut world = World::seeded();
        for table in ["match_item_purchases", "match_players", "matches"] {
            world.exec(&format!("DELETE FROM {table}"), []);
        }
        for hero in FOE..FOE + HERO_COUNT {
            world.exec(
                "INSERT INTO heroes(hero_id, name, fetched_at) VALUES (?, ?, 't')",
                params![hero, format!("Hero {hero}")],
            );
        }
        for (item, name) in [(ITEM, "Test Item"), (PLAIN, "Plain Item")] {
            world.exec("INSERT INTO items(item_id, name, fetched_at) VALUES (?, ?, 't')", params![item, name]);
        }
        world.config.item_notes_path = world.db.path.with_file_name("item_notes.json");
        Matches { world, rng: StdRng::seed_from_u64(7), next_id: 10_000 }
    }

    fn add(&mut self, matches: usize, batch: Batch) {
        // One transaction for the batch: a commit per row would take seconds.
        self.world.exec("BEGIN", []);
        for _ in 0..matches {
            self.add_one(batch);
        }
        self.world.exec("COMMIT", []);
    }

    /// Twelve heroes; the first six are team 0.
    fn draw_heroes(&mut self, foe: Option<bool>) -> Vec<i64> {
        let others: Vec<i64> = (FOE + 1..FOE + HERO_COUNT).collect();
        let everyone: Vec<i64> = (FOE..FOE + HERO_COUNT).collect();
        let mut draw = |pool: &[i64], n| pool.sample(&mut self.rng, n).copied().collect::<Vec<i64>>();
        match foe {
            None => draw(&everyone, 12),
            Some(false) => draw(&others, 12),
            Some(true) => [draw(&others, 11), vec![FOE]].concat(),
        }
    }

    fn add_one(&mut self, batch: Batch) {
        let match_id = self.next_id;
        self.next_id += 1;
        let heroes = self.draw_heroes(batch.foe);
        self.world.exec(
            "INSERT INTO matches(match_id, start_time, duration_s, game_mode, winning_team, era_id,
                                 average_badge_team0, average_badge_team1, raw_json, ingested_at)
             VALUES (?, ?, 1800, ?, 0, ?, ?, ?, '{}', 't')",
            params![
                match_id,
                if batch.era == ERA2 { JUNE } else { MAY },
                batch.mode,
                batch.era,
                batch.badges.0,
                batch.badges.1
            ],
        );
        for (slot, hero) in (0i64..).zip(&heroes) {
            let team = slot / 6;
            let enemies = if team == 0 { &heroes[6..] } else { &heroes[..6] };
            let account = if slot == 0 { ME } else { 500 + slot };
            self.world.exec(
                "INSERT INTO match_players(match_id, player_slot, account_id, hero_id, team, won)
                 VALUES (?, ?, ?, ?, ?, ?)",
                params![match_id, slot, account, hero, team, team == 0],
            );
            let rate = if enemies.contains(&FOE) { batch.against_foe } else { batch.otherwise };
            let buys_item = self.rng.random_bool(rate);
            for item in [Some(PLAIN), buys_item.then_some(ITEM)].into_iter().flatten() {
                self.world.exec(
                    "INSERT INTO match_item_purchases(match_id, player_slot, account_id, item_id, purchase_time_s)
                     VALUES (?, ?, ?, ?, 600)",
                    params![match_id, slot, account, item],
                );
            }
        }
    }

    fn page(&self, scope: Scope) -> Value {
        to_json(item_page(&self.world.ctx(), &scope.snapped(), ITEM).unwrap().expect("a known item"))
    }

    fn against(&self, scope: Scope) -> Value {
        self.page(scope)["bought_against"].clone()
    }

    fn write_notes(&self, notes: Value) {
        std::fs::write(&self.world.config.item_notes_path, notes.to_string()).unwrap();
    }

    fn notes(&self) -> Value {
        self.page(Scope::default())["notes"].clone()
    }
}

fn at_badges(badge_min: i64, badge_max: i64) -> Scope {
    Scope { badge_min, badge_max, ..Default::default() }
}

fn listed(body: &Value) -> Vec<i64> {
    body["heroes"].as_array().unwrap().iter().map(|hero| hero["hero_id"].as_i64().unwrap()).collect()
}

// ── Scenario 84: a clear relationship ────────────────────────────────────────

#[test]
fn a_clear_relationship_is_listed_with_its_samples() {
    let mut matches = Matches::new();
    matches.add(150, Batch { against_foe: 0.6, otherwise: 0.1, ..BATCH });
    let body = matches.against(Scope::default());

    assert_eq!((&body["reason"], &body["floor"]), (&json!(null), &json!(BASELINE_FLOOR)));
    assert_eq!(listed(&body), [FOE]);
    let row = &body["heroes"][0];
    assert_eq!((&row["hero_name"], &row["hero_image_url"]), (&json!("Hero 200"), &json!(null)));
    let number = |value: &Value| value.as_f64().unwrap();
    assert!(0.0 < number(&row["ci_low"]));
    assert!(number(&row["ci_low"]) < number(&row["difference"]));
    assert!(number(&row["difference"]) < number(&row["ci_high"]));
    let count = |side: &str, field: &str| row[side][field].as_i64().unwrap();
    assert_eq!(count("facing", "players"), 6 * count("facing", "matches"));
    assert!(0 < count("facing", "buyers") && count("facing", "buyers") < count("facing", "players"));
    assert!(count("not_facing", "matches") >= BASELINE_FLOOR);
    // Two items clear the floor, and both items' pairs are corrected for.
    assert_eq!((&body["heroes_tested"], &body["pairs_tested"]), (&json!(16), &json!(32)));
}

// ── Scenario 85: no relationship ─────────────────────────────────────────────

#[test]
fn no_relationship_lists_nothing() {
    let mut matches = Matches::new();
    matches.add(150, BATCH);
    let body = matches.against(Scope::default());
    assert_eq!((&body["reason"], &body["heroes"]), (&json!("none_found"), &json!([])));
}

/// Before E2 there is no FOE and nobody buys the item; in E2 there are both. The buyer's
/// hero alone can't explain that away, the era can.
#[test]
fn items_and_heroes_that_arrive_together_are_not_related() {
    let mut matches = Matches::new();
    matches.add(100, Batch { era: ERA1, foe: Some(false), against_foe: 0.0, otherwise: 0.0, ..BATCH });
    matches.add(100, Batch { era: ERA2, foe: Some(true), against_foe: 0.5, otherwise: 0.5, ..BATCH });
    assert_eq!(listed(&matches.against(Scope::default())), [0; 0]);
}

// ── Scenario 86: below the floor ─────────────────────────────────────────────

#[test]
fn a_pair_below_the_floor_is_not_shown() {
    let always_against_foe = Batch { foe: Some(true), against_foe: 1.0, otherwise: 0.0, ..BATCH };
    let mut matches = Matches::new();
    matches.add(BASELINE_FLOOR as usize - 1, always_against_foe);
    matches.add(150, Batch { foe: Some(false), against_foe: 0.0, otherwise: 0.1, ..BATCH });
    let body = matches.against(Scope::default());
    assert_eq!((listed(&body), &body["heroes_tested"]), (vec![], &json!(15)));

    matches.add(1, always_against_foe);
    assert_eq!(listed(&matches.against(Scope::default())), [FOE]);
}

#[test]
fn a_rarely_bought_item_says_so() {
    let mut matches = Matches::new();
    matches.add(60, Batch { against_foe: 0.02, otherwise: 0.02, ..BATCH });
    let body = matches.against(Scope::default());
    assert_eq!((&body["reason"], &body["heroes"]), (&json!("too_few_purchases"), &json!([])));
    let purchases = body["purchases"].as_i64().unwrap();
    assert!(0 < purchases && purchases < BASELINE_FLOOR);
}

// ── Scenario 87: the population ──────────────────────────────────────────────

#[test]
fn the_population_is_the_local_matches_and_names_its_scope() {
    let mut matches = Matches::new();
    matches.add(40, BATCH);
    matches.add(35, Batch { era: ERA1, ..BATCH });
    matches.add(50, Batch { mode: "4", ..BATCH }); // Street Brawl never mixes in
    let body = matches.against(Scope::default());
    assert_eq!((&body["matches"], &body["all_time"]), (&json!(75), &json!(true)));
    assert_eq!((&body["eras"], &body["brackets"]), (&json!([]), &json!(null)));

    let body = matches.against(Scope { era_ids: Some(vec![ERA2]), ..at_badges(50, 69) });
    assert_eq!((&body["matches"], &body["all_time"]), (&json!(40), &json!(false)));
    assert_eq!(body["eras"], json!([{"era_id": ERA2, "label": "E2", "started_at": E2_START, "ended_at": null}]));
    let brackets = body["brackets"].as_array().unwrap();
    let ranges: Vec<_> = brackets.iter().map(|b| (b["badge_min"].clone(), b["badge_max"].clone())).collect();
    assert_eq!(ranges, [(json!(50), json!(59)), (json!(60), json!(69))]);
}

/// The scoped player's own rows count: this is not a comparison with them.
#[test]
fn same_answer_with_and_without_an_account() {
    let mut matches = Matches::new();
    matches.add(60, BATCH);
    let mine = Scope { account_id: Some(ME), ..Default::default() };
    assert_eq!(matches.against(mine), matches.against(Scope::default()));
}

/// Team 0 is in range and team 1 is not: only team 0 buys, but its enemies count.
#[test]
fn a_rank_range_follows_the_buyers_team_and_keeps_the_enemy_lineup() {
    let mut matches = Matches::new();
    matches.add(150, Batch { badges: (Some(50), Some(80)), against_foe: 0.7, otherwise: 0.1, ..BATCH });
    let body = matches.against(at_badges(50, 59));
    assert_eq!(body["matches"], 150);
    assert_eq!(listed(&body), [FOE]);
    let players = |side: &str| body["heroes"][0][side]["players"].as_i64().unwrap();
    assert!(players("facing") + players("not_facing") <= 6 * 150);
}

/// Counting them as "didn't buy" would lower the rate on whichever side they are.
#[test]
fn players_with_no_recorded_purchase_are_unknown() {
    let mut matches = Matches::new();
    matches.add(20, BATCH);
    matches.world.exec("DELETE FROM match_item_purchases WHERE player_slot = 3", []);
    let population = bought_against_population(&matches.world.db, &Scope::default(), ITEM).unwrap();
    assert_eq!(population.games.len(), 20 * 11);
    // They are still someone the other team faced.
    assert!(population.games.iter().all(|game| game.enemy_heroes.len() == 6));
}

// ── Scenario 88: the rank range ──────────────────────────────────────────────

#[test]
fn a_rank_range_that_drops_recent_matches_says_how_many() {
    let mut matches = Matches::new();
    matches.add(10, BATCH);
    matches.add(80, UNRANKED);
    matches.add(5, Batch { badges: (None, None), ..BATCH });
    let counts = |scope: Scope| {
        let body = matches.against(scope);
        (body["matches"].as_i64().unwrap(), body["unranked_matches_left_out"].as_i64().unwrap())
    };
    assert_eq!(matches.against(at_badges(50, 59))["reason"], "too_few_matches");
    assert_eq!(counts(at_badges(50, 59)), (10, 85));
    // All ranks leaves nothing out, and a range from the bottom keeps badge 0.
    assert_eq!(counts(Scope::default()), (95, 0));
    assert_eq!(counts(at_badges(0, 59)), (90, 5));
}

// ── Scopes with no population ────────────────────────────────────────────────

#[test]
fn scopes_that_select_no_population() {
    let mut matches = Matches::new();
    matches.add(40, BATCH);
    let cases = [
        (Scope { game_mode: "4".into(), ..Default::default() }, "street_brawl"),
        (
            Scope { account_id: Some(ME), compare_to: Some(CompareTo::BracketAbove), ..Default::default() },
            "no_comparison",
        ),
        (Scope { era_ids: Some(vec![1]), date_window: Some(DateWindow::Last30Days), ..Default::default() }, "no_eras"),
    ];
    for (scope, reason) in cases {
        let body = matches.against(scope);
        assert_eq!(body["reason"], reason);
        assert_eq!((&body["heroes"], &body["matches"]), (&json!([]), &json!(null)), "{reason}");
    }
}

#[test]
fn no_matches_at_all() {
    let body = Matches::new().against(Scope::default());
    assert_eq!((&body["reason"], &body["matches"]), (&json!("too_few_matches"), &json!(0)));
}

// ── Caching ──────────────────────────────────────────────────────────────────

#[test]
fn cached_like_the_live_baselines() {
    let mut matches = Matches::new();
    matches.add(40, BATCH);
    let read = |matches: &Matches, item, scope: Scope| {
        cached_bought_against(&matches.world.ctx(), &scope.snapped(), item).unwrap()
    };
    let misses = |matches: &Matches| matches.world.caches.live.stats().misses;

    let first = read(&matches, ITEM, Scope::default());
    let elsewhere = Scope { account_id: Some(ME), in_lane: true, min_games: 9, ..Default::default() };
    assert_eq!(read(&matches, ITEM, elsewhere), first);
    assert_eq!(misses(&matches), 1);

    read(&matches, PLAIN, Scope::default());
    read(&matches, ITEM, Scope { era_ids: Some(vec![ERA2]), ..Default::default() });
    read(&matches, ITEM, Scope { badge_min: 50, ..Default::default() });
    assert_eq!(misses(&matches), 4);

    matches.add(1, BATCH); // a new match invalidates
    assert_eq!(read(&matches, ITEM, Scope::default()).matches, 41);
}

// ── Scenarios 89-91: notes ───────────────────────────────────────────────────

fn note(changes: Value) -> Value {
    let mut note = json!({"item_id": ITEM, "text": "FAKE NOTE for tests", "written_on": "2026-06-20",
                          "era_started_at": E2_START});
    let fields = note.as_object_mut().unwrap();
    fields.extend(changes.as_object().unwrap().clone());
    note
}

#[test]
fn a_note_for_the_current_era() {
    let matches = Matches::new();
    matches.write_notes(json!([note(json!({}))]));
    assert_eq!(
        matches.notes(),
        json!([{"text": "FAKE NOTE for tests", "written_on": "2026-06-20", "enemy_hero": null,
                "era": {"label": "E2", "started_at": E2_START}, "is_stale": false}])
    );
}

/// (is it stale, its era's label), for the only note.
fn staleness(matches: &Matches) -> (Value, Value) {
    let notes = matches.notes();
    assert_eq!(notes.as_array().unwrap().len(), 1);
    (notes[0]["is_stale"].clone(), notes[0]["era"]["label"].clone())
}

#[test]
fn a_note_for_an_older_era_is_stale() {
    let matches = Matches::new();
    matches.write_notes(json!([note(json!({"era_started_at": E1_START}))]));
    assert_eq!(staleness(&matches), (json!(true), json!("E1")));
}

#[test]
fn a_note_goes_stale_when_a_newer_era_is_confirmed_not_before() {
    let matches = Matches::new();
    // The same instant as E2, spelled differently.
    matches.write_notes(json!([note(json!({"era_started_at": "2026-06-01T00:00:00Z"}))]));
    matches.world.exec(
        "INSERT INTO era_candidates(post_url, post_title, posted_at) VALUES ('url', 'E3', '2026-07-01T00:00:00+00:00')",
        [],
    );
    assert_eq!(staleness(&matches), (json!(false), json!("E2")));
    matches.world.exec("INSERT INTO patch_eras(label, started_at) VALUES ('E3', '2026-07-01T00:00:00+00:00')", []);
    assert_eq!(staleness(&matches), (json!(true), json!("E2")));
}

#[test]
fn a_note_for_an_era_that_is_not_confirmed_is_stale_and_unnamed() {
    let matches = Matches::new();
    matches.write_notes(json!([note(json!({"era_started_at": "2026-05-05T00:00:00Z"}))]));
    assert_eq!(staleness(&matches), (json!(true), json!(null)));
}

#[test]
fn an_item_with_no_notes() {
    let matches = Matches::new();
    matches.write_notes(json!([note(json!({"item_id": PLAIN}))]));
    assert_eq!(matches.notes(), json!([]));
}

#[test]
fn hero_notes_come_after_general_ones_and_show_in_every_mode() {
    let matches = Matches::new();
    matches.write_notes(json!([note(json!({"enemy_hero_id": FOE, "text": "FAKE HERO NOTE"})), note(json!({}))]));
    let shown = &matches.page(Scope { game_mode: "4".into(), ..Default::default() })["notes"];
    assert_eq!((&shown[0]["text"], &shown[1]["text"]), (&json!("FAKE NOTE for tests"), &json!("FAKE HERO NOTE")));
    assert_eq!(shown[1]["enemy_hero"], json!({"hero_id": FOE, "hero_name": "Hero 200", "hero_image_url": null}));
}

#[test]
fn a_broken_entry_is_skipped_and_reported() {
    let good = note(json!({"text": "FAKE GOOD NOTE"}));
    let mut incomplete = note(json!({}));
    incomplete.as_object_mut().unwrap().remove("written_on");
    let broken = [
        note(json!({"enemy_hero": FOE})), // a typo must not drop the hero
        note(json!({"enemy_hero_id": "Haze"})),
        note(json!({"item_id": null})),
        note(json!({"text": "  "})),
        note(json!({"written_on": "June"})),
        note(json!({"written_on": "2026-6-5"})),
        note(json!({"era_started_at": "2026-06-01"})), // no time zone: not an instant
        incomplete,
        json!("not an object"),
    ];
    for entry in broken {
        let (notes, problems) = parse_notes(&json!([entry, good]).to_string());
        assert_eq!(notes.iter().map(|n| n.text.as_str()).collect::<Vec<_>>(), ["FAKE GOOD NOTE"], "{entry}");
        assert_eq!(problems.len(), 1, "{entry}");
        assert!(problems[0].starts_with("entry 0 skipped: "), "{}", problems[0]);
    }
}

#[test]
fn an_unreadable_file_costs_the_notes_and_not_the_page() {
    let matches = Matches::new();
    assert_eq!(matches.notes(), json!([])); // there is no file yet
    for text in ["[{", r#"{"item_id": 700}"#] {
        std::fs::write(&matches.world.config.item_notes_path, text).unwrap();
        assert_eq!(matches.notes(), json!([]));
        assert_eq!(parse_notes(text).1.len(), 1, "the problem in {text:?} is reported");
    }
}

/// Fails on a bad entry, so a mistake shows up here and not as a missing note.
#[test]
fn the_shipped_file_is_valid() {
    let shipped = std::fs::read_to_string(repo_root().join(Config::default().item_notes_path)).unwrap();
    assert_eq!(parse_notes(&shipped).1, [""; 0]);
}

// ── Scenario 94: rank names come from the matches counted ────────────────────

fn load_seasonal_ranks(world: &World) {
    for rank in load_fixture("assets_ranks_seasonal.json").as_array().unwrap() {
        world.exec(
            "INSERT INTO ranks(rank_system, tier, name, color, fetched_at) VALUES ('seasonal', ?, ?, ?, 't')",
            params![rank["tier"].as_i64(), rank["name"].as_str(), rank["color"].as_str()],
        );
    }
}

/// (name, earlier name) of the lowest and the highest bracket.
fn end_names(body: &Value) -> [(Value, Value); 2] {
    let brackets = body["brackets"].as_array().unwrap();
    [&brackets[0], &brackets[brackets.len() - 1]].map(|b| (b["name"].clone(), b["earlier_name"].clone()))
}

/// ERA2 runs from June to now, so its dates alone would give both names.
#[test]
fn ranks_are_named_for_the_matches_counted() {
    let mut matches = Matches::new();
    load_seasonal_ranks(&matches.world);
    matches.add(40, BATCH); // ranked, all in June
    matches.add(5, UNRANKED);
    let move_to_december = |world: &World, which: &str| {
        world.exec(&format!("UPDATE matches SET start_time = '2026-12-01T00:00:00+00:00' WHERE {which}"), []);
    };
    move_to_december(&matches.world, "average_badge_team0 = 0");
    let scope = Scope { era_ids: Some(vec![ERA2]), ..at_badges(0, 59) };

    let body = matches.against(scope.clone());
    assert_eq!(body["matches"], 45);
    // Badges 0-9 have no name.
    assert_eq!(end_names(&body), [(json!(null), json!(null)), (json!("Ritualist"), json!(null))]);

    move_to_december(&matches.world, "match_id = (SELECT MAX(match_id) FROM matches WHERE average_badge_team0 = 50)");
    matches.world.caches = Default::default(); // no match was added, so nothing else would drop it
    assert_eq!(end_names(&matches.against(scope))[1], (json!("Mystic"), json!("Ritualist")));
}

#[test]
fn with_no_ranked_match_the_era_names_the_ranks() {
    let mut matches = Matches::new();
    load_seasonal_ranks(&matches.world);
    matches.add(5, UNRANKED);
    let body = matches.against(Scope { era_ids: Some(vec![ERA2]), ..at_badges(50, 59) });
    assert_eq!(end_names(&body)[0], (json!("Mystic"), json!("Ritualist")));
}
