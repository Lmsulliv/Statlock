//! How soon an account is checked again, and which accounts a pass visits.

use chrono::TimeDelta;
use ingest::discovery::{
    INTERVAL_ACTIVE_S, INTERVAL_DORMANT_S, INTERVAL_IDLE_S, discover_account, discover_due, interval_for_last_match,
};
use rusqlite::Connection;
use serde_json::{Value, json};
use tracker::testing::{FakeClient, ManualClock, TestDb, status};
use tracker::time::to_iso;

use crate::discovery::{history_client, now, track};

const ACCT: i64 = 42;

fn days_ago(days: i64) -> String {
    to_iso(now() - TimeDelta::days(days))
}

fn in_seconds(seconds: i64) -> String {
    to_iso(now() + TimeDelta::seconds(seconds))
}

/// A history with one game, played `days` ago.
fn played(match_id: i64, days: i64) -> Value {
    json!([{"match_id": match_id, "start_time": (now() - TimeDelta::days(days)).timestamp(), "game_mode": 1}])
}

fn next_at(conn: &Connection, account_id: i64) -> Option<String> {
    conn.query_row("SELECT next_discovery_at FROM sync_state WHERE account_id = ?", [account_id], |row| row.get(0))
        .unwrap()
}

/// A synced account with one known match.
fn synced_account(conn: &Connection, account_id: i64, next: Option<String>, played_days_ago: i64) {
    track(conn, account_id);
    conn.execute(
        "UPDATE sync_state SET last_synced_at = ?, last_match_id = 1, next_discovery_at = ? WHERE account_id = ?",
        (to_iso(now()), next, account_id),
    )
    .unwrap();
    conn.execute(
        "INSERT INTO account_match_summaries(account_id, match_id, start_time, fetched_at) VALUES (?, 1, ?, ?)",
        (account_id, days_ago(played_days_ago), to_iso(now())),
    )
    .unwrap();
}

#[test]
fn the_interval_follows_the_age_of_the_last_match() {
    let interval = |days| interval_for_last_match(Some(&days_ago(days)), now());
    assert_eq!(interval_for_last_match(None, now()), INTERVAL_DORMANT_S);
    assert_eq!(interval(1), INTERVAL_ACTIVE_S);
    assert_eq!(interval(5), INTERVAL_IDLE_S);
    assert_eq!(interval(20), INTERVAL_DORMANT_S);
    // Both windows include their edge.
    assert_eq!(interval(2), INTERVAL_ACTIVE_S);
    assert_eq!(interval(14), INTERVAL_IDLE_S);
}

#[test]
fn new_matches_schedule_the_active_cadence() {
    let db = TestDb::new();
    track(&db, ACCT);
    // Active although the game itself is old: finding something new is what counts.
    assert_eq!(discover_account(&db, &history_client(played(100, 20)), ACCT, now()).unwrap(), 1);
    assert_eq!(next_at(&db, ACCT), Some(in_seconds(INTERVAL_ACTIVE_S)));
}

#[test]
fn with_nothing_new_the_last_match_decides() {
    for (days, interval) in [(1, INTERVAL_ACTIVE_S), (5, INTERVAL_IDLE_S), (20, INTERVAL_DORMANT_S)] {
        let db = TestDb::new();
        track(&db, ACCT);
        let client = history_client(played(100, days));
        discover_account(&db, &client, ACCT, now()).unwrap();
        assert_eq!(discover_account(&db, &client, ACCT, now()).unwrap(), 0);
        assert_eq!(next_at(&db, ACCT), Some(in_seconds(interval)), "played {days} days ago");
    }
}

#[test]
fn a_failed_call_waits_for_the_active_cadence() {
    let db = TestDb::new();
    synced_account(&db, ACCT, None, 20);
    let client = FakeClient::new();
    client.add("match-history", [status(500, "")]);
    assert_eq!(discover_account(&db, &client, ACCT, now()).unwrap(), 0);
    assert_eq!(next_at(&db, ACCT), Some(in_seconds(INTERVAL_ACTIVE_S)));
    assert!(discover_due(&db, &client, &ManualClock::default()).unwrap().is_empty());
    assert_eq!(client.calls().len(), 1);
}

#[test]
fn only_due_accounts_are_visited() {
    let db = TestDb::new();
    synced_account(&db, 1, Some(in_seconds(-60)), 1);
    synced_account(&db, 2, Some(in_seconds(3600)), 1);
    synced_account(&db, 3, None, 1);
    track(&db, 4); // never synced: the runner imports it separately
    let client = history_client(played(1, 1));
    let visited = discover_due(&db, &client, &ManualClock::default()).unwrap();
    assert_eq!(visited.into_keys().collect::<Vec<_>>(), [1, 3]);
    let urls: Vec<_> = [1, 3].map(|id| format!("https://api.deadlock-api.com/v1/players/{id}/match-history")).to_vec();
    assert_eq!(client.calls(), urls);
}

#[test]
fn a_dormant_account_is_visited_once_per_schedule() {
    let db = TestDb::new();
    synced_account(&db, ACCT, Some(in_seconds(-60)), 20);
    let client = history_client(played(1, 20));
    assert_eq!(
        discover_due(&db, &client, &ManualClock::default()).unwrap().into_iter().collect::<Vec<_>>(),
        [(ACCT, 1)] // the known match was never queued; finding it late is not a sign of play
    );
    assert_eq!(next_at(&db, ACCT), Some(in_seconds(INTERVAL_DORMANT_S)));
    assert!(discover_due(&db, &client, &ManualClock::default()).unwrap().is_empty());
}

/// The request is used up even when the call fails, or it would repeat on every pass.
#[test]
fn a_request_makes_an_account_due_once() {
    for client in [history_client(played(1, 1)), {
        let failing = FakeClient::new();
        failing.add("match-history", [status(500, "")]);
        failing
    }] {
        let db = TestDb::new();
        synced_account(&db, ACCT, Some(in_seconds(6 * 3600)), 1);
        db.execute("INSERT INTO discovery_requests(account_id, requested_at) VALUES (?, 't')", [ACCT]).unwrap();
        assert!(discover_due(&db, &client, &ManualClock::default()).unwrap().contains_key(&ACCT));
        assert_eq!(db.count("SELECT COUNT(*) FROM discovery_requests"), 0);
        assert!(discover_due(&db, &client, &ManualClock::default()).unwrap().is_empty());
    }
}
