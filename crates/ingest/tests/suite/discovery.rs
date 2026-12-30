//! Discovery: queueing what is new, once, and the match summaries it writes.
//! Scenario numbers are those of docs/ingestion-spec.md.

use chrono::{DateTime, Utc};
use ingest::accounts::{NewAccount, add_account};
use ingest::discovery::{PRIORITY_IMPORT_COUNT, discover_account, discover_all};
use rusqlite::Connection;
use serde_json::{Value, json};
use tracker::http::{HttpGet, HttpResponse, NetworkError};
use tracker::testing::{FakeClient, ManualClock, TestDb, fixture_text, load_fixture, network_error, ok, status};
use tracker::time::{Clock, to_iso};

pub const ME: i64 = 891231519;
pub const BROTHER: i64 = 890069947;
const SHARED_MATCH: i64 = 86714494;

// ── Helpers, shared with the drain, cadence and rank tests ───────────────────

/// 2026-06-11 12:00 UTC, where `ManualClock` starts.
pub fn now() -> DateTime<Utc> {
    ManualClock::default().now()
}

pub fn track(conn: &Connection, account_id: i64) {
    add_account(conn, account_id, NewAccount::default(), now()).unwrap();
}

/// A client whose match-history answer is always `body`.
pub fn history_client(body: impl ToString) -> FakeClient {
    let client = FakeClient::new();
    client.add("match-history", [ok(body)]);
    client
}

/// `n` games with ids from `start_id` up; a higher id is a newer game.
pub fn import_history(n: i64, start_id: i64) -> Value {
    (0..n).map(|i| entry(start_id + i, 1_780_538_995 + i)).collect()
}

fn entry(match_id: i64, start_time: i64) -> Value {
    json!({
        "match_id": match_id, "hero_id": 7, "start_time": start_time, "game_mode": 1,
        "player_team": 0, "match_result": 0, "player_kills": 4, "player_deaths": 5, "player_assists": 6,
        "net_worth": 30000, "last_hits": 100, "denies": 3, "match_duration_s": 1800,
    })
}

fn tracked_db() -> TestDb {
    let db = TestDb::new();
    track(&db, ME);
    db
}

fn my_history() -> String {
    fixture_text("match_history_891231519.json")
}

fn discover(conn: &Connection, client: &FakeClient) -> i64 {
    discover_account(conn, client, ME, now()).unwrap()
}

/// (status, priority, discovered_for_account) of a queued match.
fn queued(conn: &Connection, match_id: i64) -> (String, i64, Option<i64>) {
    conn.query_row(
        "SELECT status, priority, discovered_for_account FROM fetch_queue WHERE match_id = ?",
        [match_id],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )
    .unwrap()
}

/// One integer column of my summary of a match.
fn summary(conn: &Connection, match_id: i64, column: &str) -> Option<i64> {
    conn.query_row(
        &format!("SELECT {column} FROM account_match_summaries WHERE account_id = ? AND match_id = ?"),
        [ME, match_id],
        |row| row.get(0),
    )
    .unwrap()
}

// ── Queueing ─────────────────────────────────────────────────────────────────

/// Scenario 1.
#[test]
fn discovery_twice_queues_no_duplicates() {
    let db = tracked_db();
    let client = history_client(my_history());
    let total = || discover_all(&db, &client, &ManualClock::default()).unwrap().values().sum::<i64>();
    assert_eq!((total(), total()), (3, 0));
    assert_eq!(db.count("SELECT COUNT(*) FROM fetch_queue"), 3);
    assert_eq!(db.count("SELECT last_match_id FROM sync_state"), SHARED_MATCH);
    assert_eq!(db.count("SELECT COUNT(*) FROM sync_state WHERE last_synced_at IS NOT NULL"), 1);
}

