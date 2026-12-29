//! The lane-end snapshot: which one becomes the laning_stats row, insert, and rebuild.

use chrono::Utc;
use ingest::parse::{LaningRow, derive_laning_stats};
use ingest::reprocess::reprocess_archive;
use serde_json::{Value, json};
use tracker::testing::TestDb;

use crate::parse::{archive_metadata, no_known_ids, seed_heroes, store};

/// Slots 1 and 2 have a series past the lane-end mark, slot 3 a match that ended in
/// lane, slot 4 no series. A snapshot's own last_hits is null in real payloads.
fn meta() -> Value {
    let series = |scale: i64| -> Vec<Value> {
        [180, 360, 540, 720, 900]
            .map(|t| {
                json!({"time_stamp_s": t, "net_worth": scale * t, "creep_kills": t / 10, "denies": t / 100,
                       "last_hits": null})
            })
            .to_vec()
    };
    let short = json!([{"time_stamp_s": 180, "net_worth": 999, "creep_kills": 9, "denies": 1, "last_hits": null}]);
    json!({"match_info": {
        "match_id": 4242, "start_time": 0, "duration_s": 1800, "game_mode": 1, "winning_team": 0,
        "average_badge_team0": 50, "average_badge_team1": 50,
        "players": [
            {"player_slot": 1, "account_id": 1, "hero_id": 7, "team": 0, "stats": series(10)},
            {"player_slot": 2, "account_id": 2, "hero_id": 7, "team": 1, "stats": series(5)},
            {"player_slot": 3, "account_id": 3, "hero_id": 7, "team": 0, "stats": short},
            {"player_slot": 4, "account_id": 4, "hero_id": 7, "team": 1, "stats": []},
        ],
    }})
}

fn stored_match() -> TestDb {
    let db = TestDb::new();
    seed_heroes(&db, [7]);
    store(&db, &meta(), &no_known_ids());
    db
}

#[test]
fn picks_the_lane_end_snapshot_and_reads_creep_kills() {
    let row = |player_slot, net_worth, last_hits, denies, at| LaningRow {
        player_slot,
        net_worth: Some(net_worth),
        last_hits: Some(last_hits),
        denies: Some(denies),
        sampled_at_s: Some(at),
    };
    // Slot 4 has no snapshot, so it has no row rather than a row of zeros.
    let expected = [row(1, 5400, 54, 5, 540), row(2, 2700, 54, 5, 540), row(3, 999, 9, 1, 180)];
    assert_eq!(derive_laning_stats(&meta()).unwrap(), expected);
}

#[test]
fn an_empty_payload_yields_no_rows() {
    assert!(derive_laning_stats(&json!({})).unwrap().is_empty());
}

#[test]
fn insert_match_writes_laning_stats() {
    let db = stored_match();
    let rows: Vec<(i64, i64)> = db
        .prepare("SELECT player_slot, sampled_at_s FROM laning_stats WHERE match_id = 4242 ORDER BY player_slot")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(rows, [(1, 540), (2, 540), (3, 180)]);
}

#[test]
fn reprocess_is_idempotent() {
    let db = stored_match();
    archive_metadata(&db, 4242, &meta().to_string());
    for _ in 0..2 {
        assert_eq!(reprocess_archive(&db, Utc::now()).unwrap().laning_rows_rebuilt, 3);
        assert_eq!(db.count("SELECT COUNT(*) FROM laning_stats WHERE match_id = 4242"), 3);
    }
}
