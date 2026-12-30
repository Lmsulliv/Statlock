//! Metadata JSON -> database rows, including stats a game mode does not report
//! (ingestion-spec scenarios 15 and 16).

use std::collections::{BTreeSet, HashSet};

use ingest::parse::{
    Finals, KnownIds, ParsedMatch, derive_laning_stats, era_id_for, finals_from_stats, insert_match, parse_metadata,
};
use rusqlite::Connection;
use serde_json::{Value, json};
use tracker::testing::{TestDb, load_fixture};
use tracker::time::unix_to_iso;

const ME: i64 = 891231519;
const MATCH_ID: i64 = 86714494;
pub const BRAWL_MATCH: i64 = 136494270;
/// The Brawl body re-keyed as a Normal match.
pub const NORMAL_TWIN: i64 = 136494271;
pub const WHEN: &str = "2026-06-11T12:00:00+00:00";

// ── Helpers, shared with the other modules of this slice ─────────────────────

pub fn players(meta: &Value) -> &Vec<Value> {
    meta["match_info"]["players"].as_array().unwrap()
}

pub fn seed_heroes(conn: &Connection, ids: impl IntoIterator<Item = i64>) {
    for id in ids {
        conn.execute(
            "INSERT OR IGNORE INTO heroes(hero_id, name, fetched_at) VALUES (?, ?, 't')",
            (id, format!("Hero{id}")),
        )
        .unwrap();
    }
}

fn seed_items(conn: &Connection, ids: impl IntoIterator<Item = i64>) {
    for id in ids {
        conn.execute(
            "INSERT OR IGNORE INTO items(item_id, name, fetched_at) VALUES (?, ?, 't')",
            (id, format!("Item{id}")),
        )
        .unwrap();
    }
}

/// The heroes and shop items of the recorded assets responses.
pub fn seed_assets(conn: &Connection) {
    let heroes = load_fixture("assets_heroes_match.json");
    seed_heroes(conn, heroes.as_array().unwrap().iter().map(|hero| hero["id"].as_i64().unwrap()));
    seed_items(conn, shop_ids());
}

pub fn no_known_ids() -> KnownIds {
    KnownIds::default()
}

/// Parse `meta` and store it in one transaction, without an era.
pub fn store(conn: &Connection, meta: &Value, known: &KnownIds) {
    let body = meta.to_string();
    let parsed = parse_metadata(meta, &body, known, None, WHEN).unwrap();
    let tx = conn.unchecked_transaction().unwrap();
    insert_match(&tx, &parsed).unwrap();
    tx.commit().unwrap();
}

/// Archive a 200 metadata body the way old versions of the worker did.
pub fn archive_metadata(conn: &Connection, match_id: i64, body: &str) {
    let url = format!("https://api.deadlock-api.com/v1/matches/{match_id}/metadata");
    tracker::http::archive_response(conn, &url, 200, body, WHEN).unwrap();
}

/// The body as stored, which must be compressed.
pub fn stored_body(conn: &Connection, match_id: i64) -> String {
    conn.query_row("SELECT raw_json FROM matches WHERE match_id = ?", [match_id], |row| {
        let value = row.get_ref(0)?;
        assert!(matches!(value, rusqlite::types::ValueRef::Blob(_)), "raw_json is stored compressed");
        Ok(tracker::rawstore::load(value).unwrap().unwrap())
    })
    .unwrap()
}

fn brawl_meta() -> Value {
    load_fixture("match_metadata_brawl_136494270.json")
}

/// The same zeros in a mode that does report denies.
fn normal_twin_meta() -> Value {
    let mut meta = brawl_meta();
    meta["match_info"]["match_id"] = json!(NORMAL_TWIN);
    meta["match_info"]["game_mode"] = json!(1);
    meta
}

/// The Brawl fixture keeps only shop entries, so every item id is a purchase.
fn all_items_known(meta: &Value) -> KnownIds {
    let items = players(meta).iter().flat_map(|p| p["items"].as_array().unwrap());
    KnownIds { shop_items: items.map(|e| e["item_id"].as_i64().unwrap()).collect(), ..KnownIds::default() }
}

pub fn store_brawl_and_normal_twin(conn: &Connection) {
    for meta in [brawl_meta(), normal_twin_meta()] {
        let known = all_items_known(&meta);
        seed_heroes(conn, players(&meta).iter().map(|p| p["hero_id"].as_i64().unwrap()));
        seed_items(conn, known.shop_items.iter().copied());
        store(conn, &meta, &known);
    }
}

