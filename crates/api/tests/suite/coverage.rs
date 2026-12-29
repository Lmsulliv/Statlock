//! How complete an account's data is: GET /api/players/{id}/coverage, and the
//! `analysis_state` of Overview's recent matches. Scenarios 11-16 of
//! docs/presentation-spec.md.

use std::collections::HashMap;

use rusqlite::params;
use serde_json::{Value, json};
use tracker::time::to_iso;

use crate::http::Server;
use crate::world::{ENEMY, HERO_ME, ME};

const UNTRACKED: i64 = 777_777;
/// Newer than every seeded match.
const LATER: &str = "2026-07-01T12:00:00+00:00";
/// The seeded matches of ME, all with full metadata.
const ANALYZED_ME: i64 = 52;

fn add_summary(server: &Server, match_id: i64) {
    server.world.exec(
        "INSERT INTO account_match_summaries(account_id, match_id, hero_id, start_time, game_mode, won, kills,
                                             deaths, assists, net_worth, fetched_at)
         VALUES (?, ?, ?, ?, '1', 1, 5, 3, 7, 3000, ?)",
        params![ME, match_id, HERO_ME, LATER, LATER],
    );
}

fn queue(server: &Server, match_id: i64, status: &str, owner: Option<i64>) {
    server.world.exec(
        "INSERT INTO fetch_queue(match_id, discovered_at, status, discovered_for_account) VALUES (?, ?, ?, ?)",
        params![match_id, LATER, status, owner],
    );
}

/// One summary-only match per queue state, plus a summary that already has its full
/// twin, which must count once, as analyzed.
fn add_unanalyzed(server: &Server) {
    add_summary(server, 1000);
    for (match_id, status, owner) in [
        (9001, "unavailable", Some(ENEMY)), // found through another account
        (9002, "unavailable", None),        // queued before owners were recorded
        (9003, "deferred", None),
        (9004, "pending", Some(ME)),
        (9005, "backfill", Some(ME)),
        (9006, "failed", Some(ME)),
    ] {
        add_summary(server, match_id);
        queue(server, match_id, status, owner);
    }
    add_summary(server, 9007);
}

/// Last synced long enough ago that a nudging read would file a discovery request.
fn stale_sync(server: &Server) {
    let at = to_iso(server.world.now - chrono::TimeDelta::hours(2));
    server.world.exec(
        "INSERT OR REPLACE INTO sync_state(account_id, last_match_id, last_synced_at) VALUES (?, 1, ?)",
        params![ME, at],
    );
}

fn requests(server: &Server) -> i64 {
    server.world.db.count("SELECT COUNT(*) FROM discovery_requests")
}

fn coverage(server: &Server, account_id: i64) -> Value {
    server.client().get(&format!("/api/players/{account_id}/coverage")).ok()
}

#[test]
fn every_state_is_counted_by_the_matchs_own_queue_row() {
    let server = Server::local();
    add_unanalyzed(&server);
    assert_eq!(
        coverage(&server, ME),
        json!({
            "account_id": ME,
            "tracked": true,
            "known": ANALYZED_ME + 7,
            "analyzed": ANALYZED_ME,
            "queued": 3,
            "waiting_upstream": 1,
            "unavailable": 2,
            "not_queued": 1,
            "complete": false,
            "last_synced_at": null,
            "discovery_requested": false,
        })
    );
}

#[test]
fn a_fully_analyzed_account_is_complete() {
    let server = Server::local();
    add_summary(&server, 1000);
    let body = coverage(&server, ME);
    assert_eq!(body["complete"], true);
    assert_eq!(json!([body["known"], body["analyzed"]]), json!([ANALYZED_ME, ANALYZED_ME]));
    for state in ["queued", "waiting_upstream", "unavailable", "not_queued"] {
        assert_eq!(body[state], 0, "{state}");
    }
}

#[test]
fn a_known_match_without_a_queue_row_is_not_queued() {
    let server = Server::local();
    add_summary(&server, 9007);
    let body = coverage(&server, ME);
    assert_eq!(
        json!([body["not_queued"], body["queued"], body["unavailable"], body["complete"]]),
        json!([1, 0, 0, false])
    );
}

#[test]
fn an_untracked_co_player_is_flagged_as_not_tracked() {
    let body = coverage(&Server::local(), ENEMY);
    assert_eq!(json!([body["tracked"], body["known"], body["analyzed"]]), json!([false, ANALYZED_ME, ANALYZED_ME]));
}

#[test]
fn an_unknown_account_has_no_coverage() {
    let body = coverage(&Server::local(), UNTRACKED);
    assert_eq!(json!([body["known"], body["tracked"], body["complete"]]), json!([0, false, false]));
}

#[test]
fn only_the_owners_overview_files_a_discovery_request() {
    let server = Server::local();
    stale_sync(&server);
    coverage(&server, ME);
    assert_eq!(requests(&server), 0);
    server.client().get(&format!("/api/overview?account_id={ME}&nudge=false")).ok();
    assert_eq!(requests(&server), 0);
    server.client().get(&format!("/api/overview?account_id={ME}")).ok();
    assert_eq!(requests(&server), 1);
}

#[test]
fn recent_matches_carry_their_analysis_state() {
    let server = Server::local();
    add_unanalyzed(&server);
    let body = server.client().get(&format!("/api/overview?account_id={ME}")).ok();
    let rows = body["last_matches"].as_array().unwrap();
    let states: HashMap<i64, &str> =
        rows.iter().map(|r| (r["match_id"].as_i64().unwrap(), r["analysis_state"].as_str().unwrap())).collect();
    for (match_id, state) in [
        (9001, "unavailable"),
        (9002, "unavailable"),
        (9003, "waiting_upstream"),
        (9004, "queued"),
        (9005, "queued"),
        (9006, "queued"),
        (9007, "not_queued"),
    ] {
        assert_eq!(states[&match_id], state, "{match_id}");
    }
    let full: Vec<&Value> = rows.iter().filter(|r| r["source"] == "full").collect();
    assert!(!full.is_empty() && full.iter().all(|r| r["analysis_state"] == "analyzed"));
    assert!(rows.iter().all(|r| r.get("queue_status").is_none()));
    assert_eq!(body["provisional"], true);
}
