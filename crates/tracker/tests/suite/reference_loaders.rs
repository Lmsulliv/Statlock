//! The loaders for heroes, items, abilities, ranks and patch eras.

use rusqlite::Connection;
use serde_json::{Value, json};
use tracker::reference::{load_abilities, load_heroes, load_items, load_ranks, seed_patch_eras};
use tracker::testing::{TestDb, load_fixture, repo_root};

const FETCHED_AT: &str = "2026-06-11T00:00:00Z";

fn fixture(name: &str) -> Vec<Value> {
    load_fixture(name).as_array().unwrap().clone()
}

fn string(db: &TestDb, sql: &str) -> Option<String> {
    db.query_row(sql, [], |row| row.get(0)).unwrap()
}

// ── Heroes ───────────────────────────────────────────────────────────────────

#[test]
fn heroes_are_loaded_with_name_and_image() {
    let (db, heroes) = (TestDb::new(), fixture("assets_heroes.json"));
    load_heroes(&db, &heroes, FETCHED_AT).unwrap();
    assert_eq!(db.count("SELECT COUNT(*) FROM heroes"), heroes.len() as i64);
    assert_eq!(string(&db, "SELECT name FROM heroes WHERE hero_id = 1").as_deref(), Some("Infernus"));
    assert!(db.count("SELECT COUNT(*) FROM heroes WHERE image_url IS NOT NULL") >= 4);
}

#[test]
fn a_hero_without_images_has_none() {
    let db = TestDb::new();
    let heroes = [json!({"id": 1, "name": "A"}), json!({"id": 2, "name": "B", "images": {}})];
    load_heroes(&db, &heroes, FETCHED_AT).unwrap();
    assert_eq!(db.count("SELECT COUNT(*) FROM heroes WHERE image_url IS NULL"), 2);
}

// ── Items ────────────────────────────────────────────────────────────────────

#[test]
fn items_are_loaded_with_tier_and_slot() {
    let (db, items) = (TestDb::new(), fixture("assets_items.json"));
    load_items(&db, &items, FETCHED_AT).unwrap();
    assert_eq!(db.count("SELECT COUNT(*) FROM items"), items.len() as i64);
    assert_eq!(db.count("SELECT COUNT(*) FROM items WHERE tier IS NULL"), 0);
    let slots = string(&db, "SELECT group_concat(slot_type) FROM (SELECT DISTINCT slot_type FROM items ORDER BY 1)");
    assert_eq!(slots.as_deref(), Some("spirit,vitality,weapon"));
}

// ── Abilities ────────────────────────────────────────────────────────────────

/// A realistic mixed response: shop upgrades and hero abilities.
fn mixed_items() -> (Vec<Value>, i64) {
    let items = fixture("assets_items_match.json");
    let abilities = items.iter().filter(|i| i["type"] == "ability").count() as i64;
    (items, abilities)
}

#[test]
fn only_abilities_are_loaded_as_abilities() {
    let (db, (items, abilities)) = (TestDb::new(), mixed_items());
    load_abilities(&db, &items, FETCHED_AT).unwrap();
    assert_eq!(db.count("SELECT COUNT(*) FROM abilities"), abilities);
    let upgrade = items.iter().find(|i| i["type"] == "upgrade").unwrap();
    assert_eq!(db.count(&format!("SELECT COUNT(*) FROM abilities WHERE ability_id = {}", upgrade["id"])), 0);
}

#[test]
fn an_ability_falls_back_to_its_webp_image() {
    let db = TestDb::new();
    let items = [
        json!({"id": 1, "name": "Splatter", "type": "ability", "ability_type": "signature",
               "image": "https://cdn/splatter.png"}),
        json!({"id": 2, "name": "Webless", "type": "ability", "ability_type": "ultimate",
               "image": null, "image_webp": "https://cdn/webless.webp"}),
        json!({"id": 3, "name": "Monster Rounds", "type": "upgrade", "item_tier": 1}),
        json!({"id": 4, "name": "Bare", "type": "ability"}),
    ];
    load_abilities(&db, &items, FETCHED_AT).unwrap();
    let mut statement = db.prepare("SELECT ability_id, ability_type, image_url FROM abilities ORDER BY 1").unwrap();
    let rows: Vec<(i64, Option<String>, Option<String>)> =
        statement.query_map([], |row| row.try_into()).unwrap().map(Result::unwrap).collect();
    let some = |text: &str| Some(text.to_string());
    assert_eq!(
        rows,
        [
            (1, some("signature"), some("https://cdn/splatter.png")),
            (2, some("ultimate"), some("https://cdn/webless.webp")),
            (4, None, None),
        ]
    );
}