#[test]
fn the_raw_body_is_archived() {
    let db = tracked_db();
    // Archived even though it cannot be parsed.
    for (n, body) in [(1, my_history()), (2, "not json".to_string())] {
        discover(&db, &history_client(&body));
        let archived: String = db
            .query_row("SELECT body FROM raw_api_responses WHERE url LIKE '%match-history' AND id = ?", [n], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(archived, body);
    }
}

#[test]
fn a_match_two_accounts_share_is_queued_once() {
    let db = tracked_db();
    track(&db, BROTHER);
    let client = FakeClient::new();
    client.add("/v1/players/891231519/match-history", [ok(my_history())]);
    client.add("/v1/players/890069947/match-history", [ok(fixture_text("match_history_890069947.json"))]);
    let found = discover_all(&db, &client, &ManualClock::default()).unwrap();
    assert!(found[&ME] > 0 && found[&BROTHER] > 0);
    assert_eq!(db.count("SELECT COUNT(*) FROM fetch_queue WHERE match_id = 86714494"), 1);
}

/// Scenario 8. Nothing was learned, so it is not a sync: counting it as one would turn
/// a new account's whole import into 60 urgent matches, or show it as empty.
#[test]
fn an_unusable_history_body_is_a_failed_visit() {
    for body in ["", "  ", "not json", r#"{"error":"nope"}"#] {
        let db = tracked_db();
        assert_eq!(discover(&db, &history_client(body)), 0, "{body:?}");
        assert_eq!(db.count("SELECT COUNT(*) FROM fetch_queue"), 0);
        assert_eq!(db.count("SELECT COUNT(*) FROM sync_state WHERE last_synced_at IS NULL"), 1);
        assert_eq!(db.count("SELECT COUNT(*) FROM sync_state WHERE next_discovery_at IS NOT NULL"), 1);
        // The next visit is still the first import.
        discover(&db, &history_client(import_history(60, 1000)));
        assert_eq!(db.count("SELECT COUNT(*) FROM fetch_queue WHERE status = 'backfill'"), 10);
    }
}

#[test]
fn an_empty_history_is_a_sync() {
    let db = tracked_db();
    assert_eq!(discover(&db, &history_client("[]")), 0);
    assert_eq!(db.count("SELECT COUNT(*) FROM sync_state WHERE last_synced_at IS NOT NULL"), 1);
}

/// Neither a 429 nor a 5xx is a sync: only the next visit is stamped.
#[test]
fn a_failed_history_call_is_archived_and_is_not_a_sync() {
    for code in [429, 500] {
        let db = tracked_db();
        let client = FakeClient::new();
        client.add("match-history", [status(code, "slow down")]);
        assert_eq!(discover(&db, &client), 0);
        assert_eq!(db.count("SELECT COUNT(*) FROM raw_api_responses WHERE body = 'slow down'"), 1);
        assert_eq!(
            db.count("SELECT COUNT(*) FROM sync_state WHERE last_synced_at IS NULL AND last_match_id IS NULL"),
            1
        );
        assert_eq!(db.count("SELECT COUNT(*) FROM sync_state WHERE next_discovery_at IS NOT NULL"), 1);
    }
}

#[test]
fn a_network_error_for_one_account_does_not_stop_the_next() {
    let db = tracked_db();
    track(&db, BROTHER);
    let client = FakeClient::new();
    client.add("/v1/players/890069947/", [network_error("timed out")]);
    client.add("/v1/players/891231519/", [ok(my_history())]);
    let found = discover_all(&db, &client, &ManualClock::default()).unwrap();
    assert_eq!((found[&BROTHER], found[&ME]), (0, 3));
    let failed = format!("account_id = {BROTHER} AND last_synced_at IS NULL AND next_discovery_at IS NOT NULL");
    assert_eq!(db.count(&format!("SELECT COUNT(*) FROM sync_state WHERE {failed}")), 1);
}

/// The API sometimes lists a match only after newer ones, below the high-water mark.
#[test]
fn a_match_the_history_lists_late_is_queued_too() {
    let db = tracked_db();
    let full = import_history(70, 1000);
    let late = [1005, 1065];
    let first: Value =
        full.as_array().unwrap().iter().filter(|g| !late.contains(&g["match_id"].as_i64().unwrap())).cloned().collect();
    // Stored already, but without a queue row: `reprocess-archive` recovers such matches.
    db.execute(
        "INSERT INTO matches(match_id, start_time, duration_s, winning_team, raw_json, ingested_at)
         VALUES (1003, 't', 1, 0, '', 't')",
        [],
    )
    .unwrap();
    discover(&db, &history_client(first));
    db.execute("DELETE FROM fetch_queue WHERE match_id = 1003", []).unwrap();

    assert_eq!(discover(&db, &history_client(full)), 2);
    assert_eq!(queued(&db, 1065), ("pending".to_string(), 1, Some(ME))); // among the newest 50
    assert_eq!(queued(&db, 1005), ("backfill".to_string(), 0, Some(ME)));
    assert_eq!(db.count("SELECT COUNT(*) FROM fetch_queue WHERE match_id = 1003"), 0);
}

#[test]
fn history_rows_without_a_match_id_are_skipped() {
    let db = tracked_db();
    let body = json!([{"match_id": 42, "start_time": 1_780_538_995}, {"not_a_match": 1}, {"match_id": null}, 7]);
    assert_eq!(discover(&db, &history_client(body)), 1);
    assert_eq!(db.count("SELECT COUNT(*) FROM fetch_queue"), 1);
    assert_eq!(db.count("SELECT match_id FROM fetch_queue"), 42);
}

/// Scenario 11.
#[test]
fn a_first_import_prioritizes_the_newest_50_and_backfills_the_rest() {
    let db = tracked_db();
    assert_eq!(discover(&db, &history_client(import_history(60, 1000))), 60);
    let count = |condition: &str| {
        db.count(&format!("SELECT COUNT(*) FROM fetch_queue WHERE discovered_for_account = {ME} AND {condition}"))
    };
    assert_eq!(count("match_id >= 1010 AND status = 'pending' AND priority = 1"), PRIORITY_IMPORT_COUNT as i64);
    assert_eq!(count("match_id < 1010 AND status = 'backfill' AND priority = 0"), 10);
}

#[test]
fn the_first_discoverer_keeps_owner_and_priority() {
    let db = tracked_db();
    db.execute(
        "INSERT INTO fetch_queue(match_id, discovered_at, status, priority, discovered_for_account)
         VALUES (1059, ?, 'backfill', 0, ?)",
        (to_iso(now()), BROTHER),
    )
    .unwrap();
    discover(&db, &history_client(import_history(60, 1000)));
    assert_eq!(queued(&db, 1059), ("backfill".to_string(), 0, Some(BROTHER)));
}

#[test]
fn a_synced_account_queues_new_matches_at_priority_1() {
    let db = tracked_db();
    let client = FakeClient::new();
    // 60 more after the first import: none of them may land in the backfill.
    client.add("match-history", [ok(import_history(60, 1000)), ok(import_history(60, 2000))]);
    discover(&db, &client);
    discover(&db, &client);
    assert_eq!(queued(&db, 2000), ("pending".to_string(), 1, Some(ME)));
    assert_eq!(db.count("SELECT COUNT(*) FROM fetch_queue WHERE match_id >= 2000 AND status = 'pending'"), 60);
}

// ── Match summaries ──────────────────────────────────────────────────────────

#[test]
fn every_history_row_gets_a_summary_from_one_call() {
    let db = tracked_db();
    let mut history = import_history(300, 1000);
    for (i, game) in history.as_array_mut().unwrap().iter_mut().enumerate() {
        game["match_result"] = json!(i % 2); // my team is 0, so I win the even ones
    }
    let client = history_client(history);
    discover(&db, &client);
    assert_eq!(client.calls().len(), 1);
    assert_eq!(db.count("SELECT COUNT(*) FROM account_match_summaries"), 300);
    assert_eq!((summary(&db, 1000, "won"), summary(&db, 1001, "won")), (Some(1), Some(0)));
    assert_eq!((summary(&db, 1000, "kills"), summary(&db, 1000, "net_worth")), (Some(4), Some(30000)));
}

#[test]
fn a_corrected_summary_is_updated_in_place() {
    let db = tracked_db();
    let mut corrected = import_history(1, 2000);
    corrected[0]["net_worth"] = json!(45000);
    let client = FakeClient::new();
    client.add("match-history", [ok(import_history(1, 2000)), ok(corrected)]);
    discover(&db, &client);
    discover(&db, &client);
    assert_eq!(db.count("SELECT COUNT(*) FROM account_match_summaries"), 1);
    assert_eq!(summary(&db, 2000, "net_worth"), Some(45000));
}

#[test]
fn malformed_rows_have_no_summary_and_missing_stats_stay_null() {
    let db = tracked_db();
    let history = json!([
        entry(3000, 1_780_538_995),
        {"not_a_match": 1},
        {"match_id": 3001},
        {"match_id": 3003, "start_time": "yesterday"},
        {"match_id": 3002, "start_time": 1_780_540_000},
    ]);
    discover(&db, &history_client(history));
    assert_eq!(db.count("SELECT COUNT(*) FROM account_match_summaries"), 2);
    assert_eq!(summary(&db, 3000, "kills"), Some(4));
    for column in
        ["kills", "deaths", "assists", "net_worth", "last_hits", "denies", "duration_s", "won", "hero_id", "game_mode"]
    {
        assert_eq!(summary(&db, 3002, column), None, "{column}");
    }
}

/// The recorded history has a Street Brawl game (86704689) that I lost.
#[test]
fn a_street_brawl_summary_stores_its_mode_as_text() {
    let db = tracked_db();
    discover(&db, &history_client(my_history()));
    let mode: String = db
        .query_row("SELECT game_mode FROM account_match_summaries WHERE match_id = 86704689", [], |row| row.get(0))
        .unwrap();
    assert_eq!(mode, "4");
    assert_eq!(summary(&db, 86704689, "won"), Some(0));
}

/// Scenario 17: Street Brawl's denies is a placeholder 0, a Normal game's is real.
#[test]
fn a_street_brawl_summary_has_no_denies_and_a_normal_zero_stays() {
    let db = tracked_db();
    let mut history = load_fixture("match_history_891231519.json");
    let rows = history.as_array_mut().unwrap();
    let brawl = rows.iter().find(|r| r["match_id"] == 86704689).unwrap();
    assert_eq!(brawl["denies"], 0);
    let normal = rows.iter().find(|r| r["game_mode"] == 1).unwrap().clone();
    let normal_id = normal["match_id"].as_i64().unwrap();
    let mut zero = normal.clone();
    zero["match_id"] = json!(normal_id + 1);
    zero["denies"] = json!(0);
    rows.push(zero);

    discover(&db, &history_client(history));

    assert_eq!(summary(&db, 86704689, "denies"), None);
    assert_eq!(summary(&db, normal_id + 1, "denies"), Some(0));
    assert_eq!(json!(summary(&db, normal_id, "denies")), normal["denies"]);
}

/// Each request takes seconds behind the rate limiter, so one timestamp for the whole
/// pass would date the later accounts too early.
#[test]
fn every_account_is_stamped_with_its_own_visit_time() {
    /// Every request takes five seconds.
    struct SlowClient<'a>(FakeClient, &'a ManualClock);
    impl HttpGet for SlowClient<'_> {
        fn get(&self, url: &str) -> Result<HttpResponse, NetworkError> {
            self.1.sleep(5.0);
            self.0.get(url)
        }
    }
    let (db, clock) = (tracked_db(), ManualClock::default());
    track(&db, BROTHER);
    discover_all(&db, &SlowClient(history_client(my_history()), &clock), &clock).unwrap();
    assert_eq!(db.count("SELECT COUNT(DISTINCT last_synced_at) FROM sync_state"), 2);
}
