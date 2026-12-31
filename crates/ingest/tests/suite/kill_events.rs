//! Kill events: derivation, insert, rebuild from the archive, and recovery of a match
//! that was fetched but never stored.

use chrono::Utc;
use ingest::parse::derive_kill_events;
use ingest::reprocess::reprocess_archive;
use serde_json::{Value, json};
use tracker::testing::TestDb;

use crate::parse::{WHEN, archive_metadata, no_known_ids, seed_heroes, store, stored_body};

const MATCH_ID: i64 = 999;
const H_ME: i64 = 7;

/// Four players, four deaths. Killer slot 99 is nobody: a tower or creep.
fn meta() -> Value {
    json!({"match_info": {
        "match_id": MATCH_ID, "start_time": 0, "duration_s": 1800, "game_mode": 1, "winning_team": 0,
        "average_badge_team0": 50, "average_badge_team1": 52,
        "players": [
            {"player_slot": 1, "account_id": 100, "hero_id": H_ME, "team": 0, "death_details": [
                {"game_time_s": 420, "killer_player_slot": 3},
                {"game_time_s": 1200, "killer_player_slot": 99},
            ]},
            {"player_slot": 2, "account_id": 200, "hero_id": 10, "team": 0,
             "death_details": [{"game_time_s": 300, "killer_player_slot": 4}]},
            {"player_slot": 3, "account_id": 300, "hero_id": 15, "team": 1,
             "death_details": [{"game_time_s": 900, "killer_player_slot": 1}]},
            {"player_slot": 4, "account_id": 400, "hero_id": 20, "team": 1, "death_details": []},
        ],
    }})
}

fn stored_match() -> TestDb {
    let db = TestDb::new();
    seed_heroes(&db, [H_ME, 10, 15, 20]);
    store(&db, &meta(), &no_known_ids());
    db
}

#[test]
fn one_event_per_death_ordered_by_game_time() {
    let events = derive_kill_events(&meta()).unwrap();
    let times: Vec<_> = events.iter().map(|e| e.game_time_s).collect();
    assert_eq!(times, [Some(300), Some(420), Some(900), Some(1200)]);
    assert_eq!((events[0].victim_slot, events[0].killer_slot), (2, Some(4)));
}

#[test]
fn a_death_with_an_unknown_time_is_kept_and_sorts_last() {
    let mut meta = meta();
    meta["match_info"]["players"][0]["death_details"][0]["game_time_s"] = Value::Null;
    let events = derive_kill_events(&meta).unwrap();
    assert_eq!(events.len(), 4);
    assert_eq!(events[3].game_time_s, None);
}

#[test]
fn a_kill_by_no_player_is_kept_without_a_killer() {
    let events = derive_kill_events(&meta()).unwrap();
    let tower = events.iter().find(|e| e.game_time_s == Some(1200)).unwrap();
    assert_eq!((tower.victim_slot, tower.killer_slot), (1, None));
}

#[test]
fn an_empty_payload_yields_no_events() {
    assert!(derive_kill_events(&json!({})).unwrap().is_empty());
}

#[test]
fn insert_match_writes_kill_events() {
    let db = stored_match();
    let rows: Vec<(i64, Option<i64>)> = db
        .prepare("SELECT game_time_s, killer_slot FROM kill_events WHERE match_id = 999 ORDER BY game_time_s")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(rows, [(300, Some(4)), (420, Some(3)), (900, Some(1)), (1200, None)]);
}

#[test]
fn reprocess_is_idempotent() {
    let db = stored_match();
    archive_metadata(&db, MATCH_ID, &meta().to_string());
    for _ in 0..2 {
        assert_eq!(reprocess_archive(&db, Utc::now()).unwrap().kill_events_rebuilt, 4);
        assert_eq!(db.count("SELECT COUNT(*) FROM kill_events"), 4);
    }
    // For the API's live baseline cache, which must notice every run.
    assert_eq!(db.count("SELECT COUNT(*) FROM worker_meta WHERE key = 'last_reprocess_at'"), 1);
    assert_eq!(db.count("SELECT COUNT(*) FROM matches"), 1);
}