// ── Ranks ────────────────────────────────────────────────────────────────────

/// The endpoint serves the new names, which must not overwrite the archived old ones.
#[test]
fn ranks_go_to_the_seasonal_ladder_only() {
    let db = TestDb::new();
    let legacy = "SELECT group_concat(name) FROM ranks WHERE rank_system = 'legacy' ORDER BY tier";
    let before = string(&db, legacy);
    load_ranks(
        &db,
        &[json!({"tier": 1, "name": "New name", "color": "#fff"}), json!({"tier": 2, "name": "B"})],
        FETCHED_AT,
    )
    .unwrap();
    assert_eq!(string(&db, legacy), before);
    let color = |tier| format!("SELECT color FROM ranks WHERE rank_system = 'seasonal' AND tier = {tier}");
    assert_eq!(string(&db, &color(1)).as_deref(), Some("#fff"));
    assert_eq!(string(&db, &color(2)), None);
}

// ── Patch eras ───────────────────────────────────────────────────────────────

/// The seed of a fresh install, which migration 013 mirrors.
fn era_seed() -> Vec<Value> {
    let text = std::fs::read_to_string(repo_root().join("db/seeds/patch_eras.json")).unwrap();
    serde_json::from_str(&text).unwrap()
}

/// A database without the eras migration 013 put there.
fn db_without_eras() -> TestDb {
    let db = TestDb::new();
    db.execute("DELETE FROM patch_eras", []).unwrap();
    db
}

#[test]
fn the_curated_eras_are_seeded_in_order() {
    let (db, seed) = (db_without_eras(), era_seed());
    seed_patch_eras(&db, &seed).unwrap();
    assert_eq!(seed.len(), 12);
    assert_eq!(db.count("SELECT COUNT(*) FROM patch_eras"), 12);
    let edge = |order: &str| -> (String, String) {
        let sql = format!("SELECT label, started_at FROM patch_eras ORDER BY started_at {order} LIMIT 1");
        db.query_row(&sql, [], |row| row.try_into()).unwrap()
    };
    assert_eq!(edge("ASC"), ("Major Map Rework".into(), "2025-02-25T00:00:00Z".into()));
    assert_eq!(edge("DESC"), ("Minor Update (Jun 11)".into(), "2026-06-11T00:00:00Z".into()));
}

// ── Every loader ─────────────────────────────────────────────────────────────

fn load_everything(conn: &Connection) {
    load_heroes(conn, &fixture("assets_heroes.json"), FETCHED_AT).unwrap();
    load_items(conn, &fixture("assets_items.json"), FETCHED_AT).unwrap();
    load_abilities(conn, &mixed_items().0, FETCHED_AT).unwrap();
    load_ranks(conn, &[json!({"tier": 1, "name": "A"})], FETCHED_AT).unwrap();
    seed_patch_eras(conn, &era_seed()).unwrap();
}

fn counts(db: &TestDb) -> [i64; 5] {
    ["heroes", "items", "abilities", "ranks", "patch_eras"].map(|t| db.count(&format!("SELECT COUNT(*) FROM {t}")))
}

#[test]
fn loading_twice_changes_nothing() {
    let db = db_without_eras();
    load_everything(&db);
    let once = counts(&db);
    load_everything(&db);
    assert_eq!(counts(&db), once);
    assert!(once.iter().all(|n| *n > 0), "{once:?}");
}

#[test]
fn a_bad_entry_leaves_nothing_of_its_load_behind() {
    let db = TestDb::new();
    for bad in
        [json!({"name": "No id"}), json!({"id": 2}), json!({"id": null, "name": "x"}), json!({"id": [], "name": "x"})]
    {
        assert!(load_heroes(&db, &[json!({"id": 1, "name": "Fine"}), bad.clone()], FETCHED_AT).is_err(), "{bad}");
        assert_eq!(db.count("SELECT COUNT(*) FROM heroes"), 0, "{bad}");
    }
}

#[test]
fn a_load_joins_an_open_transaction() {
    let db = db_without_eras();
    let before = counts(&db);
    let tx = db.unchecked_transaction().unwrap();
    load_everything(&tx);
    tx.rollback().unwrap();
    assert_eq!(counts(&db), before);
}
