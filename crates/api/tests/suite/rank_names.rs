//! Ranks are named in the ladder in use when the games were played. Scenarios 92 and 93
//! of docs/presentation-spec.md; bought_against.rs has 94.

use chrono::{TimeZone, Utc};
use rusqlite::params;
use serde_json::{Value, json};
use tracker::reference::load_ranks;
use tracker::testing::load_fixture;

use crate::http::Server;
use crate::world::{World, set_eras};

const RENAMED: &str = "2026-07-30T17:00:00+00:00";
const ITEM: i64 = 500;
const HERO: i64 = 17;

/// (name, earlier name, when it changed) of tier 5 for games before, on both sides of,
/// and after the rename.
fn old() -> Value {
    json!(["Ritualist", null, null])
}
fn both() -> Value {
    json!(["Mystic", "Ritualist", RENAMED])
}
fn new() -> Value {
    json!(["Mystic", null, null])
}

/// Era 1 ends before the rename, era 2 spans it, and era 3 starts after it.
fn world() -> World {
    let mut world = World::seeded();
    world.now = Utc.with_ymd_and_hms(2026, 12, 20, 0, 0, 0).unwrap();
    load_ranks(&world.db, load_fixture("assets_ranks_seasonal.json").as_array().unwrap(), "t").unwrap();
    world.exec("UPDATE matches SET era_id = NULL", []);
    let eras =
        [("Before", "2026-01-01T00:00:00Z"), ("Across", "2026-06-01T00:00:00Z"), ("After", "2026-10-01T00:00:00Z")];
    set_eras(&world.db, &eras).unwrap();
    world
}

fn naming(row: &Value) -> Value {
    json!([row["name"], row["earlier_name"], row["renamed_at"]])
}

fn tier(server: &Server, query: &str, tier: i64) -> Value {
    let ranks = server.client().get(&format!("/api/ranks?{query}")).ok();
    naming(ranks.as_array().unwrap().iter().find(|rank| rank["tier"] == tier).expect("the tier is listed"))
}

#[test]
fn ranks_are_named_for_the_scopes_eras() {
    let server = Server::new(world());
    for (query, expected) in [
        ("era_ids=1", old()),
        ("era_ids=2", both()),
        ("era_ids=3", new()),
        ("era_ids=1,3", both()),
        ("", both()),                                  // all time
        ("date_window=last-30-days", new()),           // overlaps only era 3
        ("date_window=last-90-days", both()),          // reaches into era 2
        ("era_ids=1&date_window=last-30-days", new()), // no era: today's names
    ] {
        assert_eq!(tier(&server, query, 5), expected, "{query}");
    }
}

#[test]
fn a_name_that_did_not_change_has_no_earlier_name() {
    let server = Server::new(world());
    assert_eq!(server.client().get("/api/ranks").ok().as_array().unwrap().len(), 12);
    assert_eq!(tier(&server, "", 1), json!(["Initiate", null, null]));
    assert_eq!(tier(&server, "", 11), json!(["Eternus", null, null]));
}

#[test]
fn an_era_ending_exactly_at_the_change_is_all_old_names() {
    let world = world();
    world.exec("UPDATE patch_eras SET started_at = '2026-07-30T17:00:00Z' WHERE era_id = 3", []);
    let server = Server::new(world);
    assert_eq!(tier(&server, "era_ids=2", 5), old());
    assert_eq!(tier(&server, "era_ids=3", 5), new());
}

#[test]
fn item_coverage_names_each_era_in_its_own_ladder() {
    let world = world();
    world.exec("INSERT INTO items(item_id, name, fetched_at) VALUES (?, 'Item', 't')", [ITEM]);
    for era in 0..=3 {
        world.exec("INSERT INTO baseline_hero_totals VALUES (1, ?, ?, 50, 59, 0, 1000, 't')", params![HERO, era]);
        world.exec(
            "INSERT INTO baseline_hero_item_stats(snapshot_id, hero_id, item_id, era_id, badge_min, badge_max,
                                                  wins, matches, avg_purchase_s, fetched_at)
             VALUES (1, ?, ?, ?, 50, 59, 0, 400, 300, 't')",
            params![HERO, ITEM, era],
        );
    }
    let server = Server::new(world);
    let used = |query: &str| -> Vec<Value> {
        let body = server.client().get(&format!("/api/items/{ITEM}?{query}")).ok();
        let eras = body["population"]["coverage"]["eras"].as_array().unwrap();
        let brackets = eras.iter().flat_map(|era| era["used"].as_array().unwrap());
        brackets.filter(|bracket| bracket["badge_min"] == 50).map(naming).collect()
    };
    assert_eq!(used("era_ids=1,2,3"), [old(), both(), new()]);
    assert_eq!(used(""), [both()]);
}