#[test]
fn reprocess_rebuilds_from_the_stored_body_alone() {
    let db = stored_match();
    assert_eq!(stored_body(&db, MATCH_ID), meta().to_string());
    assert_eq!(db.count("SELECT COUNT(*) FROM raw_api_responses"), 0);
    db.execute("DELETE FROM kill_events", []).unwrap();
    assert_eq!(reprocess_archive(&db, Utc::now()).unwrap().matches_recovered, 0);
    assert_eq!(db.count("SELECT COUNT(*) FROM kill_events"), 4);
}

/// Old rows hold the body as plain text.
#[test]
fn reprocess_reads_an_uncompressed_body() {
    let db = stored_match();
    db.execute("UPDATE matches SET raw_json = ?", [meta().to_string()]).unwrap();
    db.execute("DELETE FROM kill_events", []).unwrap();
    assert_eq!(reprocess_archive(&db, Utc::now()).unwrap().kill_events_rebuilt, 4);
}

/// Six anonymized players and three deaths, one of them to a tower.
fn six_zero_meta() -> Value {
    let players: Vec<Value> = (1..=12)
        .map(|slot| {
            let deaths = match slot {
                1 => json!([{"game_time_s": 500, "killer_player_slot": 7}]),
                7 => json!([{"game_time_s": 800, "killer_player_slot": 1}]),
                2 => json!([{"game_time_s": 300, "killer_player_slot": 99}]),
                _ => json!([]),
            };
            json!({
                "player_slot": slot, "account_id": if slot <= 6 { 0 } else { 1000 + slot }, "hero_id": H_ME,
                "team": if slot <= 6 { 0 } else { 1 }, "death_details": deaths,
            })
        })
        .collect();
    json!({"match_info": {
        "match_id": 555, "start_time": 0, "duration_s": 1800, "game_mode": 1, "winning_team": 0,
        "average_badge_team0": 50, "average_badge_team1": 50, "players": players,
    }})
}

#[test]
fn reprocess_recovers_a_match_that_was_never_stored() {
    let db = TestDb::new();
    seed_heroes(&db, [H_ME]);
    archive_metadata(&db, 555, &six_zero_meta().to_string());
    db.execute("INSERT INTO fetch_queue(match_id, discovered_at, status) VALUES (555, ?, 'failed')", [WHEN]).unwrap();

    let done = reprocess_archive(&db, Utc::now()).unwrap();

    assert_eq!((done.matches_recovered, done.kill_events_rebuilt), (1, 3));
    assert_eq!(db.count("SELECT COUNT(*) FROM matches WHERE match_id = 555"), 1);
    assert_eq!(db.count("SELECT COUNT(*) FROM match_players WHERE match_id = 555"), 12);
    assert_eq!(db.count("SELECT COUNT(*) FROM match_players WHERE account_id = 0"), 6);
    assert_eq!(db.count("SELECT COUNT(*) FROM kill_events WHERE match_id = 555"), 3);
    assert_eq!(db.count("SELECT COUNT(*) FROM kill_events WHERE killer_slot IS NULL"), 1);
    assert_eq!(db.count("SELECT COUNT(*) FROM fetch_queue WHERE status = 'fetched'"), 1);
}

/// Responses archived before the archive was compressed hold the body as plain text.
#[test]
fn recovery_reads_an_uncompressed_response() {
    let db = TestDb::new();
    seed_heroes(&db, [H_ME]);
    let body = six_zero_meta().to_string();
    archive_metadata(&db, 555, &body);
    db.execute("UPDATE raw_api_responses SET body = ?", [&body]).unwrap();
    assert_eq!(reprocess_archive(&db, Utc::now()).unwrap().matches_recovered, 1);
    assert_eq!(stored_body(&db, 555), body);
}

#[test]
fn recovery_uses_the_newest_body_and_skips_unusable_ones() {
    let db = TestDb::new();
    seed_heroes(&db, [H_ME]);
    let mut newer = six_zero_meta();
    newer["match_info"]["duration_s"] = json!(2222);
    for body in ["", "not json", "{}", "[]", &six_zero_meta().to_string(), &newer.to_string()] {
        archive_metadata(&db, 555, body);
    }
    assert_eq!(reprocess_archive(&db, Utc::now()).unwrap().matches_recovered, 1);
    assert_eq!(db.count("SELECT duration_s FROM matches"), 2222);
}
