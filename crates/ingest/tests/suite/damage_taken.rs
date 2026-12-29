//! Damage taken: the per-source rows from damage_matrix (gross), and the net total from
//! the last stats entry.

use chrono::Utc;
use ingest::parse::{DamageSource, derive_damage_taken_sources, finals_from_stats};
use ingest::reprocess::reprocess_archive;
use serde_json::{Value, json};
use tracker::testing::TestDb;

use crate::parse::{archive_metadata, no_known_ids, seed_heroes, store};

const MATCH_ID: i64 = 777;

fn stats(damage_taken: i64) -> Value {
    json!([
        {"time_stamp_s": 180, "player_damage_taken": damage_taken / 4},
        {"time_stamp_s": 1800, "player_damage_taken": damage_taken},
    ])
}

/// Slot 3 deals slot 1 55 over two sources (running totals 40 and 15), slot 4 deals it
/// 100, the environment (slot 0) 9, and slot 1 deals slot 3 50.
fn meta() -> Value {
    let hit =
        |victim: i64, damage: Value| json!({"damage_to_players": [{"target_player_slot": victim, "damage": damage}]});
    json!({"match_info": {
        "match_id": MATCH_ID, "start_time": 0, "duration_s": 1800, "game_mode": 1, "winning_team": 0,
        "average_badge_team0": 50, "average_badge_team1": 52,
        "players": [
            {"player_slot": 1, "account_id": 100, "hero_id": 7, "team": 0, "stats": stats(48000)},
            {"player_slot": 2, "account_id": 200, "hero_id": 10, "team": 0, "stats": stats(50000)},
            {"player_slot": 3, "account_id": 0, "hero_id": 15, "team": 1, "stats": stats(30000)},
            {"player_slot": 4, "account_id": 400, "hero_id": 20, "team": 1, "stats": stats(20000)},
        ],
        "damage_matrix": {"sample_time_s": [180, 1800], "damage_dealers": [
            {"dealer_player_slot": 3, "damage_sources": [hit(1, json!([10, 40])), hit(1, json!([5, 15]))]},
            {"dealer_player_slot": 4, "damage_sources": [hit(1, json!([100]))]},
            {"dealer_player_slot": 0, "damage_sources": [hit(1, json!([7, 9]))]},
            {"dealer_player_slot": 1, "damage_sources": [hit(3, json!([50])), hit(2, json!([]))]},
        ]},
    }})
}

fn row(victim_slot: i64, source_slot: Option<i64>, damage_taken: i64) -> DamageSource {
    DamageSource { victim_slot, source_slot, damage_taken }
}

fn stored_match() -> TestDb {
    let db = TestDb::new();
    seed_heroes(&db, [7, 10, 15, 20]);
    store(&db, &meta(), &no_known_ids());
    db
}

const MY_TOTAL: &str = "SELECT player_damage_taken FROM match_players WHERE match_id = 777 AND player_slot = 1";

#[test]
fn the_net_total_is_the_last_snapshot() {
    assert_eq!(finals_from_stats(&json!({"stats": stats(48000)})).player_damage_taken, Some(48000));
    assert_eq!(finals_from_stats(&json!({"stats": null})).player_damage_taken, None);
    assert_eq!(finals_from_stats(&json!({"stats": []})).player_damage_taken, None);
}

#[test]
fn running_totals_are_summed_per_source() {
    let rows = derive_damage_taken_sources(&meta()).unwrap();
    assert!(rows.contains(&row(1, Some(3), 55)));
    assert!(rows.contains(&row(1, Some(4), 100)));
}

#[test]
fn a_dealer_who_is_no_player_becomes_the_environment() {
    assert!(derive_damage_taken_sources(&meta()).unwrap().contains(&row(1, None, 9)));
}

#[test]
fn damage_to_other_victims_is_kept() {
    assert!(derive_damage_taken_sources(&meta()).unwrap().contains(&row(3, Some(1), 50)));
}

#[test]
fn rows_come_by_victim_then_source_with_the_environment_last() {
    let expected = [row(1, Some(3), 55), row(1, Some(4), 100), row(1, None, 9), row(3, Some(1), 50)];
    assert_eq!(derive_damage_taken_sources(&meta()).unwrap(), expected);
}

#[test]
fn an_empty_payload_yields_no_rows() {
    for meta in [json!({}), json!({"match_info": {"players": []}})] {
        assert!(derive_damage_taken_sources(&meta).unwrap().is_empty());
    }
}

#[test]
fn insert_match_writes_the_rows_and_the_total() {
    let db = stored_match();
    assert_eq!(db.count("SELECT COUNT(*) FROM damage_taken_sources WHERE match_id = 777"), 4);
    let from_enemy = "SELECT damage_taken FROM damage_taken_sources WHERE victim_slot = 1 AND source_slot = 3";
    assert_eq!(db.count(from_enemy), 55);
    assert_eq!(db.count(MY_TOTAL), 48000);
}

#[test]
fn reprocess_backfills_the_rows_and_the_total_idempotently() {
    let db = stored_match();
    // A match stored before the column and the table existed.
    db.execute_batch("UPDATE match_players SET player_damage_taken = NULL; DELETE FROM damage_taken_sources;").unwrap();
    archive_metadata(&db, MATCH_ID, &meta().to_string());
    for _ in 0..2 {
        assert_eq!(reprocess_archive(&db, Utc::now()).unwrap().damage_source_rows_rebuilt, 4);
        assert_eq!(db.count("SELECT COUNT(*) FROM damage_taken_sources"), 4);
        assert_eq!(db.count(MY_TOTAL), 48000);
    }
}
