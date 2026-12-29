//! Ability points: derivation, insert, and rebuild from the archive.

use std::collections::HashSet;

use chrono::Utc;
use ingest::parse::{AbilityEvent, KnownIds, derive_ability_events};
use ingest::reprocess::reprocess_archive;
use rusqlite::Connection;
use serde_json::{Value, json};
use tracker::testing::TestDb;

use crate::parse::{archive_metadata, seed_heroes, store, stored_body};

const MATCH_ID: i64 = 999;
const A1: i64 = 5001;
const A2: i64 = 5002;
const A3: i64 = 5003;
const A4: i64 = 5004;
const H_ME: i64 = 7;

fn ability_ids() -> HashSet<i64> {
    HashSet::from([A1, A2, A3, A4])
}

/// Items mix shop buys (100, 200), ability points and an unknown id (999), with two
/// points banked in the same second and one without a time.
fn meta() -> Value {
    json!({"match_info": {
        "match_id": MATCH_ID, "start_time": 0, "duration_s": 1800, "game_mode": 1, "winning_team": 0,
        "average_badge_team0": 50, "average_badge_team1": 52,
        "players": [
            {"player_slot": 1, "account_id": 100, "hero_id": H_ME, "team": 0, "items": [
                {"item_id": 100, "game_time_s": 5},
                {"item_id": A1, "game_time_s": 10},
                {"item_id": A2, "game_time_s": 20},
                {"item_id": A1, "game_time_s": 20},
                {"item_id": A3, "game_time_s": 40},
            ]},
            {"player_slot": 2, "account_id": 200, "hero_id": 10, "team": 0, "items": [
                {"item_id": A4, "game_time_s": 15},
                {"item_id": 200, "game_time_s": 8},
                {"item_id": A4, "game_time_s": 30},
                {"item_id": A4},
            ]},
            {"player_slot": 3, "account_id": 300, "hero_id": 15, "team": 1, "items": []},
            {"player_slot": 4, "account_id": 400, "hero_id": 20, "team": 1,
             "items": [{"item_id": 999, "game_time_s": 5}]},
        ],
    }})
}

fn events() -> Vec<AbilityEvent> {
    derive_ability_events(&meta(), &ability_ids()).unwrap()
}

fn of_slot(slot: i64) -> Vec<AbilityEvent> {
    events().into_iter().filter(|e| e.player_slot == slot).collect()
}

/// A database that knows the four abilities and holds the match.
fn stored_match() -> TestDb {
    let db = TestDb::new();
    seed_heroes(&db, [H_ME, 10, 15, 20]);
    for id in ability_ids() {
        db.execute(
            "INSERT INTO abilities(ability_id, name, ability_type, fetched_at) VALUES (?, ?, 'signature', 't')",
            (id, format!("Ability{id}")),
        )
        .unwrap();
    }
    store(&db, &meta(), &KnownIds { abilities: ability_ids(), ..KnownIds::default() });
    db
}

fn stored_count(conn: &Connection) -> i64 {
    conn.query_row("SELECT COUNT(*) FROM ability_events WHERE match_id = ?", [MATCH_ID], |row| row.get(0)).unwrap()
}

#[test]
fn keeps_abilities_and_drops_shop_items_and_unknown_ids() {
    assert_eq!(events().len(), 7);
    assert!(events().iter().all(|e| ability_ids().contains(&e.ability_id)));
}

#[test]
fn points_are_numbered_by_game_time_per_player() {
    let slot1 = of_slot(1);
    assert_eq!(slot1.iter().map(|e| e.point_number).collect::<Vec<_>>(), [1, 2, 3, 4]);
    // The tie at 20 s keeps its list order, A2 before A1.
    let order: Vec<_> = slot1.iter().map(|e| (e.ability_id, e.game_time_s)).collect();
    assert_eq!(order, [(A1, Some(10)), (A2, Some(20)), (A1, Some(20)), (A3, Some(40))]);
    assert!(slot1.iter().all(|e| e.account_id == 100 && e.hero_id == Some(H_ME)));
}

#[test]
fn an_unknown_time_sorts_last_and_stays_unknown() {
    let slot2 = of_slot(2);
    assert_eq!(slot2.iter().map(|e| e.point_number).collect::<Vec<_>>(), [1, 2, 3]);
    assert_eq!(slot2.iter().map(|e| e.game_time_s).collect::<Vec<_>>(), [Some(15), Some(30), None]);
}

#[test]
fn an_abilitys_level_is_its_number_of_entries() {
    let slot2 = of_slot(2);
    assert_eq!(slot2.len(), 3);
    assert!(slot2.iter().all(|e| e.ability_id == A4));
}

#[test]
fn no_payload_or_no_known_abilities_yields_no_events() {
    assert!(derive_ability_events(&json!({}), &ability_ids()).unwrap().is_empty());
    assert!(derive_ability_events(&meta(), &HashSet::new()).unwrap().is_empty());
}

#[test]
fn insert_match_writes_ability_events() {
    let db = stored_match();
    assert_eq!(stored_count(&db), 7);
    let slot1: Vec<(i64, i64, i64)> = db
        .prepare(
            "SELECT point_number, account_id, hero_id FROM ability_events
             WHERE match_id = 999 AND player_slot = 1 ORDER BY point_number",
        )
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(slot1, [(1, 100, H_ME), (2, 100, H_ME), (3, 100, H_ME), (4, 100, H_ME)]);
}

#[test]
fn reprocess_is_idempotent() {
    let db = stored_match();
    archive_metadata(&db, MATCH_ID, &meta().to_string());
    for _ in 0..2 {
        assert_eq!(reprocess_archive(&db, Utc::now()).unwrap().ability_events_rebuilt, 7);
        assert_eq!(stored_count(&db), 7);
    }
    assert_eq!(db.count("SELECT COUNT(*) FROM matches"), 1);
}

#[test]
fn reprocess_rebuilds_from_the_stored_body_alone() {
    let db = stored_match();
    assert_eq!(stored_body(&db, MATCH_ID), meta().to_string());
    assert_eq!(db.count("SELECT COUNT(*) FROM raw_api_responses"), 0);
    db.execute("DELETE FROM ability_events", []).unwrap();
    assert_eq!(reprocess_archive(&db, Utc::now()).unwrap().matches_recovered, 0);
    assert_eq!(stored_count(&db), 7);
}
