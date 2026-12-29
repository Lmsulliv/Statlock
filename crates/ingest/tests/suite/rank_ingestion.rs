//! Rank rows, taken from the match history discovery fetches anyway. The fixture holds
//! six real rows: a calibration game, four Ranked games with a badge, one Standard game.

use rusqlite::Connection;
use serde_json::{Value, json};
use tracker::testing::{FakeClient, TestDb, fixture_text, load_fixture};
use tracker::time::unix_to_iso;

use crate::discovery::{ME, history_client, now, track};

const FIXTURE: &str = "match_history_ranked_891231519.json";

fn client() -> FakeClient {
    history_client(fixture_text(FIXTURE))
}

fn discover(conn: &Connection, client: &FakeClient) {
    track(conn, ME);
    ingest::discovery::discover_account(conn, client, ME, now()).unwrap();
}

/// (match id, badge, recorded_at), by match id.
fn rank_rows(conn: &Connection) -> Vec<(i64, i64, String)> {
    conn.prepare("SELECT match_id, badge, recorded_at FROM account_rank_history WHERE account_id = ? ORDER BY match_id")
        .unwrap()
        .query_map([ME], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

#[test]
fn each_ranked_game_with_a_badge_gets_a_row() {
    let db = TestDb::new();
    discover(&db, &client());
    let history = load_fixture(FIXTURE);
    let started = |id: i64| {
        let game = history.as_array().unwrap().iter().find(|game| game["match_id"] == id).unwrap();
        unix_to_iso(game["start_time"].as_i64().unwrap())
    };
    let expected = [(97559026, 34), (98476826, 34), (131359578, 36), (131908805, 45)]
        .map(|(match_id, badge)| (match_id, badge, started(match_id)));
    assert_eq!(rank_rows(&db), expected);
}

#[test]
fn rank_rows_cost_no_extra_request() {
    let db = TestDb::new();
    let client = client();
    discover(&db, &client);
    assert_eq!(client.calls().len(), 1);
}

#[test]
fn rediscovery_is_idempotent() {
    let db = TestDb::new();
    discover(&db, &client());
    let first = rank_rows(&db);
    discover(&db, &client());
    assert_eq!(rank_rows(&db), first);
}

/// They cannot be derived again. One here shares its match with the Standard game.
#[test]
fn rows_from_the_old_ladder_are_left_alone() {
    let db = TestDb::new();
    let history = load_fixture(FIXTURE);
    let standard = history.as_array().unwrap().iter().find(|game| game["match_mode"] == 1).unwrap();
    let standard_id = standard["match_id"].as_i64().unwrap();
    db.execute(
        "INSERT INTO account_rank_history(account_id, match_id, badge, recorded_at)
         VALUES (?1, ?2, 55, '2026-06-01T00:00:00+00:00'), (?1, 1, 66, '2025-01-01T00:00:00+00:00')",
        [ME, standard_id],
    )
    .unwrap();
    discover(&db, &client());
    let badge = |id| rank_rows(&db).into_iter().find(|row| row.0 == id).unwrap().1;
    assert_eq!((badge(standard_id), badge(1)), (55, 66));
}

#[test]
fn malformed_ranked_rows_are_skipped() {
    let db = TestDb::new();
    let game = |match_id: Value, start_time: Value, badge: Value| json!({"match_id": match_id, "start_time": start_time, "match_mode": 4, "ranked_display_badge": badge});
    let at = json!(1_793_914_811);
    let history = json!([
        game(json!(7), at.clone(), json!(45)),
        game(json!(8), at.clone(), json!("45")),
        game(json!(10), at.clone(), json!(true)),
        game(json!(9), json!(null), json!(45)),
        game(json!(null), at, json!(45)),
    ]);
    discover(&db, &history_client(history));
    assert_eq!(rank_rows(&db).iter().map(|row| row.0).collect::<Vec<_>>(), [7]);
}