/// The distinct `denies` values stored for a match.
pub fn stored_denies(conn: &Connection, table: &str, match_id: i64) -> BTreeSet<Option<i64>> {
    conn.prepare(&format!("SELECT denies FROM {table} WHERE match_id = ?"))
        .unwrap()
        .query_map([match_id], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

fn metadata() -> Value {
    load_fixture("match_metadata_86714494.json")
}

/// Shop items are the "upgrade" entries of the assets response.
fn shop_ids() -> HashSet<i64> {
    let items = load_fixture("assets_items_match.json");
    let upgrades = items.as_array().unwrap().iter().filter(|item| item["type"] == "upgrade");
    upgrades.map(|item| item["id"].as_i64().unwrap()).collect()
}

fn parse<'a>(meta: &Value, body: &'a str, era_id: Option<i64>) -> ParsedMatch<'a> {
    let known = KnownIds { shop_items: shop_ids(), ..KnownIds::default() };
    parse_metadata(meta, body, &known, era_id, WHEN).unwrap()
}

// ── Parsing ──────────────────────────────────────────────────────────────────

#[test]
fn match_row_fields() {
    let meta = metadata();
    let body = meta.to_string();
    let row = parse(&meta, &body, Some(1)).match_row;
    let info = &meta["match_info"];
    assert_eq!(row.match_id, MATCH_ID);
    assert_eq!(json!(row.duration_s), info["duration_s"]);
    assert_eq!(json!(row.winning_team), info["winning_team"]);
    assert_eq!(json!(row.average_badge_team0), info["average_badge_team0"]);
    assert_eq!(json!(row.average_badge_team1), info["average_badge_team1"]);
    assert_eq!(row.era_id, Some(1));
    assert_eq!(row.start_time, unix_to_iso(info["start_time"].as_i64().unwrap()));
    assert_eq!(row.raw_json, body); // the full payload, untouched
}

#[test]
fn twelve_players_with_won_derived() {
    let meta = metadata();
    let body = meta.to_string();
    let parsed = parse(&meta, &body, None);
    assert_eq!(parsed.players.len(), 12);
    for (row, raw) in parsed.players.iter().zip(players(&meta)) {
        assert_eq!(json!(row.account_id), raw["account_id"]);
        assert_eq!(json!(row.player_slot), raw["player_slot"]);
        assert_eq!(json!(row.hero_id), raw["hero_id"]);
        assert_eq!(json!(row.lane), raw["assigned_lane"]);
        assert_eq!(row.won, raw["team"] == meta["match_info"]["winning_team"]);
    }
}

#[test]
fn finals_come_from_the_last_stats_entry() {
    let meta = metadata();
    let body = meta.to_string();
    let parsed = parse(&meta, &body, None);
    let raw = players(&meta).iter().find(|p| p["account_id"] == ME).unwrap();
    let last = raw["stats"].as_array().unwrap().last().unwrap();
    let me = parsed.players.iter().find(|p| p.account_id == ME).unwrap();
    assert!(me.finals.player_damage.is_some());
    assert_eq!(json!(me.finals.player_damage), last["player_damage"]);
    assert_eq!(json!(me.finals.obj_damage), last["boss_damage"]);
    assert_eq!(json!(me.finals.healing), last["player_healing"]);
}

#[test]
fn missing_or_empty_stats_yield_nulls_never_zeros() {
    let mut meta = metadata();
    meta["match_info"]["players"][0]["stats"] = json!([]);
    meta["match_info"]["players"][1].as_object_mut().unwrap().remove("stats");
    let body = meta.to_string();
    for player in &parse(&meta, &body, None).players[..2] {
        assert_eq!(player.finals, Finals::default());
    }
}

#[test]
fn finals_from_stats_reads_the_last_entry_or_nothing() {
    for player in [json!({"stats": []}), json!({"stats": null}), json!({})] {
        assert_eq!(finals_from_stats(&player), Finals::default());
    }
    let player = json!({"stats": [
        {"player_damage": 10, "boss_damage": 1, "player_healing": 0, "player_damage_taken": 7},
        {"player_damage": 999, "boss_damage": 55, "player_healing": 42, "player_damage_taken": 314},
    ]});
    let expected =
        Finals { player_damage: Some(999), obj_damage: Some(55), healing: Some(42), player_damage_taken: Some(314) };
    assert_eq!(finals_from_stats(&player), expected);
}

#[test]
fn purchases_are_only_shop_items() {
    let meta = metadata();
    let body = meta.to_string();
    let parsed = parse(&meta, &body, None);
    let shop = shop_ids();
    assert!(!parsed.purchases.is_empty());
    assert!(parsed.purchases.iter().all(|p| shop.contains(&p.item_id)));
    let entries: usize = players(&meta).iter().map(|p| p["items"].as_array().unwrap().len()).sum();
    assert!(parsed.purchases.len() < entries); // ability points were left out
}

#[test]
fn an_item_bought_again_keeps_its_first_purchase() {
    let meta = json!({"match_info": {
        "match_id": 1, "start_time": 0, "duration_s": 1, "winning_team": 0,
        "players": [{"player_slot": 1, "account_id": 1, "hero_id": 1, "team": 0, "items": [
            {"item_id": 100, "game_time_s": 900, "sold_time_s": 0},
            {"item_id": 100, "game_time_s": 300, "sold_time_s": 600},
            {"item_id": 101, "game_time_s": 400},
        ]}],
    }});
    let known = KnownIds { shop_items: HashSet::from([100, 101]), ..KnownIds::default() };
    let parsed = parse_metadata(&meta, "", &known, None, WHEN).unwrap();
    let bought: Vec<_> = parsed.purchases.iter().map(|p| (p.item_id, p.purchase_time_s, p.sold_time_s)).collect();
    assert_eq!(bought, [(100, Some(300), Some(600)), (101, Some(400), Some(0))]);
}

#[test]
fn a_body_missing_a_required_field_is_an_error() {
    for key in ["match_id", "start_time", "duration_s", "winning_team", "players"] {
        let mut meta = metadata();
        meta["match_info"].as_object_mut().unwrap().remove(key);
        assert!(parse_metadata(&meta, "", &no_known_ids(), None, WHEN).is_err(), "without {key}");
    }
    for key in ["player_slot", "account_id", "hero_id", "team"] {
        let mut meta = metadata();
        meta["match_info"]["players"][0].as_object_mut().unwrap().remove(key);
        assert!(parse_metadata(&meta, "", &no_known_ids(), None, WHEN).is_err(), "without a player's {key}");
    }
}

#[test]
fn a_start_time_out_of_range_is_an_error_not_an_invented_date() {
    let mut meta = metadata();
    meta["match_info"]["start_time"] = json!(i64::MAX);
    assert!(parse_metadata(&meta, "", &no_known_ids(), None, WHEN).is_err());
}

// ── Inserting ────────────────────────────────────────────────────────────────

#[test]
fn insert_match_writes_all_rows() {
    let db = TestDb::new();
    seed_assets(&db);
    let meta = metadata();
    let body = meta.to_string();
    let parsed = parse(&meta, &body, None);
    let tx = db.unchecked_transaction().unwrap();
    insert_match(&tx, &parsed).unwrap();
    tx.commit().unwrap();
    assert_eq!(db.count("SELECT COUNT(*) FROM matches"), 1);
    assert_eq!(db.count("SELECT COUNT(*) FROM match_players"), 12);
    assert_eq!(db.count("SELECT COUNT(*) FROM match_item_purchases"), parsed.purchases.len() as i64);
    assert_eq!(stored_body(&db, MATCH_ID), body);
}

/// Private profiles all have account id 0, so players are keyed by slot.
#[test]
fn six_anonymized_players_ingest_without_collision() {
    let db = TestDb::new();
    seed_heroes(&db, [7]);
    seed_items(&db, [100]);
    let roster: Vec<Value> = (1..=12)
        .map(|slot| {
            json!({
                "player_slot": slot, "account_id": if slot <= 6 { 0 } else { 1000 + slot }, "hero_id": 7,
                "team": if slot <= 6 { 0 } else { 1 }, "assigned_lane": 1,
                "items": [{"item_id": 100, "game_time_s": 600, "sold_time_s": 0}],
            })
        })
        .collect();
    let meta = json!({"match_info": {
        "match_id": 555, "start_time": 0, "duration_s": 1800, "game_mode": 1, "winning_team": 0,
        "average_badge_team0": 50, "average_badge_team1": 50, "players": roster,
    }});
    store(&db, &meta, &KnownIds { shop_items: HashSet::from([100]), ..KnownIds::default() });

    assert_eq!(db.count("SELECT COUNT(*) FROM match_players WHERE match_id = 555"), 12);
    assert_eq!(db.count("SELECT COUNT(*) FROM match_players WHERE match_id = 555 AND account_id = 0"), 6);
    assert_eq!(db.count("SELECT COUNT(*) FROM match_item_purchases WHERE match_id = 555"), 12);
}

#[test]
fn unix_to_iso_is_utc() {
    assert_eq!(unix_to_iso(0), "1970-01-01T00:00:00+00:00");
}

#[test]
fn era_id_for_picks_the_latest_era_started_before_the_match() {
    let db = TestDb::new();
    db.execute_batch(
        "DELETE FROM patch_eras;
         INSERT INTO patch_eras(era_id, label, started_at) VALUES
           (101, 'old', '2026-01-01T00:00:00+00:00'), (102, 'new', '2026-06-01T00:00:00+00:00');",
    )
    .unwrap();
    assert_eq!(era_id_for(&db, "2026-03-15T10:00:00+00:00").unwrap(), Some(101));
    assert_eq!(era_id_for(&db, "2026-06-02T00:00:00+00:00").unwrap(), Some(102));
    assert_eq!(era_id_for(&db, "2025-12-31T23:59:59+00:00").unwrap(), None);
}

// ── Street Brawl sends denies as a placeholder 0 ─────────────────────────────

#[test]
fn brawl_denies_is_null_and_every_other_stat_as_sent() {
    let meta = brawl_meta();
    let parsed = parse_metadata(&meta, "", &all_items_known(&meta), None, WHEN).unwrap();
    assert_eq!(parsed.players.len(), 8);
    for (row, sent) in parsed.players.iter().zip(players(&meta)) {
        let last = sent["stats"].as_array().unwrap().last().unwrap();
        assert_eq!(sent["denies"], 0);
        assert_eq!(row.denies, None);
        for (stored, sent) in [
            (row.kills, &sent["kills"]),
            (row.deaths, &sent["deaths"]),
            (row.assists, &sent["assists"]),
            (row.net_worth, &sent["net_worth"]),
            (row.last_hits, &sent["last_hits"]),
            (row.finals.player_damage, &last["player_damage"]),
            (row.finals.obj_damage, &last["boss_damage"]),
            (row.finals.healing, &last["player_healing"]),
            (row.finals.player_damage_taken, &last["player_damage_taken"]),
        ] {
            assert_eq!(json!(stored), *sent);
        }
    }
    let entries: usize = players(&meta).iter().map(|p| p["items"].as_array().unwrap().len()).sum();
    assert!(entries > 0);
    assert_eq!(parsed.purchases.len(), entries);
}

#[test]
fn stored_brawl_denies_is_null_and_a_normal_zero_stays() {
    let db = TestDb::new();
    store_brawl_and_normal_twin(&db);
    assert_eq!(stored_denies(&db, "match_players", BRAWL_MATCH), BTreeSet::from([None]));
    assert_eq!(stored_denies(&db, "match_players", NORMAL_TWIN), BTreeSet::from([Some(0)]));
}

#[test]
fn brawl_laning_denies_is_null_and_a_normal_zero_stays() {
    let brawl = derive_laning_stats(&brawl_meta()).unwrap();
    assert_eq!(brawl.len(), 8);
    assert!(brawl.iter().all(|row| row.denies.is_none() && row.net_worth.is_some()));
    let normal = derive_laning_stats(&normal_twin_meta()).unwrap();
    assert_eq!(normal.len(), 8);
    assert!(normal.iter().all(|row| row.denies == Some(0)));
}

/// Scenario 18: rows stored before the rule existed hold the placeholder 0.
#[test]
fn reprocess_clears_stored_brawl_zeros_only() {
    let db = TestDb::new();
    store_brawl_and_normal_twin(&db);
    db.execute_batch(
        "UPDATE match_players SET denies = 0;
         UPDATE laning_stats SET denies = 0;
         INSERT INTO account_match_summaries(account_id, match_id, start_time, game_mode, denies, fetched_at)
         VALUES (926300724, 555, 't', '4', 0, 't'), (926300724, 556, 't', '1', 0, 't');",
    )
    .unwrap();
    let summary = |id: i64| -> Option<i64> {
        db.query_row("SELECT denies FROM account_match_summaries WHERE match_id = ?", [id], |row| row.get(0)).unwrap()
    };

    for expected_changes in [1, 0] {
        let done = ingest::reprocess::reprocess_archive(&db, chrono::Utc::now()).unwrap();
        assert_eq!(done.summary_unreported_nulled, expected_changes);
        for table in ["match_players", "laning_stats"] {
            assert_eq!(stored_denies(&db, table, BRAWL_MATCH), BTreeSet::from([None]), "{table}");
            assert_eq!(stored_denies(&db, table, NORMAL_TWIN), BTreeSet::from([Some(0)]), "{table}");
            assert_eq!(db.count(&format!("SELECT COUNT(*) FROM {table}")), 16, "{table}");
        }
        assert_eq!((summary(555), summary(556)), (None, Some(0)));
    }
}

/// One damaged match must not stop the rebuild of all the others.
#[test]
fn reprocess_skips_a_match_with_an_unusable_body() {
    let db = TestDb::new();
    store_brawl_and_normal_twin(&db);
    db.execute("UPDATE matches SET raw_json = x'00ff' WHERE match_id = ?", [BRAWL_MATCH.min(NORMAL_TWIN)]).unwrap();
    db.execute_batch("DELETE FROM laning_stats").unwrap();
    let done = ingest::reprocess::reprocess_archive(&db, chrono::Utc::now()).unwrap();
    assert_eq!(done.matches_skipped, 1);
    assert_eq!(done.laning_rows_rebuilt, 8);
}
